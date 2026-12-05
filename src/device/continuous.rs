use super::{CaptureError, Device, Phase, Settings};
use crate::capture::{
    self, Capture,
    indexed::{CHUNK_BYTES, Space, Writer, WriterUsage, chunk_samples},
};
use slogic_usb::{Error, HERTZ_PER_MEGAHERTZ, InputConfig, SampleSlice, SampleWidth, Samples};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

mod preview;
pub use preview::Preview;

const BUFFERS: usize = 32 * 1024 * 1024 / CHUNK_BYTES;
pub const USAGE_INTERVAL: Duration = Duration::from_millis(100);

pub struct Progress {
    pub rate: u64,
    pool_bytes: AtomicUsize,
    buffered_bytes: AtomicUsize,
    usb_bytes: AtomicUsize,
    writer: Mutex<WriterUsage>,
    preview: Mutex<Option<Arc<Preview>>>,
}

pub struct Usage {
    pub samples: usize,
    pub memory: usize,
    pub buffered: usize,
    pub space: Space,
}

impl Progress {
    pub fn new(rate_mhz: u64) -> Self {
        Self {
            rate: rate_mhz * HERTZ_PER_MEGAHERTZ,
            pool_bytes: AtomicUsize::new(0),
            buffered_bytes: AtomicUsize::new(0),
            usb_bytes: AtomicUsize::new(0),
            writer: Mutex::new(WriterUsage::default()),
            preview: Mutex::new(None),
        }
    }

    pub fn usage(&self) -> Usage {
        let writer = *self.writer.lock().unwrap();
        Usage {
            samples: writer.samples,
            memory: writer.memory
                + self.pool_bytes.load(Ordering::Relaxed)
                + self.usb_bytes.load(Ordering::Relaxed),
            buffered: self.buffered_bytes.load(Ordering::Relaxed),
            space: writer.space,
        }
    }

    pub fn preview(&self) -> Option<Arc<Preview>> {
        self.preview.lock().unwrap().clone()
    }

    pub fn has_preview(&self) -> bool {
        self.preview.lock().unwrap().is_some()
    }

    #[cfg(test)]
    pub(crate) fn set_test_preview(&self, preview: Preview) {
        self.writer.lock().unwrap().samples = preview.end;
        *self.preview.lock().unwrap() = Some(Arc::new(preview));
    }

    fn publish_preview(&self, live: &mut preview::Rolling) {
        if let Some(snapshot) = live.snapshot() {
            *self.preview.lock().unwrap() = Some(Arc::new(snapshot));
        }
    }

    fn report(&self, usage: WriterUsage) {
        *self.writer.lock().unwrap() = usage;
    }

    fn finish(&self, file: Option<&tempfile::NamedTempFile>) {
        let space = file.map(|file| Space::inspect(file.as_file()));
        let mut usage = self.writer.lock().unwrap();
        if let Some(space) = space {
            usage.memory = 0;
            usage.space = space.unwrap_or(Space {
                file_bytes: usage.space.file_bytes,
                allocated_bytes: None,
            });
        } else {
            *usage = WriterUsage::default();
        }
    }
}

pub struct Finished {
    pub capture: Arc<Capture>,
    pub path: PathBuf,
    pub interruption: Option<String>,
}

pub fn destination(folder: &Path) -> PathBuf {
    folder.join("captures")
}

pub fn record(
    device: &Device,
    settings: &Settings,
    stop: &AtomicBool,
    progress: &Progress,
    folder: &Path,
    mut phase: impl FnMut(Phase),
) -> Result<Finished, CaptureError> {
    let config = InputConfig {
        inputs: settings.enabled_channels,
        rate_mhz: settings.rate_mhz,
        threshold_volts: settings.threshold,
    };
    config
        .validate(device.link_speed())
        .map_err(|error| CaptureError::Failed(error.to_string()))?;
    let width = SampleWidth::from_bits(settings.channel_mode() as u8).unwrap();
    let folder = destination(folder);
    fs::create_dir_all(&folder).map_err(storage_error)?;
    let writer =
        Writer::new(&folder, width, progress.rate, config.inputs).map_err(storage_error)?;
    let result = pipe(writer, width, progress, |send| {
        let result = device.stream(config, stop, &progress.usb_bytes, &mut phase, send);
        phase(Phase::Finishing);
        result
    })?;
    let (temp, interruption) = match result {
        (Some(file), interruption) => (file, interruption),
        (None, None) => return Err(CaptureError::Cancelled),
        (None, Some(error)) => return Err(CaptureError::Failed(error)),
    };
    let capture = capture::open(temp.path()).map_err(CaptureError::Failed)?;
    let (_, path) = temp.keep().map_err(|error| storage_error(error.error))?;
    Ok(Finished {
        capture,
        path,
        interruption,
    })
}

