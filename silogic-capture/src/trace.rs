use crate::capture::{self, Capture, MAX_IN_MEMORY_SAMPLES};
use silogic_signal::{SampleSlice, SampleWidth, Samples};
use std::{fs::File, io::Read, path::Path, sync::Arc};
use wellen::{SignalRef, SignalValueRef, simple::Waveform};

const MAX_ANALOG_SAMPLES: usize = 64_000_000;
const MAX_DIGITAL_INPUTS: usize = 64;
const INPUTS_PER_BANK: usize = u16::BITS as usize;
const TRACE_READ_SAMPLES: usize = 4_096;
const ANALOG_SAMPLE_BYTES: usize = size_of::<f32>();

pub struct Trace {
    pub title: String,
    pub tick_seconds: Option<f64>,
    pub end: u64,
    pub lanes: Vec<Lane>,
    hdl: Option<Waveform>,
    digital: Vec<Arc<Capture>>,
}

pub struct Lane {
    pub name: String,
    pub real: bool,
    source: Source,
}

enum Source {
    Hdl(SignalRef),
    Digital { bank: usize, pin: usize },
    Analog(Vec<f32>),
}

#[derive(Clone, Copy)]
pub enum Value<'a> {
    Missing,
    Bit(char),
    Vector(wellen::BitVecRef<'a>),
    Real(f64),
    Text(&'a str),
    Event,
}

impl Trace {
    pub fn value_at(&self, lane: usize, tick: u64) -> Value<'_> {
        match &self.lanes[lane].source {
            Source::Hdl(reference) => {
                let hdl = self.hdl.as_ref().unwrap();
                let time = hdl.time_table().partition_point(|time| *time <= tick);
                let Some((signal, offset)) = time.checked_sub(1).and_then(|time| {
                    let signal = hdl.get_signal(*reference)?;
                    Some((signal, signal.get_offset(time as u32)?))
                }) else {
                    return Value::Missing;
                };
                match signal.get_value_at(&offset, offset.elements - 1) {
                    SignalValueRef::BitVec(bits) if bits.width() == 1 => {
                        Value::Bit(bits.get_bit(0).as_ascii())
                    }
                    SignalValueRef::BitVec(bits) => Value::Vector(bits),
                    SignalValueRef::Real(value) => Value::Real(value),
                    SignalValueRef::String(value) => Value::Text(value),
                    SignalValueRef::Event => Value::Event,
                }
            }
            Source::Digital { bank, pin } => {
                let capture = &self.digital[*bank];
                if tick >= capture.len() as u64 {
                    Value::Missing
                } else {
                    Value::Bit(if capture.bit(tick as usize, *pin) {
                        '1'
                    } else {
                        '0'
                    })
                }
            }
            Source::Analog(values) => usize::try_from(tick)
                .ok()
                .and_then(|tick| values.get(tick))
                .map_or(Value::Missing, |value| Value::Real(f64::from(*value))),
        }
    }

    pub fn next_change(&self, lane: usize, tick: u64) -> Option<u64> {
        match &self.lanes[lane].source {
            Source::Hdl(reference) => {
                let hdl = self.hdl.as_ref()?;
                let times = hdl.time_table();
                let data = hdl.get_signal(*reference)?.time_indices();
                let time = *data.get(data.partition_point(|time| times[*time as usize] <= tick))?;
                Some(times[time as usize])
            }
            Source::Digital { bank, pin } => {
                let capture = &self.digital[*bank];
                let tick = usize::try_from(tick).ok()?;
                if tick >= capture.len() {
                    return None;
                }
                Some(capture.next_change(tick, 1 << pin).unwrap_or(capture.len()) as u64)
            }
            Source::Analog(_) => None,
        }
    }

    pub fn label_at(&self, tick: u64) -> String {
        self.tick_seconds.map_or_else(
            || format!("{tick} ticks"),
            |seconds| format!("{:.6e} s", tick as f64 * seconds),
        )
    }
}

fn is_hdl(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("vcd") || extension.eq_ignore_ascii_case("fst")
    })
}

