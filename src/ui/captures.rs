use super::{App, Message, Panel, analysis::Comparison, key_value};
use crate::{
    capture::{self, Capture, CaptureError},
    decode,
    device::{self, CaptureMode, Device, Phase, continuous},
    library::{self, Entry},
    session::{self, Workspace},
    waveform::Navigation,
};
use eframe::egui::{Context, Label, RichText, Ui};
use silogic_controls::{heading, rule, theme::MUTED};
use std::{
    io::{BufWriter, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Scanning is independent so opening a file can overlap the startup USB scan.
#[derive(Default)]
pub(super) enum CaptureJob {
    #[default]
    Idle,
    Opening {
        history_index: Option<usize>,
    },
    Recording {
        cancel: Arc<AtomicBool>,
        phase: Option<Phase>,
        progress: Option<Arc<continuous::Progress>>,
    },
}

impl CaptureJob {
    pub(super) fn busy(&self) -> bool {
        !matches!(self, Self::Idle)
    }
}

#[derive(PartialEq, Eq)]
enum RecordingStatus {
    Preparing,
    Recording,
    Stopping,
    Saving,
}

impl RecordingStatus {
    fn label(&self) -> &'static str {
        match self {
            Self::Preparing => "Preparing recording",
            Self::Recording => "Recording to disk",
            Self::Stopping => "Stopping recording",
            Self::Saving => "Saving recording",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CaptureSource {
    Example,
    File,
    History(usize),
}

impl CaptureSource {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Example => "Example",
            Self::File | Self::History(_) => "Capture",
        }
    }
}

pub(super) struct LoadedCapture {
    capture: Arc<Capture>,
    new_entry: Option<Entry>,
    status: String,
    interrupted: bool,
    session: Option<Box<Workspace>>,
}

impl App {
    pub(super) fn device_busy(&self) -> bool {
        self.capture_job.busy() || self.scan_running || self.device_diagnostics.reading()
    }

    pub(super) fn scan(&mut self, ctx: &Context) {
        if self.device_busy() {
            return;
        }
        self.device_info_open = false;
        self.device_diagnostics = super::device_panel::DiagnosticsStatus::Unread;
        self.scan_running = true;
        self.report("Scanning USB…", false);
        self.worker(ctx, || Message::Devices(device::scan()));
    }

    pub(super) fn finish_scan(&mut self, result: Result<Vec<Device>, String>) {
        self.scan_running = false;
        self.device_index = 0;
        match result {
            Ok(devices) => {
                let status = match devices.len() {
                    0 => "No SLogic16U3 found".into(),
                    1 => "Ready".into(),
                    count => format!("{count} analyzers found"),
                };
                self.devices = devices;
                self.report(status, false);
            }
            Err(error) => {
                self.devices.clear();
                self.report(error, true);
            }
        }
    }

    pub(super) fn selected_device(&self) -> Option<&Device> {
        self.devices.get(self.device_index)
    }

    pub(super) fn toggle_capture(&mut self, ctx: &Context) {
        if let CaptureJob::Recording { cancel, phase, .. } = &self.capture_job {
            if *phase != Some(Phase::Finishing) {
                cancel.store(true, Ordering::Relaxed);
                self.report("Stopping capture…", false);
            }
            return;
        }
        if self.device_busy() {
            return;
        }
        let Some(device) = self.selected_device().cloned() else {
            self.panel = Panel::Device;
            self.sidebar_open = true;
            self.scan(ctx);
            return;
        };
        let folder = self.folder.clone();
        let mut config = self.library.settings.clone();
        config.apply_channel_limits(device.link_speed());
        let progress = (config.mode == CaptureMode::Continuous)
            .then(|| Arc::new(continuous::Progress::new(config.rate_mhz)));
        if progress.is_some() && folder.is_none() {
            self.report("The capture history folder is unavailable.", true);
            return;
        }
        if progress.is_some() {
            self.panel = Panel::Device;
            self.sidebar_open = true;
            self.show_live = true;
            self.reuse_live_labels = false;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.capture_job = CaptureJob::Recording {
            cancel: cancel.clone(),
            phase: None,
            progress: progress.clone(),
        };
        self.report("Preparing analyzer…", false);
        let number = self.library.history.len() + 1;
        let channel = self.tx.clone();
        let phase_ctx = ctx.clone();
        self.worker(ctx, move || {
            let notify_phase = |phase| {
                let _ = channel.send(Message::CapturePhase(phase));
                phase_ctx.request_repaint();
            };
            let title = format!("Capture {number}");
            let result = if let (Some(folder), Some(progress)) = (folder.as_deref(), progress) {
                continuous::record(&device, &config, &cancel, &progress, folder, notify_phase).map(
                    |finished| {
                        let mut capture = finished.capture;
                        Arc::make_mut(&mut capture).title = title;
                        let (status, interrupted) = match finished.interruption {
                            Some(error) => {
                                (format!("Saved an interrupted recording. {error}"), true)
                            }
                            None => ("Continuous recording saved".into(), false),
                        };
                        LoadedCapture {
                            new_entry: Some(Entry::from_capture(&capture, finished.path)),
                            capture,
                            status,
                            interrupted,
                            session: None,
                        }
                    },
                )
            } else {
                device::record(&device, &config, &cancel, notify_phase).map(|mut capture| {
                    Arc::make_mut(&mut capture).title = title;
                    archive_capture(capture, folder.as_deref(), None)
                })
            };
            Message::Capture(result)
        });
    }

    pub(super) fn update_capture_phase(&mut self, phase: Phase) {
        let CaptureJob::Recording {
            cancel,
            phase: current,
            ..
        } = &mut self.capture_job
        else {
            return;
        };
        *current = Some(phase);
        if !cancel.load(Ordering::Relaxed) {
            let status = match phase {
                Phase::WaitingForTrigger => "Waiting for trigger…",
                Phase::Recording => "Recording…",
                Phase::Finishing => "Processing capture…",
            };
            self.report(status, false);
        }
    }

    pub(super) fn continuous_progress(&self) -> Option<&continuous::Progress> {
        match &self.capture_job {
            CaptureJob::Recording { progress, .. } => progress.as_deref(),
            _ => None,
        }
    }

    pub(super) fn shown_preview(&self) -> Option<Arc<continuous::Preview>> {
        self.frozen_preview
            .clone()
            .or_else(|| self.continuous_progress()?.preview())
    }

    pub(super) fn toggle_preview_freeze(&mut self) {
        if self.frozen_preview.take().is_none() {
            self.frozen_preview = self
                .continuous_progress()
                .and_then(continuous::Progress::preview);
        }
    }

    fn recording_status(&self) -> Option<(RecordingStatus, &continuous::Progress)> {
        let CaptureJob::Recording {
            cancel,
            phase,
            progress: Some(progress),
        } = &self.capture_job
        else {
            return None;
        };
        let status = match phase {
            Some(Phase::Finishing) => RecordingStatus::Saving,
            _ if cancel.load(Ordering::Relaxed) => RecordingStatus::Stopping,
            Some(Phase::Recording) => RecordingStatus::Recording,
            _ => RecordingStatus::Preparing,
        };
        Some((status, progress))
    }

    pub(super) fn preview_status(&self) -> &'static str {
        if self.frozen_preview.is_some() {
            if matches!(
                self.recording_status(),
                Some((RecordingStatus::Recording, _))
            ) {
                "Preview frozen · recording continues"
            } else {
                "Preview frozen"
            }
        } else {
            "Live preview"
        }
    }

    pub(super) fn recording_panel(&mut self, ui: &mut Ui) {
        let Some((status, progress)) = self.recording_status() else {
            return;
        };
        heading(ui, status.label());
        ui.add_space(6.0);
        let usage = progress.usage();
        key_value(
            ui,
            "Recorded time",
            &crate::waveform::duration(usage.samples as f64 / progress.rate as f64),
        );
        key_value(
            ui,
            "Samples written",
            &crate::waveform::grouped(usage.samples),
        );
        key_value(ui, "Buffer memory", &storage_size(usage.memory as u64));
        key_value(ui, "Pending writes", &storage_size(usage.buffered as u64));
        key_value(ui, "File size", &storage_size(usage.space.file_bytes));
        if let Some(bytes) = usage.space.allocated_bytes {
            key_value(ui, "Disk allocation", &storage_size(bytes))
                .on_hover_text("Includes the recovery reserve for the recording index");
        }
        if let Some(folder) = &self.folder {
            ui.add_space(8.0);
            heading(ui, "Destination folder");
            let path = continuous::destination(folder);
            let path = path.to_string_lossy();
            ui.add(Label::new(RichText::new(path.as_ref()).color(MUTED)).truncate())
                .on_hover_text(path);
        }
        ui.add_space(10.0);
        rule(ui);
        ui.add_space(8.0);
        heading(ui, "Preview");
        let preview = self.shown_preview();
        let hint = if !self.show_live {
            "Previous capture visible"
        } else if self.frozen_preview.is_some() {
            self.preview_status()
        } else if preview.is_some() {
            "Following new samples"
        } else {
            "Waiting for the first samples"
        };
        ui.label(RichText::new(hint).color(MUTED));
        if let Some(preview) = preview {
            key_value(
                ui,
                "Window duration",
                &crate::waveform::duration(
                    (preview.end - preview.first) as f64 / preview.rate as f64,
                ),
            );
        }
        if self.capture_source != CaptureSource::Example {
            ui.checkbox(
                &mut self.reuse_live_labels,
                "Reuse previous capture’s input labels",
            )
            .on_hover_text("Apply the previous capture’s names to matching physical input numbers");
        }
    }

    pub(super) fn recording_footer(&self, ui: &mut Ui) -> bool {
        let Some((status, progress)) = self.recording_status() else {
            return false;
        };
        let repaint_interval = if status == RecordingStatus::Recording && !progress.has_preview() {
            std::time::Duration::from_millis(25)
        } else {
            continuous::USAGE_INTERVAL
        };
        ui.ctx().request_repaint_after(repaint_interval);
        let status = status.label();
        if self.sidebar_open && self.panel == Panel::Device {
            ui.label(RichText::new(status).color(MUTED));
            return true;
        }
        let usage = progress.usage();
        let (label, bytes) = usage
            .space
            .allocated_bytes
            .map_or(("File size", usage.space.file_bytes), |size| ("Disk", size));
        let duration = crate::waveform::duration(usage.samples as f64 / progress.rate as f64);
        let details = format!(
            "{status} · Buffer memory {} · {label} {} · {duration}",
            storage_size(usage.memory as u64),
            storage_size(bytes),
        );
        ui.add(Label::new(RichText::new(details).size(11.5).color(MUTED)).truncate())
            .on_hover_ui(|ui| {
                ui.label(format!("Recording buffers: {} bytes", usage.memory));
                ui.label(format!(
                    "Sample data awaiting disk: {} bytes",
                    usage.buffered
                ));
                if let Some(bytes) = usage.space.allocated_bytes {
                    ui.label(format!(
                        "Disk allocation including recovery reserve: {bytes} bytes"
                    ));
                }
                ui.label(format!(
                    "Recording file size: {} bytes",
                    usage.space.file_bytes
                ));
                ui.label(format!(
                    "{} samples written",
                    crate::waveform::grouped(usage.samples)
                ));
            });
        true
    }

    pub(super) fn open_capture(
        &mut self,
        ctx: &Context,
        path: PathBuf,
        history_index: Option<usize>,
    ) {
        if self.capture_job.busy() {
            return;
        }
        self.capture_job = CaptureJob::Opening { history_index };
        self.report("Opening capture…", false);
        let folder = self.folder.clone();
        let old_name = history_index.map(|index| self.library.history[index].name.clone());
        self.worker(ctx, move || {
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(session::EXTENSION))
            {
                let result = session::open(&path).map(|(capture, state)| LoadedCapture {
                    interrupted: capture.interrupted(),
                    capture,
                    new_entry: None,
                    status: "Analysis session opened".into(),
                    session: Some(Box::new(state)),
                });
                return Message::Capture(result.map_err(CaptureError::Failed));
            }
            let result = capture::open(&path).map(|mut capture| {
                if let Some(name) = old_name {
                    Arc::make_mut(&mut capture).title = name;
                    LoadedCapture {
                        capture,
                        new_entry: None,
                        status: "Capture opened".into(),
                        interrupted: false,
                        session: None,
                    }
                } else {
                    archive_capture(capture, folder.as_deref(), Some(path))
                }
            });
            Message::Capture(result.map_err(CaptureError::Failed))
        });
    }

    pub(super) fn finish_capture(
        &mut self,
        ctx: &Context,
        result: Result<LoadedCapture, CaptureError>,
    ) {
        let history_index = match std::mem::take(&mut self.capture_job) {
            CaptureJob::Opening { history_index } => history_index,
            CaptureJob::Recording { .. } => {
                self.frozen_preview = None;
                None
            }
            CaptureJob::Idle => return,
        };
        let saved_or_cancelled = !matches!(result, Err(CaptureError::Failed(_)));
        match result {
            Ok(LoadedCapture {
                capture,
                new_entry,
                status,
                interrupted,
                session,
            }) => {
                let added_entry = new_entry.is_some();
                let history_index = match new_entry {
                    Some(entry) => {
                        let index = self.library.history.len();
                        self.library.history.push(entry);
                        Some(index)
                    }
                    None => history_index,
                };
                let source = history_index.map_or(CaptureSource::File, CaptureSource::History);
                self.select_capture(ctx, capture, source, status, session);
                self.error = interrupted;
                if added_entry {
                    self.persist();
                }
            }
            Err(CaptureError::Cancelled) => self.report("Capture stopped.", false),
            Err(CaptureError::Failed(error)) => self.report(error, true),
        }
        if std::mem::take(&mut self.close_after_recording) && saved_or_cancelled {
            ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Close);
        }
    }

    fn select_capture(
        &mut self,
        ctx: &Context,
        capture: Arc<Capture>,
        source: CaptureSource,
        status: impl Into<String>,
        session: Option<Box<Workspace>>,
    ) {
        self.wave_tools.reset();
        self.nav = Navigation::new(capture.len());
        self.capture = capture;
        self.capture_source = source;
        self.decoders = match source {
            CaptureSource::Example => decode::demo_decoders(),
            CaptureSource::File => Vec::new(),
            CaptureSource::History(index) => self.library.history[index].decoders.clone(),
        };
        if let Some(state) = session {
            self.decoders = state.primary.restore(&mut self.nav);
            self.comparison = state
                .reference
                .map(|reference| Box::new(Comparison::from(reference)));
            self.panel = Panel::Inspect;
            self.prepare_comparison(ctx);
        }
        self.search.clear();
        self.filter = None;
        self.decode_scope = decode::Scope::Full;
        self.report(status, false);
        self.decode(ctx);
    }

    pub(super) fn load_demo(&mut self, ctx: &Context) {
        if !self.capture_job.busy() {
            self.select_capture(
                ctx,
                capture::demo(),
                CaptureSource::Example,
                "Example capture",
                None,
            );
        }
    }

    pub(super) fn choose_file(&mut self, ctx: &Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "Captures and sessions",
                &["silogic", "sr", session::EXTENSION],
            )
            .pick_file()
        {
            self.open_capture(ctx, path, None);
        }
    }

    pub(super) fn save_capture(&mut self, ctx: &Context) {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{}.silogic", self.capture.title))
            .add_filter("SiLogic capture", &["silogic"])
            .save_file()
        {
            let capture = self.capture.clone();
            self.worker(ctx, move || {
                Message::Saved(
                    library::save_capture(&capture, &path).map(|_| "Capture saved".into()),
                )
            });
        }
    }

    pub(super) fn export_vcd(&mut self, ctx: &Context, range: Range<usize>) {
        let suffix = if range.len() == self.capture.len() {
            ""
        } else {
            "-selection"
        };
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{}{suffix}.vcd", self.capture.title))
            .add_filter("Value change dump", &["vcd"])
            .save_file()
        else {
            return;
        };
        let capture = self.capture.clone();
        let progress = Arc::new(capture::vcd::ExportProgress::new(range.len()));
        self.exporting_vcd = Some(progress.clone());
        let aliases = self.nav.layout.aliases.clone();
        self.report("Exporting VCD waveform…", false);
        self.worker(ctx, move || {
            let mut cancelled = false;
            let result = library::write_atomic(&path, |file| {
                let capture = capture
                    .background_reader()
                    .map_err(|error| error.to_string())?;
                let mut writer = BufWriter::with_capacity(64 * 1024, file);
                capture::vcd::write(&capture, range, &aliases, &mut writer, Some(&progress))
                    .and_then(|()| writer.flush())
                    .and_then(|()| {
                        if progress.cancelled() {
                            Err(std::io::ErrorKind::Interrupted.into())
                        } else {
                            Ok(())
                        }
                    })
                    .map_err(|error| {
                        cancelled =
                            progress.cancelled() && error.kind() == std::io::ErrorKind::Interrupted;
                        error.to_string()
                    })
            });
            Message::VcdExported(if cancelled {
                Ok(false)
            } else {
                result.map(|()| true)
            })
        });
    }
}