fn storage_error(error: std::io::Error) -> CaptureError {
    CaptureError::Failed(format!("Could not save the continuous recording: {error}"))
}

fn pipe(
    mut writer: Writer,
    width: SampleWidth,
    progress: &Progress,
    receive: impl FnOnce(&mut dyn FnMut(SampleSlice<'_>) -> Result<(), Error>) -> Result<(), Error>,
) -> Result<(Option<tempfile::NamedTempFile>, Option<String>), CaptureError> {
    progress.report(writer.usage());
    let (send, queued) = mpsc::sync_channel(BUFFERS);
    let (recycle, free) = mpsc::sync_channel(BUFFERS);
    let capacity = chunk_samples(width);
    let inputs = writer.inputs();
    // At lower rates the first full disk block can take a substantial fraction
    // of a second. Use one bounded prefix from the first USB transfer.
    let mut need_startup = capacity as u64 > progress.rate / 20;
    for _ in 0..BUFFERS {
        let buffer = RecordingBuffer::new(width, capacity, progress)?;
        recycle.send(buffer).expect("buffer pool is connected");
    }
    let interrupted = AtomicBool::new(false);
    let mut pool = Pool {
        send,
        free,
        current: None,
        capacity,
    };
    thread::scope(|scope| {
        let was_interrupted = &interrupted;
        let disk = scope.spawn(move || {
            let mut fault = None;
            let mut next_report = Instant::now() + USAGE_INTERVAL;
            let mut live = preview::Rolling::new(progress.rate, inputs);
            let mut waiting_for_first_block = true;
            loop {
                let remaining = next_report.saturating_duration_since(Instant::now());
                let wrote_block = match queued.recv_timeout(remaining) {
                    Ok(mut buffer) => {
                        if let Err(error) =
                            writer.push_with_summaries(&buffer.samples, |count, summary| {
                                live.push(count, summary);
                            })
                        {
                            fault = Some(error);
                            break;
                        }
                        live.remember(&buffer.samples);
                        buffer.clear();
                        let _ = recycle.try_send(buffer);
                        true
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => false,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                let now = Instant::now();
                if now >= next_report || (waiting_for_first_block && wrote_block) {
                    progress.report(writer.usage());
                    progress.publish_preview(&mut live);
                    waiting_for_first_block &= !wrote_block;
                    next_report = now + USAGE_INTERVAL;
                }
            }
            if fault.is_none() {
                progress.publish_preview(&mut live);
            }
            drop(queued);
            let result = writer.finish(was_interrupted.load(Ordering::Acquire), fault, |usage| {
                progress.report(usage);
            });
            progress.finish(result.as_ref().ok().and_then(|(file, _)| file.as_ref()));
            result
        });
        let result = receive(&mut |samples| {
            pool.push(samples)?;
            if need_startup && !samples.is_empty() {
                need_startup = false;
                let snapshot = preview::startup(progress.rate, inputs, samples);
                if let Ok(mut slot) = progress.preview.try_lock()
                    && slot.is_none()
                {
                    *slot = Some(Arc::new(snapshot));
                }
            }
            Ok(())
        });
        if result
            .as_ref()
            .is_err_and(|error| !matches!(error, Error::Cancelled))
        {
            interrupted.store(true, Ordering::Release);
        }
        let pending = pool.finish();
        let (file, recovery) = disk
            .join()
            .map_err(|_| CaptureError::Failed("The recording writer stopped unexpectedly.".into()))?
            .map_err(storage_error)?;
        let interruption = recovery
            .map(|error| format!("Storage interrupted the recording: {error}"))
            .or_else(|| {
                result
                    .and(pending)
                    .err()
                    .filter(|error| !matches!(error, Error::Cancelled))
                    .map(|error| error.to_string())
            });
        Ok((file, interruption))
    })
}

struct RecordingBuffer<'a> {
    samples: Samples,
    progress: &'a Progress,
}

impl<'a> RecordingBuffer<'a> {
    fn new(
        width: SampleWidth,
        samples: usize,
        progress: &'a Progress,
    ) -> Result<Self, CaptureError> {
        let mut buffer = Samples::new(width);
        buffer
            .try_reserve_exact(samples)
            .map_err(|_| CaptureError::Failed(Error::Memory.to_string()))?;
        progress
            .pool_bytes
            .fetch_add(buffer.capacity_bytes(), Ordering::Relaxed);
        Ok(Self {
            samples: buffer,
            progress,
        })
    }

    fn append(&mut self, source: SampleSlice<'_>) {
        let before = self.samples.bytes().len();
        let capacity = self.samples.capacity_bytes();
        self.samples.append(source);
        debug_assert_eq!(self.samples.capacity_bytes(), capacity);
        self.progress
            .buffered_bytes
            .fetch_add(self.samples.bytes().len() - before, Ordering::Relaxed);
    }

    fn clear(&mut self) {
        self.progress
            .buffered_bytes
            .fetch_sub(self.samples.bytes().len(), Ordering::Relaxed);
        self.samples.clear();
    }
}

impl Drop for RecordingBuffer<'_> {
    fn drop(&mut self) {
        self.progress
            .pool_bytes
            .fetch_sub(self.samples.capacity_bytes(), Ordering::Relaxed);
        self.progress
            .buffered_bytes
            .fetch_sub(self.samples.bytes().len(), Ordering::Relaxed);
    }
}

struct Pool<'a> {
    send: SyncSender<RecordingBuffer<'a>>,
    free: Receiver<RecordingBuffer<'a>>,
    current: Option<RecordingBuffer<'a>>,
    capacity: usize,
}

impl Pool<'_> {
    fn push(&mut self, mut source: SampleSlice<'_>) -> Result<(), Error> {
        while !source.is_empty() {
            if self.current.is_none() {
                self.current = Some(self.free.try_recv().map_err(|error| match error {
                    mpsc::TryRecvError::Empty => {
                        Error::Sink("Storage could not keep pace with the USB stream.")
                    }
                    mpsc::TryRecvError::Disconnected => {
                        Error::Sink("The recording writer stopped.")
                    }
                })?);
            }
            let current = self.current.as_mut().unwrap();
            let take = (self.capacity - current.samples.len()).min(source.len());
            current.append(source.slice(0..take));
            if current.samples.len() == self.capacity {
                self.send
                    .try_send(self.current.take().unwrap())
                    .map_err(|error| match error {
                        TrySendError::Full(_) => {
                            Error::Sink("Storage could not keep pace with the USB stream.")
                        }
                        TrySendError::Disconnected(_) => {
                            Error::Sink("The recording writer stopped.")
                        }
                    })?;
            }
            source = source.slice(take..source.len());
        }
        Ok(())
    }

    fn finish(self) -> Result<(), Error> {
        if let Some(buffer) = self.current
            && !buffer.samples.is_empty()
        {
            self.send
                .send(buffer)
                .map_err(|_| Error::Sink("The recording writer stopped."))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drains_written_blocks_and_the_partial_tail_on_stop() {
        let root = tempfile::tempdir().unwrap();
        let width = SampleWidth::Byte;
        let progress = Progress::new(100);
        let writer = Writer::new(root.path(), width, progress.rate, 0xff).unwrap();
        let data = vec![0x25; CHUNK_BYTES];
        let (file, reception) = pipe(writer, width, &progress, |send| {
            let before = progress.usage();
            assert!(before.memory >= BUFFERS * CHUNK_BYTES);
            assert_eq!(before.buffered, 0);
            send(SampleSlice::from_bytes(width, &data[..1]).unwrap())?;
            let filling = progress.usage();
            assert_eq!(filling.buffered, 1);
            assert_eq!(filling.space.file_bytes, before.space.file_bytes);
            for part in data[1..].chunks(257) {
                send(SampleSlice::from_bytes(width, part).unwrap())?;
            }
            send(SampleSlice::from_bytes(width, &[1, 2, 3]).unwrap())?;
            Err(Error::Cancelled)
        })
        .unwrap();
        assert!(reception.is_none());
        let file = file.unwrap();
        let reopened = capture::open(file.path()).unwrap();
        let saved = progress.usage();
        assert_eq!(saved.samples, CHUNK_BYTES + 3);
        assert_eq!(saved.memory, 0);
        assert_eq!(saved.buffered, 0);
        let metadata = file.as_file().metadata().unwrap();
        assert_eq!(saved.space.file_bytes, metadata.len());
        assert!(saved.space.file_bytes < (CHUNK_BYTES + 3) as u64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(saved.space.allocated_bytes, Some(metadata.blocks() * 512));
        }
        assert_eq!(reopened.len(), CHUNK_BYTES + 3);
        assert_eq!(reopened.mask(CHUNK_BYTES - 1), 0x25);
        assert_eq!(reopened.mask(CHUNK_BYTES), 1);
        assert_eq!(reopened.mask(CHUNK_BYTES + 2), 3);
        let preview = progress.preview().unwrap();
        assert_eq!(preview.end, reopened.len());
        let last = preview.bins.last().unwrap();
        assert_eq!(last.ever_high, 0x27);
        assert_eq!(last.always_high, 0);
    }

    #[test]
    #[ignore = "requires a connected SLogic16U3 and available USB interface"]
    fn live_preview_records_on_connected_analyzer() {
        let devices = slogic_usb::scan().unwrap();
        let device = devices.first().expect("Connect an SLogic16U3");
        verify_on_analyzer(device, 0x000f, 5);
        verify_on_analyzer(device, 0xffff, 100);
    }

    fn verify_on_analyzer(device: &Device, inputs: u16, requested_rate: u64) {
        let mut settings = Settings {
            enabled_channels: inputs,
            mode: super::super::CaptureMode::Continuous,
            ..Settings::default()
        };
        let rates = settings.sample_rates(device.link_speed());
        settings.rate_mhz = rates
            .iter()
            .copied()
            .rfind(|&rate| rate <= requested_rate)
            .unwrap_or(rates[0]);
        let stopped = AtomicBool::new(false);
        let dir = tempfile::tempdir().unwrap();
        let progress = Progress::new(settings.rate_mhz);
        let started = Mutex::new(None);
        thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let deadline = Instant::now() + Duration::from_secs(5);
                let preview = loop {
                    if let Some(preview) = progress.preview() {
                        break Some((preview, Instant::now()));
                    }
                    if Instant::now() >= deadline {
                        break None;
                    }
                    thread::sleep(Duration::from_millis(15));
                };
                stopped.store(true, Ordering::Relaxed);
                preview
            });
            let recording = record(
                device,
                &settings,
                &stopped,
                &progress,
                dir.path(),
                |phase| {
                    if phase == Phase::Recording {
                        *started.lock().unwrap() = Some(Instant::now());
                    }
                },
            );
            let (preview, seen) = reader
                .join()
                .unwrap()
                .expect("Expected a preview before Stop");
            let recording = recording.unwrap();
            assert!(preview.end > preview.first);
            assert_eq!(preview.inputs, inputs);
            assert!(
                recording.interruption.is_none(),
                "{:?}",
                recording.interruption
            );
            assert!(recording.capture.len() >= preview.end);
            println!(
                "{} inputs at {} MS/s · first preview at {:.0} ms · {} samples previewed · {} saved",
                inputs.count_ones(),
                settings.rate_mhz,
                seen.duration_since(started.lock().unwrap().unwrap())
                    .as_secs_f64()
                    * 1000.0,
                preview.end - preview.first,
                recording.capture.len()
            );
        });
    }

    #[test]
    fn exhausted_buffer_pool_stops_instead_of_dropping_bytes() {
        let width = SampleWidth::Byte;
        let progress = Progress::new(100);
        let (send, queued) = mpsc::sync_channel(1);
        let (recycle, free) = mpsc::sync_channel(1);
        recycle
            .send(RecordingBuffer::new(width, 2, &progress).unwrap())
            .unwrap();
        let mut pool = Pool {
            send,
            free,
            current: None,
            capacity: 2,
        };
        let data = SampleSlice::from_bytes(width, &[3, 4, 5, 6]).unwrap();
        assert!(matches!(pool.push(data), Err(Error::Sink(_))));
        pool.finish().unwrap();
        assert_eq!(queued.recv().unwrap().samples.bytes(), &[3, 4]);
        assert!(queued.recv().is_err());
    }

    #[test]
    fn slow_capture_previews_first_transfer_before_a_disk_block_fills() {
        let dir = tempfile::tempdir().unwrap();
        let progress = Progress::new(5);
        let width = SampleWidth::Nibble;
        let writer = Writer::new(dir.path(), width, progress.rate, 3).unwrap();
        let bytes = [0x10, 0x20, 0x00];
        let (file, error) = pipe(writer, width, &progress, |send| {
            send(SampleSlice::from_bytes(width, &bytes).unwrap())?;
            let preview = progress.preview().unwrap();
            assert_eq!(preview.end, 6);
            assert_eq!(preview.bins[0].ever_high, 3);
            assert_eq!(preview.bins[0].always_high, 0);
            assert_eq!(progress.usage().samples, 0);
            Ok(())
        })
        .unwrap();
        assert!(error.is_none());
        assert_eq!(capture::open(file.unwrap().path()).unwrap().len(), 6);
    }

    #[test]
    #[ignore = "replays 4 GiB at the analyzer's maximum packed USB data rate"]
    fn profile_continuous_pipeline() {
        use std::time::{Duration, Instant};

        const BLOCKS: usize = 8192;
        const WIRE_BYTES_PER_SECOND: u64 = 400_000_000;
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        fs::create_dir_all(&target).unwrap();
        let root = tempfile::tempdir_in(target).unwrap();
        let width = SampleWidth::Word;
        let progress = Progress::new(200);
        let writer = Writer::new(root.path(), width, progress.rate, u16::MAX).unwrap();
        let mut state = 0xa37d_51c2_u32;
        let bytes = (0..CHUNK_BYTES)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect::<Vec<_>>();
        let data = SampleSlice::from_bytes(width, &bytes).unwrap();
        let mut receiving = Duration::ZERO;
        let started = Instant::now();
        let (file, interruption) = pipe(writer, width, &progress, |send| {
            let start = Instant::now();
            for block in 1..=BLOCKS {
                let due = start
                    + Duration::from_nanos(
                        (block * CHUNK_BYTES) as u64 * 1_000_000_000 / WIRE_BYTES_PER_SECOND,
                    );
                if let Some(wait) = due.checked_duration_since(Instant::now()) {
                    thread::sleep(wait);
                }
                send(data)?;
            }
            receiving = start.elapsed();
            Ok(())
        })
        .unwrap();
        let elapsed = started.elapsed();
        assert_eq!(interruption, None);
        assert_eq!(progress.usage().samples, BLOCKS * data.len());
        let capture = capture::open(file.as_ref().unwrap().path()).unwrap();
        assert_eq!(capture.len(), BLOCKS * data.len());
        assert_eq!(capture.mask(capture.len() - 1), data.value(data.len() - 1));
        println!(
            "4 GiB synthetic replay, {:.1} MB/s feed, {:.0} ms from last USB-sized block to finalized file",
            (BLOCKS * CHUNK_BYTES) as f64 / receiving.as_secs_f64() / 1e6,
            (elapsed - receiving).as_secs_f64() * 1000.0
        );
    }
}