/// Returns a trace when a file needs the irregular-time or analog viewer.
pub fn open(path: &Path) -> Result<Option<Trace>, String> {
    let title = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if is_hdl(path) {
        let mut hdl = wellen::simple::read(path).map_err(|error| error.to_string())?;
        let end = hdl.time_table().last().copied().unwrap_or(0).max(1);
        let hierarchy = hdl.hierarchy();
        let tick_seconds = hierarchy.timescale().and_then(|scale| {
            let exponent = scale.unit.to_exponent()?;
            (scale.factor != 0).then(|| f64::from(scale.factor) * 10f64.powi(i32::from(exponent)))
        });
        let lanes: Vec<_> = hierarchy
            .all_vars()
            .map(|var| {
                let var = &hierarchy[var];
                Lane {
                    name: var.full_name(hierarchy),
                    real: var.is_real(hierarchy),
                    source: Source::Hdl(var.signal_ref()),
                }
            })
            .collect();
        if lanes.is_empty() {
            return Err("The HDL trace contains no signals.".into());
        }
        let mut ids: Vec<_> = lanes
            .iter()
            .filter_map(|lane| match lane.source {
                Source::Hdl(id) => Some(id),
                _ => None,
            })
            .collect();
        ids.sort_unstable_by_key(|id| id.index());
        ids.dedup();
        hdl.load_signals_multi_threaded(&ids);
        Ok(Some(Trace {
            title,
            end,
            tick_seconds,
            lanes,
            hdl: Some(hdl),
            digital: Vec::new(),
        }))
    } else if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("sr"))
    {
        open_sigrok(path, title)
    } else {
        Ok(None)
    }
}

fn open_sigrok(path: &Path, title: String) -> Result<Option<Trace>, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
    let fields = capture::sigrok_fields(&mut archive)?;
    let channels = fields
        .get("total analog")
        .map_or(Ok(0), |count| count.parse::<usize>())
        .map_err(|_| "Invalid Sigrok analog channel count.")?;
    let probe_count = fields
        .get("total probes")
        .map_or(Ok(0), |value| value.parse::<usize>())
        .map_err(|_| "Invalid Sigrok digital channel count.")?;
    if channels == 0 && probe_count <= INPUTS_PER_BANK {
        return Ok(None);
    }
    let rate = fields
        .get("samplerate")
        .and_then(|rate| capture::parse_rate(rate))
        .ok_or("The Sigrok session has no supported sample rate.")?;
    let mut lanes = Vec::new();
    let mut end = 0;
    let digital = match fields.get("capturefile") {
        Some(prefix) if probe_count > INPUTS_PER_BANK => {
            let width = fields
                .get("unitsize")
                .and_then(|value| value.parse::<usize>().ok())
                .ok_or("The Sigrok session has no digital sample width.")?;
            let banks = wide_banks(&mut archive, prefix, probe_count, width)?;
            let has_labels =
                (1..=probe_count).any(|pin| fields.contains_key(&format!("probe{pin}")));
            banks
                .into_iter()
                .enumerate()
                .map(|(bank, samples)| {
                    let first_pin = bank * INPUTS_PER_BANK;
                    let names = (first_pin..(first_pin + INPUTS_PER_BANK).min(probe_count))
                        .map(|pin| {
                            let name = fields.get(&format!("probe{}", pin + 1));
                            if !has_labels || name.is_some() {
                                lanes.push(Lane {
                                    name: name.map_or_else(
                                        || format!("D{pin}"),
                                        |name| capture::sigrok_label(name),
                                    ),
                                    real: false,
                                    source: Source::Digital {
                                        bank,
                                        pin: pin - first_pin,
                                    },
                                });
                            }
                            format!("D{pin}")
                        })
                        .collect();
                    end = samples.len() as u64;
                    Arc::new(Capture::new(title.clone(), rate, names, samples))
                })
                .collect()
        }
        Some(_) => {
            let file = File::open(path).map_err(|error| error.to_string())?;
            let capture = Arc::new(capture::read_sigrok(file, title.clone(), true)?);
            end = capture.len() as u64;
            lanes.extend(
                capture::channel_indices(capture.enabled_channels).map(|pin| Lane {
                    name: capture.names[pin].clone(),
                    real: false,
                    source: Source::Digital { bank: 0, pin },
                }),
            );
            vec![capture]
        }
        None => Vec::new(),
    };
    let mut analog: Vec<_> = fields
        .iter()
        .filter_map(|(key, name)| Some((key.strip_prefix("analog")?.parse::<usize>().ok()?, name)))
        .collect();
    analog.sort_unstable_by_key(|(pin, _)| *pin);
    if analog.len() != channels {
        return Err("The Sigrok session is missing analog channel metadata.".into());
    }
    let mut total_samples = 0usize;
    for (index, name) in analog {
        let mut samples = Vec::new();
        for (_, chunk) in capture::sigrok_chunks(&archive, &format!("analog-1-{index}")) {
            let mut file = archive.by_name(&chunk).map_err(|error| error.to_string())?;
            let len = file.size();
            if !len.is_multiple_of(ANALOG_SAMPLE_BYTES as u64)
                || len / ANALOG_SAMPLE_BYTES as u64 > (MAX_ANALOG_SAMPLES - total_samples) as u64
            {
                return Err("Invalid or oversized Sigrok analog capture.".into());
            }
            let count = len as usize / ANALOG_SAMPLE_BYTES;
            total_samples += count;
            samples
                .try_reserve(count)
                .map_err(|error| error.to_string())?;
            let mut buffer = [0; TRACE_READ_SAMPLES * ANALOG_SAMPLE_BYTES];
            let mut left = count;
            while left != 0 {
                let take = left.min(TRACE_READ_SAMPLES);
                let bytes = &mut buffer[..take * ANALOG_SAMPLE_BYTES];
                file.read_exact(bytes).map_err(|error| error.to_string())?;
                samples.extend(
                    bytes
                        .as_chunks::<ANALOG_SAMPLE_BYTES>()
                        .0
                        .iter()
                        .copied()
                        .map(f32::from_le_bytes),
                );
                left -= take;
            }
            if file.read(&mut [0]).map_err(|error| error.to_string())? != 0 {
                return Err("The Sigrok analog chunk is longer than declared.".into());
            }
        }
        if samples.is_empty() {
            return Err(format!("No Sigrok analog samples for {name}."));
        }
        end = end.max(samples.len() as u64);
        lanes.push(Lane {
            name: capture::sigrok_label(name),
            real: true,
            source: Source::Analog(samples),
        });
    }
    if lanes.is_empty() {
        return Err("The Sigrok session has no waveform channels.".into());
    }
    Ok(Some(Trace {
        title,
        tick_seconds: Some(1.0 / rate as f64),
        end,
        lanes,
        hdl: None,
        digital,
    }))
}