fn storage_size(bytes: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let unit = bytes.max(1).ilog2() as usize / 10;
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!(
            "{:.2} {}",
            bytes as f64 / (1u64 << (unit * 10)) as f64,
            units[unit]
        )
    }
}

fn archive_capture(
    capture: Arc<Capture>,
    folder: Option<&Path>,
    original: Option<PathBuf>,
) -> LoadedCapture {
    let saved = folder
        .filter(|_| !capture.is_indexed())
        .map(|folder| library::archive(&capture, folder));
    let (file, status) = match saved {
        Some(Ok(path)) => (Some(path), "Capture added to history".into()),
        Some(Err(error)) => (
            original,
            format!("Capture opened · History copy failed: {error}"),
        ),
        None => (original, "Capture opened".into()),
    };
    let new_entry = file.map(|file| Entry::from_capture(&capture, file));
    LoadedCapture {
        capture,
        new_entry,
        status,
        interrupted: false,
        session: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_preview_keeps_its_window_while_a_new_recording_update_arrives() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        let progress = Arc::new(continuous::Progress::new(100));
        let cancel = Arc::new(AtomicBool::new(false));
        app.capture_job = CaptureJob::Recording {
            cancel: cancel.clone(),
            phase: Some(Phase::Recording),
            progress: Some(progress.clone()),
        };
        let preview = |end| continuous::Preview {
            rate: progress.rate,
            inputs: 0xffff,
            first: end - 2_000,
            end,
            bins: Vec::new(),
        };
        progress.set_test_preview(preview(10_000));
        app.toggle_preview_freeze();
        progress.set_test_preview(preview(30_000));
        assert_eq!(app.shown_preview().unwrap().end, 10_000);
        assert_eq!(progress.usage().samples, 30_000);
        assert_eq!(app.preview_status(), "Preview frozen · recording continues");
        assert!(!cancel.load(Ordering::Relaxed));
        app.toggle_preview_freeze();
        assert_eq!(app.shown_preview().unwrap().end, 30_000);
        app.finish_capture(&ctx, Err(CaptureError::Cancelled));
        assert!(app.shown_preview().is_none());
    }

    #[test]
    fn continuous_counters_remain_visible_while_saving() {
        use eframe::egui::{RawInput, Rect, Shape, pos2, vec2};

        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        for phase in [Phase::Recording, Phase::Finishing] {
            app.capture_job = CaptureJob::Recording {
                cancel: Arc::new(AtomicBool::new(phase == Phase::Finishing)),
                phase: Some(phase),
                progress: Some(Arc::new(continuous::Progress::new(100))),
            };
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(310.0, 430.0))),
                    ..Default::default()
                },
                |ui| app.recording_panel(ui),
            );
            let visible = output.shapes.iter().any(|shape| match &shape.shape {
                Shape::Text(text) => text.galley.text() == "Buffer memory",
                _ => false,
            });
            output.textures_delta.clear();
            assert!(visible);
        }
    }

    #[test]
    fn reopens_history_and_keeps_the_capture_when_a_new_recording_is_cancelled() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        let capture = capture::demo();
        let mut entry = Entry::from_capture(&capture, "recording.silogic".into());
        entry.decoders = decode::demo_decoders();
        app.library.history.push(entry);

        app.capture_job = CaptureJob::Opening {
            history_index: Some(0),
        };
        app.finish_capture(
            &ctx,
            Ok(LoadedCapture {
                capture: capture.clone(),
                new_entry: None,
                status: "Capture opened".into(),
                interrupted: false,
                session: None,
            }),
        );
        assert!(matches!(app.capture_source, CaptureSource::History(0)));
        assert!(!app.capture_job.busy());
        assert!(!app.decoders.is_empty());

        let cancel = Arc::new(AtomicBool::new(false));
        app.capture_job = CaptureJob::Recording {
            cancel: cancel.clone(),
            phase: Some(Phase::Recording),
            progress: None,
        };
        app.toggle_capture(&ctx);
        assert!(cancel.load(Ordering::Relaxed));
        app.finish_capture(&ctx, Err(CaptureError::Cancelled));
        assert!(!app.capture_job.busy());
        assert!(!app.error);
        assert_eq!(app.status, "Capture stopped.");
        assert!(Arc::ptr_eq(&app.capture, &capture));
        assert_eq!(app.library.history.len(), 1);
    }
}