fn wide_banks(
    archive: &mut zip::ZipArchive<File>,
    prefix: &str,
    probes: usize,
    width: usize,
) -> Result<Vec<Samples>, String> {
    const MAX_SAMPLE_BYTES: usize = MAX_DIGITAL_INPUTS / u8::BITS as usize;
    const BANK_SAMPLE_BYTES: usize = size_of::<u16>();
    if probes > MAX_DIGITAL_INPUTS
        || !(probes.div_ceil(u8::BITS as usize)..=MAX_SAMPLE_BYTES).contains(&width)
    {
        return Err(
            "The Sigrok digital trace needs a valid sample width for up to 64 inputs.".into(),
        );
    }
    let mut banks = vec![Samples::new(SampleWidth::Word); probes.div_ceil(INPUTS_PER_BANK)];
    let mut packed = [0; TRACE_READ_SAMPLES * MAX_SAMPLE_BYTES];
    let mut bank_bytes = [0; TRACE_READ_SAMPLES * BANK_SAMPLE_BYTES];
    for (_, chunk) in capture::sigrok_chunks(archive, prefix) {
        let mut file = archive.by_name(&chunk).map_err(|error| error.to_string())?;
        let bytes = file.size();
        if !bytes.is_multiple_of(width as u64)
            || bytes / width as u64 > (MAX_IN_MEMORY_SAMPLES - banks[0].len()) as u64
        {
            return Err("Invalid or oversized Sigrok digital trace.".into());
        }
        let mut left = bytes as usize / width;
        while left != 0 {
            let take = left.min(TRACE_READ_SAMPLES);
            file.read_exact(&mut packed[..take * width])
                .map_err(|error| error.to_string())?;
            for (bank, samples) in banks.iter_mut().enumerate() {
                let offset = bank * BANK_SAMPLE_BYTES;
                for (sample, word) in packed[..take * width]
                    .chunks_exact(width)
                    .zip(bank_bytes.as_chunks_mut::<BANK_SAMPLE_BYTES>().0)
                {
                    word[0] = sample[offset];
                    word[1] = sample.get(offset + 1).copied().unwrap_or(0);
                }
                samples.append(
                    SampleSlice::from_bytes(
                        SampleWidth::Word,
                        &bank_bytes[..take * BANK_SAMPLE_BYTES],
                    )
                    .unwrap(),
                );
            }
            left -= take;
        }
        if file.read(&mut [0]).map_err(|error| error.to_string())? != 0 {
            return Err("The Sigrok digital chunk is longer than declared.".into());
        }
    }
    if banks[0].is_empty() {
        return Err("The Sigrok session has no digital samples.".into());
    }
    Ok(banks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn the_hdl_view_preserves_hierarchical_vectors_unknowns_and_irregular_ticks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("logic.vcd");
        std::fs::write(
            &path,
            b"$timescale 10 ps $end\n$scope module chip $end\n\
            $scope module core $end\n$var wire 1 ! ready $end\n\
            $var wire 4 # data [3:0] $end\n$upscope $end\n$upscope $end\n\
            $enddefinitions $end\n#0\nx!\nb10xz #\n#7\nz!\n#20\n1!\nb1111 #\n#31\n",
        )
        .unwrap();
        let trace = open(&path).unwrap().unwrap();
        assert_eq!(trace.lanes[0].name, "chip.core.ready");
        assert_eq!(trace.lanes[1].name, "chip.core.data");
        assert_eq!(trace.end, 31);
        assert_eq!(trace.label_at(7), "7.000000e-11 s");
        assert_eq!(trace.next_change(0, 0), Some(7));
        assert!(matches!(trace.value_at(0, 6), Value::Bit('x')));
        assert!(matches!(trace.value_at(0, 7), Value::Bit('z')));
        assert!(matches!(trace.value_at(0, 20), Value::Bit('1')));
        assert!(
            matches!(trace.value_at(1, 19), Value::Vector(bits) if bits.bit_string() == "10xz")
        );
    }

    #[test]
    fn a_mixed_session_keeps_analog_and_digital_samples_on_the_same_clock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mixed.sr");
        let mut archive = zip::ZipWriter::new(File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, contents) in [
            ("version", b"2".as_slice()),
            ("metadata", b"[device 1]\nsamplerate=1 MHz\ncapturefile=logic-1\nunitsize=1\ntotal probes=1\nprobe1=Clock\ntotal analog=1\nanalog2=A0\n"),
            ("logic-1-1", &[0, 1, 0]),
            ("analog-1-2-1", &(-1.5f32).to_le_bytes()),
            ("analog-1-2-2", &2.5f32.to_le_bytes()),
        ] {
            archive.start_file(name, options).unwrap();
            archive.write_all(contents).unwrap();
        }
        archive.finish().unwrap();
        let trace = open(&path).unwrap().unwrap();
        assert_eq!(trace.end, 3);
        assert_eq!(trace.lanes[0].name, "Clock");
        assert_eq!(trace.lanes[1].name, "A0");
        assert!(matches!(trace.value_at(0, 1), Value::Bit('1')));
        assert!(matches!(trace.value_at(1, 0), Value::Real(-1.5)));
        assert!(matches!(trace.value_at(1, 1), Value::Real(2.5)));
        assert!(matches!(trace.value_at(1, 2), Value::Missing));
        assert!(capture::open(&path).is_err());
    }

    #[test]
    fn a_wide_session_preserves_physical_pin_numbers_above_sixteen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.sr");
        let mut archive = zip::ZipWriter::new(File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        archive.start_file("metadata", options).unwrap();
        archive.write_all(b"[device 1]\nsamplerate=1400 MHz\ncapturefile=logic-1\nunitsize=4\ntotal probes=32\nprobe1=Clock\nprobe26=D25\n").unwrap();
        archive.start_file("logic-1-1", options).unwrap();
        archive.write_all(&[1, 0, 0, 0, 0, 0, 0, 2]).unwrap();
        archive.finish().unwrap();
        let trace = open(&path).unwrap().unwrap();
        assert_eq!(trace.lanes.len(), 2);
        assert_eq!(trace.lanes[1].name, "D25");
        assert_eq!(trace.next_change(1, 0), Some(1));
        assert!(matches!(trace.value_at(0, 1), Value::Bit('0')));
        assert!(matches!(trace.value_at(1, 1), Value::Bit('1')));
    }
}
