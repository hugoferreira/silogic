mod analysis;
mod captures;
mod device_panel;
#[cfg(test)]
mod frame_profile;
mod packets;
mod trace_view;
mod wave_tools;
mod window;

use crate::{
    capture::{self, Capture, export},
    decode::{self, Decoder, Event, Parity, Protocol},
    device::{CaptureError, Device, Phase},
    library::Library,
    waveform::{self, Navigation},
};
use captures::{CaptureJob, CaptureSource, LoadedCapture};
use eframe::egui::{
    self, Align, Color32, Context, Frame, Key, Layout, Margin, RichText, ScrollArea, Ui, vec2,
};
use std::{
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

use silogic_controls::{
    Appearance, Command, Icon, Property, SettingsWindow, SharedIcon, Toolbar, buttons, divider,
    heading, menus, metric, rule, settings_group, settings_window, surface, tabs,
    theme::{
        self, ACCENT, BACKGROUND, ERROR, FOOTER, LINE, MUTED, PANE_GAP, PANE_RADIUS, RAISED,
        SELECTED, SURFACE, TEXT, WARNING,
    },
    trailing,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Inspect,
    History,
    Device,
    Measure,
    Find,
}
enum Message {
    Capture(Result<LoadedCapture, CaptureError>),
    Devices(slogic_usb::DiscoveryUpdate),
    DeviceDiagnostics(Arc<()>, Result<slogic_usb::FirmwareDiagnostics, String>),
    CapturePhase(Phase),
    Decode(u64, Result<(Vec<Event>, bool), String>),
    Saved(Result<String, String>),
    TraceOpened(Box<silogic_capture::trace::Trace>),
    WaveformExported(export::Format, Result<bool, String>),
    PacketsExported(Result<String, String>),
    WaveResult(wave_tools::Completed),
    Compared(Result<Box<analysis::Comparison>, String>),
    ReferenceDecoded(Arc<AtomicBool>, Result<Vec<Event>, String>),
}

pub struct App {
    capture: Arc<Capture>,
    nav: Navigation,
    capture_source: CaptureSource,
    library: Library,
    folder: Option<PathBuf>,
    decoders: Vec<Decoder>,
    events: Vec<Event>,
    longest_event: usize,
    visible_protocols: Vec<Protocol>,
    decoder_edit: Option<(Option<usize>, Decoder)>,
    decoder_generation: Arc<AtomicU64>,
    decode_scope: decode::Scope,
    decoding: bool,
    truncated: bool,
    filtered: Vec<usize>,
    filter: Option<Protocol>,
    search: String,
    selected: Option<usize>,
    panel: Panel,
    sidebar_open: bool,
    packet_list: bool,
    devices: Vec<Device>,
    device_index: usize,
    device_info_open: bool,
    device_diagnostics: device_panel::DiagnosticsStatus,
    scan_running: bool,
    usb_watch: Option<slogic_usb::DiscoveryWatch>,
    usb_watch_error: Option<String>,
    capture_job: CaptureJob,
    exporting_waveform: Option<(export::Format, Arc<export::ExportProgress>)>,
    packet_export: Option<Arc<AtomicBool>>,
    wave_tools: wave_tools::Tools,
    layout_open: bool,
    comparison: Option<Box<analysis::Comparison>>,
    opening_comparison: bool,
    show_live: bool,
    reuse_live_labels: bool,
    live_drawing: waveform::LiveDrawing,
    trace_view: Option<trace_view::TraceView>,
    frozen_preview: Option<Arc<crate::device::continuous::Preview>>,
    close_after_recording: bool,
    status: String,
    error: bool,
    tx: mpsc::Sender<Message>,
    rx: mpsc::Receiver<Message>,
    screenshot: Option<PathBuf>,
    frames: u32,
    window_buttons: f32,
}

impl App {
    pub fn new_window(
        context: &eframe::CreationContext<'_>,
        screenshot: Option<PathBuf>,
        input: Option<PathBuf>,
    ) -> Self {
        let mut app = Self::new(&context.egui_ctx, screenshot, input);
        app.window_buttons = window::native_button_width(context);
        app.start_usb_discovery(&context.egui_ctx);
        app
    }

    pub fn new(ctx: &Context, screenshot: Option<PathBuf>, input: Option<PathBuf>) -> Self {
        theme::install_dark(ctx);
        let (tx, rx) = mpsc::channel();
        let folder = if screenshot.is_none() {
            Library::folder()
        } else {
            None
        };
        let library = folder.as_deref().map(Library::load).unwrap_or_default();
        let capture = capture::demo();
        let decoders = decode::demo_decoders();
        let (events, _) = decode::run(&capture, &decoders);
        let nav = Navigation::new(capture.len());
        let mut app = Self {
            capture,
            nav,
            capture_source: CaptureSource::Example,
            library,
            folder,
            decoders,
            events,
            longest_event: 0,
            visible_protocols: Vec::new(),
            decoder_edit: None,
            decoder_generation: Arc::new(AtomicU64::new(0)),
            decode_scope: decode::Scope::Full,
            decoding: false,
            truncated: false,
            filtered: Vec::new(),
            filter: None,
            search: String::new(),
            selected: None,
            panel: if input.is_some() {
                Panel::Inspect
            } else {
                Panel::Device
            },
            sidebar_open: true,
            packet_list: true,
            devices: Vec::new(),
            device_index: 0,
            device_info_open: false,
            device_diagnostics: device_panel::DiagnosticsStatus::default(),
            scan_running: false,
            usb_watch: None,
            usb_watch_error: None,
            capture_job: CaptureJob::Idle,
            exporting_waveform: None,
            packet_export: None,
            wave_tools: wave_tools::Tools::default(),
            layout_open: false,
            comparison: None,
            opening_comparison: false,
            show_live: true,
            reuse_live_labels: false,
            live_drawing: waveform::LiveDrawing::default(),
            trace_view: None,
            frozen_preview: None,
            close_after_recording: false,
            status: "Example capture".into(),
            error: false,
            tx,
            rx,
            screenshot,
            frames: 0,
            window_buttons: 0.0,
        };
        app.index_events();
        app.filter_events();
        if let Some(path) = input {
            app.open_capture(ctx, path, None);
        }
        app
    }

    fn report(&mut self, status: impl Into<String>, error: bool) {
        self.status = status.into();
        self.error = error;
    }

    fn persist(&mut self) {
        if let Some(path) = &self.folder
            && let Err(error) = self.library.save(path)
        {
            self.report(format!("Could not save capture history. {error}"), true);
        }
    }

    fn index_events(&mut self) {
        (self.longest_event, self.visible_protocols) = index_annotations(&self.events);
    }

    fn filter_events(&mut self) {
        let filter = decode::PacketFilter::new(self.filter, self.search.trim());
        self.filtered = self
            .events
            .iter()
            .enumerate()
            .filter_map(|(i, e)| filter.matches(e).then_some(i))
            .collect();
    }

    fn decode(&mut self, ctx: &Context) {
        let id = self.decoder_generation.fetch_add(1, Ordering::Relaxed) + 1;
        let generation = self.decoder_generation.clone();
        self.selected = None;
        self.events.clear();
        self.longest_event = 0;
        self.visible_protocols.clear();
        self.filtered.clear();
        self.truncated = false;
        self.decoding = self.decoders.iter().any(|decoder| decoder.enabled);
        if !self.decoding {
            return;
        }
        let capture = self.capture.clone();
        let settings = self.decoders.clone();
        let scope = self.decode_scope.clone();
        self.worker(ctx, move || {
            let result = capture
                .background_reader()
                .map_err(|error| error.to_string())
                .and_then(|reader| {
                    let decoded = decode::run_cancellable(&reader, &settings, &scope, || {
                        generation.load(Ordering::Relaxed) != id
                    });
                    if let Some(error) = reader.read_error() {
                        Err(error)
                    } else {
                        Ok(decoded)
                    }
                });
            Message::Decode(id, result)
        });
    }

    fn worker(&self, ctx: &Context, task: impl FnOnce() -> Message + Send + 'static) {
        let channel = self.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = channel.send(task());
            ctx.request_repaint();
        });
    }

    fn receive(&mut self, ctx: &Context) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Decode(id, result)
                    if id == self.decoder_generation.load(Ordering::Relaxed) =>
                {
                    self.decoding = false;
                    match result {
                        Ok((events, truncated)) => {
                            self.events = events;
                            self.truncated = truncated;
                            self.index_events();
                            self.filter_events();
                        }
                        Err(error) => self.report(error, true),
                    }
                }
                Message::Decode(..) => {}
                Message::Devices(update) => self.update_usb_devices(update),
                Message::DeviceDiagnostics(request, result) => {
                    self.device_diagnostics.finish_read(&request, result);
                }
                Message::CapturePhase(phase) => self.update_capture_phase(phase),
                Message::Capture(result) => self.finish_capture(ctx, result),
                Message::TraceOpened(trace) => {
                    self.capture_job = CaptureJob::Idle;
                    self.trace_view = Some(trace_view::TraceView::new(*trace));
                    self.report("Trace opened", false);
                }
                Message::Saved(result) => match result {
                    Ok(status) => self.report(status, false),
                    Err(error) => self.report(error, true),
                },
                Message::WaveformExported(format, result) => {
                    self.exporting_waveform = None;
                    let label = format.label();
                    match result {
                        Ok(true) => self.report(format!("{label} waveform exported"), false),
                        Ok(false) => self.report(format!("{label} export cancelled"), false),
                        Err(error) => self.report(format!("{label} export failed. {error}"), true),
                    }
                }
                Message::PacketsExported(result) => {
                    self.packet_export = None;
                    match result {
                        Ok(status) => self.report(status, false),
                        Err(error) => self.report(error, true),
                    }
                }
                Message::WaveResult(completed) => self.finish_wave_tool(completed),
                Message::Compared(result) => {
                    self.opening_comparison = false;
                    match result {
                        Ok(reference) => {
                            self.comparison = Some(reference);
                            self.prepare_comparison(ctx);
                            self.report("Reference capture opened", false);
                        }
                        Err(error) => self.report(error, true),
                    }
                }
                Message::ReferenceDecoded(job, result) => self.finish_reference_decode(job, result),
            }
        }
    }

    fn update_decoders(&mut self, ctx: &Context) {
        if let CaptureSource::History(index) = self.capture_source {
            self.library.history[index].decoders = self.decoders.clone();
            self.persist();
        }
        self.decode(ctx);
    }

    fn window_toolbar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let toolbar = Toolbar::Window.show(ui, |ui| {
            if self.window_buttons > 0.0 && !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
            {
                ui.add_space(self.window_buttons / ctx.zoom_factor());
            }
            let (mark, _) = ui.allocate_exact_size(vec2(26.0, 26.0), egui::Sense::hover());
            ui.painter().rect_filled(mark, 6, SELECTED);
            Icon::Pulse.paint(ui.painter(), mark.shrink(4.0), ACCENT);
            ui.add_space(2.0);
            ui.label(RichText::new("SiLogic").size(16.0).strong().color(TEXT));
            divider(ui);
            Command::new("File")
                .appearance(Appearance::Quiet)
                .trailing_icon(Icon::ChevronDown)
                .menu(ui, |ui| {
                    if ui
                        .add(
                            Command::new("Open capture…")
                                .icon(Icon::Folder)
                                .appearance(Appearance::Quiet),
                        )
                        .clicked()
                    {
                        ui.close();
                        self.choose_file(&ctx);
                    }
                    if ui
                        .add(
                            Command::new("Save capture…")
                                .icon(Icon::Save)
                                .appearance(Appearance::Quiet),
                        )
                        .clicked()
                    {
                        ui.close();
                        self.save_capture(&ctx);
                    }
                    if let Some((_, progress)) = &self.exporting_waveform {
                        if ui
                            .add_enabled(
                                !progress.cancelled(),
                                Command::new("Cancel waveform export"),
                            )
                            .clicked()
                        {
                            progress.cancel();
                            ui.close();
                        }
                    } else {
                        let scopes = [
                            ("Export waveform", Some(0..self.capture.len())),
                            ("Export A–B", self.nav.marker_range()),
                        ];
                        for (label, range) in scopes
                            .into_iter()
                            .filter_map(|(label, range)| range.map(|range| (label, range)))
                        {
                            ui.menu_button(label, |ui| {
                                for format in export::Format::ALL {
                                    if ui.button(format!("{}…", format.label())).clicked() {
                                        ui.close_kind(egui::UiKind::Menu);
                                        self.export_waveform(&ctx, range.clone(), format);
                                    }
                                }
                            });
                        }
                    }
                    ui.separator();
                    if ui
                        .add(
                            Command::new("Save analysis session…")
                                .icon(Icon::Save)
                                .appearance(Appearance::Quiet),
                        )
                        .clicked()
                    {
                        ui.close();
                        self.save_session(&ctx);
                    }
                    if ui
                        .add_enabled(
                            !self.opening_comparison,
                            Command::new("Compare with capture…")
                                .icon(Icon::Folder)
                                .appearance(Appearance::Quiet),
                        )
                        .clicked()
                    {
                        ui.close();
                        self.choose_comparison(&ctx);
                    }
                });
            if buttons::icon_button(ui, SharedIcon::Save, false, true, "Save capture").clicked() {
                self.save_capture(&ctx);
            }
            divider(ui);
            if buttons::icon_button(
                ui,
                SharedIcon::Undo,
                false,
                self.nav.can_undo(),
                "Previous view",
            )
            .clicked()
            {
                self.nav.undo();
            }
            if buttons::icon_button(
                ui,
                SharedIcon::Redo,
                false,
                self.nav.can_redo(),
                "Next view",
            )
            .clicked()
            {
                self.nav.redo();
            }
            divider(ui);
            let right_width = if cfg!(target_os = "macos") {
                232.0
            } else {
                340.0
            };
            let capture_width = (ui.available_width() - right_width).clamp(64.0, 212.0);
            let title = if self.show_live && self.continuous_progress().is_some() {
                "Live recording".to_owned()
            } else {
                format!("{} · {}", self.capture_source.label(), self.capture.title)
            };
            if ui
                .add(
                    Command::new(&title)
                        .icon(Icon::Pulse)
                        .appearance(Appearance::Context)
                        .label_width(capture_width)
                        .trailing_icon(Icon::ChevronDown)
                        .tooltip("Open capture history"),
                )
                .clicked()
            {
                self.panel = Panel::History;
                self.sidebar_open = true;
            }
            let left = ui.cursor().left();
            let right = trailing(ui, |ui| {
                #[cfg(not(target_os = "macos"))]
                {
                    window::actions(ui);
                    divider(ui);
                }
                let (capture, enabled) = self.capture_action();
                if ui.add_enabled(enabled, capture).clicked() {
                    self.toggle_capture(&ctx);
                }
                divider(ui);
                let (status, _) = self.connection_status();
                let device_label = format!("Device · {status}");
                let command = if self.sidebar_open {
                    Command::new(&device_label)
                        .icon(Icon::Device)
                        .tooltip("Open device setup")
                } else {
                    Command::new("Show sidebar")
                };
                if ui.add(command).clicked() {
                    if self.sidebar_open {
                        self.panel = Panel::Device;
                    }
                    self.sidebar_open = true;
                }
            })
            .response
            .rect
            .left();
            (left, right)
        });
        let (left, right) = toolbar.inner;
        window::drag_region(ui, left, right, toolbar.response.rect);
    }

    fn waveform_toolbar(&mut self, ui: &mut Ui) -> f32 {
        Toolbar::Panel
            .show(ui, |ui| {
                heading(ui, "Waveform");
                divider(ui);
                if self.continuous_progress().is_some() {
                    if ui
                        .add(
                            Command::new(if self.show_live {
                                "Previous capture"
                            } else {
                                "Live preview"
                            })
                            .icon(Icon::Pulse)
                            .tooltip(
                                "Switch between the running recording and the previous capture",
                            ),
                        )
                        .clicked()
                    {
                        self.show_live = !self.show_live;
                    }
                    if self.show_live {
                        let frozen = self.frozen_preview.is_some();
                        let label = if frozen {
                            "Resume live preview"
                        } else {
                            "Freeze preview"
                        };
                        let have_preview = frozen
                            || self
                                .continuous_progress()
                                .is_some_and(|progress| progress.has_preview());
                        if ui
                            .add_enabled(
                                have_preview,
                                Command::new(label).selected(frozen).tooltip(
                                    "Hold the displayed waveform while acquisition continues",
                                ),
                            )
                            .clicked()
                        {
                            self.toggle_preview_freeze();
                        }
                        ui.menu_button("Scale", |ui| {
                            if ui.button("Fit preview").clicked() {
                                self.live_drawing.fit();
                                ui.close();
                            }
                            if ui.button("Latest samples").clicked() {
                                self.live_drawing.latest();
                                ui.close();
                            }
                        })
                        .response
                        .on_hover_text(self.preview_status());
                        return;
                    }
                    divider(ui);
                }
                if ui
                    .add(Command::icon_only("Zoom out", Icon::ZoomOut))
                    .clicked()
                {
                    self.nav.zoom_center(2.0);
                }
                if ui
                    .add(Command::icon_only("Zoom in", Icon::ZoomIn))
                    .clicked()
                {
                    self.nav.zoom_center(0.5);
                }
                if ui
                    .add(
                        Command::new("Fit")
                            .icon(Icon::Fit)
                            .tooltip("Fit entire capture"),
                    )
                    .clicked()
                {
                    self.nav.fit();
                }
                divider(ui);
                if ui
                    .add(
                        Command::new("Measure")
                            .icon(Icon::Ruler)
                            .appearance(Appearance::Quiet)
                            .selected(self.sidebar_open && self.panel == Panel::Measure)
                            .tooltip("Open A–B measurements and place timing markers"),
                    )
                    .clicked()
                {
                    if self.sidebar_open && self.panel == Panel::Measure {
                        self.nav.measuring = !self.nav.measuring;
                    } else {
                        self.panel = Panel::Measure;
                        self.sidebar_open = true;
                        self.nav.measuring = self.nav.marker_range().is_none();
                    }
                }
                if ui
                    .add(
                        Command::new("Find")
                            .icon(Icon::Search)
                            .selected(self.sidebar_open && self.panel == Panel::Find)
                            .tooltip("Find an edge, input pattern, or pulse"),
                    )
                    .clicked()
                {
                    self.panel = Panel::Find;
                    self.sidebar_open = true;
                    self.nav.measuring = false;
                }
                trailing(ui, |ui| {
                    let packet_tooltip = if self.packet_list {
                        "Hide decoded packets"
                    } else {
                        "Show decoded packets"
                    };
                    if ui
                        .add(
                            Command::new("Packets")
                                .icon(Icon::Packets)
                                .appearance(Appearance::Quiet)
                                .selected(self.packet_list)
                                .tooltip(packet_tooltip),
                        )
                        .clicked()
                    {
                        self.packet_list = !self.packet_list;
                    }
                    divider(ui);
                    Command::new("?")
                        .tooltip("Waveform navigation")
                        .menu(ui, |ui| {
                            heading(ui, "Waveform navigation");
                            ui.label("Scroll or pinch to zoom");
                            ui.label("Drag to pan");
                            ui.label("Shift-drag to zoom into a range");
                            ui.label("Choose Measure to place A and B");
                            ui.label("Alt-scroll to scroll through inputs");
                            ui.separator();
                            let rate = self.capture.rate as f64;
                            key_value(
                                ui,
                                "Visible span",
                                &waveform::duration(self.nav.view.span / rate),
                            );
                            key_value(
                                ui,
                                "Capture duration",
                                &waveform::duration(self.capture.len() as f64 / rate),
                            );
                            if let Some(range) = self.nav.marker_range() {
                                key_value(
                                    ui,
                                    "A–B duration",
                                    &waveform::duration(range.len() as f64 / rate),
                                );
                            }
                        });
                    if ui.available_width() >= 103.0 {
                        metric(
                            ui,
                            format!(
                                "View {}",
                                waveform::duration(self.nav.view.span / self.capture.rate as f64)
                            ),
                        );
                    }
                    if ui.available_width() >= 120.0 {
                        ui.add_space(8.0);
                        metric(
                            ui,
                            format!(
                                "{} inputs · {}",
                                self.capture.channel_count(),
                                waveform::sample_rate(self.capture.rate)
                            ),
                        );
                    }
                });
            })
            .response
            .rect
            .bottom()
    }

    fn side(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        surface(SURFACE, Margin::same(12)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.horizontal(|ui| {
                for (panel, label) in [
                    (Panel::Inspect, "Inspect"),
                    (Panel::History, "History"),
                    (
                        Panel::Device,
                        if self.continuous_progress().is_some() {
                            "Recording"
                        } else {
                            "Device"
                        },
                    ),
                ] {
                    let selected = self.panel == panel
                        || panel == Panel::Inspect
                            && matches!(self.panel, Panel::Measure | Panel::Find);
                    if tabs::sidebar_tab(ui, label, selected).clicked() {
                        self.panel = panel;
                    }
                }
                trailing(ui, |ui| {
                    if ui
                        .add(Command::icon_only("Hide sidebar", Icon::Close))
                        .clicked()
                    {
                        self.sidebar_open = false;
                    }
                });
            });
            ui.add_space(9.0);
            rule(ui);
            if self.panel == Panel::Device && self.continuous_progress().is_none() {
                ui.add_space(8.0);
                crate::acquisition::capture_summary(ui, &self.library.settings, self.device_link());
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(10.0);
                    match self.panel {
                        Panel::Inspect => self.inspect(ui, &ctx),
                        Panel::History => self.history(ui, &ctx),
                        Panel::Device if self.continuous_progress().is_some() => {
                            self.recording_panel(ui)
                        }
                        Panel::Device => self.device_panel(ui, &ctx),
                        Panel::Measure => self.measurement_panel(ui, &ctx),
                        Panel::Find => self.search_panel(ui, &ctx),
                    }
                });
        });
    }

    fn inspect(&mut self, ui: &mut Ui, ctx: &Context) {
        if self.comparison.is_some() {
            heading(ui, "Primary capture");
            ui.label(RichText::new("Settings here apply to the primary view.").color(MUTED));
            ui.add_space(6.0);
        }
        if ui.add(Command::new("Analysis layout…")).clicked() {
            self.layout_open = true;
        }
        ui.add_space(7.0);
        ui.horizontal(|ui| {
            heading(ui, "Protocol decoders");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                Command::new("Add").icon(Icon::Add).menu(ui, |ui| {
                    for protocol in Protocol::ALL {
                        if menus::action(ui, protocol.name(), true) {
                            self.decoder_edit = Some((None, Decoder::new(protocol)));
                        }
                    }
                });
            });
        });
        ui.add_space(5.0);
        if self.decoders.is_empty() {
            ui.label(
                RichText::new("Add a decoder and select its signal channels.")
                    .size(12.0)
                    .color(MUTED),
            );
        }
        let mut changed = false;
        let mut remove = None;
        for (index, decoder) in self.decoders.iter_mut().enumerate() {
            Frame::new()
                .fill(RAISED)
                .corner_radius(7)
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (point, _) =
                            ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(
                            point.center(),
                            3.5,
                            protocol_color(decoder.protocol),
                        );
                        ui.label(RichText::new(decoder.protocol.name()).strong().size(13.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.push_id(index, |ui| {
                                Command::icon_only("Decoder options", Icon::More).menu(ui, |ui| {
                                    if ui
                                        .add(
                                            Command::new("Remove decoder")
                                                .appearance(Appearance::Quiet),
                                        )
                                        .clicked()
                                    {
                                        remove = Some(index);
                                        ui.close();
                                    }
                                });
                                if ui
                                    .add(Command::new("Edit").tooltip("Edit decoder settings"))
                                    .clicked()
                                {
                                    self.decoder_edit = Some((Some(index), decoder.clone()));
                                }
                                if ui
                                    .checkbox(&mut decoder.enabled, "Enabled")
                                    .on_hover_text("Enable decoder")
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                        });
                    });
                    ui.label(RichText::new(decoder.mapping()).size(11.5).color(MUTED));
                });
            ui.add_space(3.0);
        }
        if let Some(index) = remove {
            self.decoders.remove(index);
            changed = true;
        }
        if changed {
            self.update_decoders(ctx);
        }

        ui.add_space(13.0);
        rule(ui);
        ui.add_space(9.0);
        heading(ui, "Timing markers");
        ui.add_space(5.0);
        if let Some(sample) = self.capture.trigger_sample {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        Command::new("Zero at trigger")
                            .selected(self.nav.zero_at_trigger)
                            .tooltip(
                                "Use the trigger as time zero on the waveform and its markers",
                            ),
                    )
                    .clicked()
                {
                    self.nav.zero_at_trigger = !self.nav.zero_at_trigger;
                }
                if ui
                    .add(Command::new("Set A at trigger").appearance(Appearance::Quiet))
                    .clicked()
                {
                    self.nav.a = Some(sample);
                }
            });
            ui.add_space(4.0);
        }
        if self.nav.a.is_some() || self.nav.b.is_some() {
            self.timing_marker_card(ui);
        } else {
            ui.label(
                RichText::new("Use Measure to place A and B on the waveform.")
                    .size(12.0)
                    .color(MUTED),
            );
        }

        ui.add_space(13.0);
        rule(ui);
        ui.add_space(9.0);
        heading(ui, "Capture details");
        ui.add_space(4.0);
        key_value(ui, "Source", self.capture_source.label());
        if self.capture.interrupted() {
            key_value(ui, "Recording", "Interrupted");
        }
        key_value(ui, "Sample rate", &waveform::sample_rate(self.capture.rate));
        key_value(
            ui,
            "Capture duration",
            &waveform::duration(self.capture.len() as f64 / self.capture.rate as f64),
        );
        key_value(ui, "Samples", &waveform::grouped(self.capture.len()));
        key_value(ui, "Channels", &format!("{}", self.capture.channel_count()));
        if let Some(sample) = self.capture.trigger_sample {
            let time = waveform::duration(sample as f64 / self.capture.rate as f64);
            if ui
                .add(
                    Command::new(&format!("Go to trigger · {time}")).tooltip("Jump to trigger (J)"),
                )
                .clicked()
            {
                self.nav.jump_to_trigger(sample);
            }
        }
    }

    fn history(&mut self, ui: &mut Ui, ctx: &Context) {
        heading(ui, "Capture history");
        ui.add_space(7.0);
        if self.library.history.is_empty() {
            ui.label(
                RichText::new("Record or open a capture to add it here.")
                    .size(12.0)
                    .color(MUTED),
            );
            ui.add_space(6.0);
        }
        let mut open = None;
        for (i, entry) in self.library.history.iter().enumerate().rev() {
            let detail = format!(
                "{}  ·  {} channels  ·  {} samples",
                waveform::sample_rate(entry.rate),
                entry.channels,
                waveform::grouped(entry.samples)
            );
            Frame::new()
                .fill(if self.capture_source == CaptureSource::History(i) {
                    SELECTED
                } else {
                    RAISED
                })
                .corner_radius(7)
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    if buttons::selectable(
                        ui,
                        self.capture_source == CaptureSource::History(i),
                        RichText::new(&entry.name).strong(),
                    )
                    .clicked()
                    {
                        open = Some((entry.file.clone(), i));
                    }
                    ui.label(RichText::new(detail).size(11.0).color(MUTED));
                });
            ui.add_space(3.0);
        }
        if let Some((path, i)) = open {
            self.open_capture(ctx, path, Some(i));
        }
        if ui
            .add(Command::new("Open example").icon(Icon::Folder))
            .clicked()
        {
            self.load_demo(ctx);
        }
    }

    fn edit_decoder(&mut self, ctx: &Context) {
        let Some((index, mut draft)) = self.decoder_edit.take() else {
            return;
        };
        let mut open = true;
        let channels = self.capture.enabled_channels;
        let inputs = self.input_choices();
        let decoder_title = format!(
            "{} {} decoder",
            if index.is_some() { "Edit" } else { "Add" },
            draft.protocol.name()
        );
        let action = settings_window(
            ctx,
            SettingsWindow {
                id: egui::Id::new("decoder settings"),
                title: &decoder_title,
                default_pos: ctx.content_rect().center() - vec2(158.0, 150.0),
                width: 316.0,
            },
            &mut open,
            |_| (),
            |ui| {
                settings_group(ui, "Signal inputs", |ui| {
                    let fields: &[(&str, bool)] = match draft.protocol {
                        Protocol::Uart => &[("Input", false)],
                        Protocol::I2c => &[("Data (SDA)", false), ("Clock (SCL)", false)],
                        Protocol::Spi => &[
                            ("Clock", false),
                            ("MOSI", true),
                            ("MISO", true),
                            ("Chip select", true),
                        ],
                    };
                    for (index, &(label, optional)) in fields.iter().enumerate() {
                        let none = optional.then_some((decode::UNASSIGNED_PIN, "None"));
                        Property::settings(label)
                            .placeholder("Choose captured input")
                            .choice(
                                ui,
                                &mut draft.pins[index],
                                none.into_iter().chain(
                                    inputs.iter().map(|(pin, label)| (*pin, label.as_str())),
                                ),
                            );
                    }
                });
                if draft.protocol != Protocol::I2c {
                    settings_group(ui, "Protocol settings", |ui| {
                        if draft.protocol == Protocol::Uart {
                            Property::settings("Baud rate").step(100.0).count(
                                ui,
                                &mut draft.baud,
                                50..=40_000_000,
                                "",
                            );
                            Property::settings("Parity").choice(
                                ui,
                                &mut draft.parity,
                                [Parity::None, Parity::Even, Parity::Odd]
                                    .map(|option| (option, option.name())),
                            );
                            Property::settings("Stop bits").count(ui, &mut draft.stops, 1..=2, "");
                        } else {
                            Property::settings("SPI mode").choice(
                                ui,
                                &mut draft.spi_mode,
                                [
                                    (0, "0 · CPOL 0 / CPHA 0"),
                                    (1, "1 · CPOL 0 / CPHA 1"),
                                    (2, "2 · CPOL 1 / CPHA 0"),
                                    (3, "3 · CPOL 1 / CPHA 1"),
                                ],
                            );
                        }
                        let (label, range, toggle) = if draft.protocol == Protocol::Uart {
                            ("Data bits", 5..=9, "Inverted signal")
                        } else {
                            ("Bits per word", 1..=32, "Active-high select")
                        };
                        Property::settings(label).count(ui, &mut draft.bits, range, "");
                        Property::settings("Bit order").segments(
                            ui,
                            &mut draft.lsb,
                            &[(true, "LSB first", ""), (false, "MSB first", "")],
                        );
                        Property::settings(toggle).toggle(ui, &mut draft.alternate);
                    });
                }
                let mapping = draft.valid(channels);
                let clock = draft.supports_rate(self.capture.rate);
                let hint = match (draft.protocol, mapping, clock) {
                    (Protocol::I2c, false, _) if channels.count_ones() < 2 => {
                        Some(("Capture both SDA and SCL to decode I²C.", ERROR))
                    }
                    (Protocol::I2c, false, _)
                        if draft.pins[0] == draft.pins[1]
                            && capture::channel_enabled(channels, draft.pins[0]) =>
                    {
                        Some(("Choose different inputs for SDA and SCL.", ERROR))
                    }
                    (Protocol::I2c, false, _) => {
                        Some(("Choose captured inputs for SDA and SCL.", ERROR))
                    }
                    (Protocol::I2c, true, _) => {
                        Some(("Timing follows SCL. Address format is automatic.", MUTED))
                    }
                    (_, false, _) => {
                        Some(("Select distinct channels for the required inputs.", ERROR))
                    }
                    (_, true, false) => Some((
                        "The sample rate must be at least twice the baud rate.",
                        ERROR,
                    )),
                    _ => None,
                };
                if let Some((message, color)) = hint {
                    ui.label(RichText::new(message).color(color).size(11.5));
                }
                rule(ui);
                ui.horizontal(|ui| {
                    trailing(ui, |ui| {
                        if buttons::primary_button(ui, mapping && clock, "Apply").clicked() {
                            Some(true)
                        } else if ui.add(Command::new("Cancel")).clicked() {
                            Some(false)
                        } else {
                            None
                        }
                    })
                    .inner
                })
                .inner
            },
        )
        .and_then(|(_, action)| action);
        if action == Some(true) {
            if let Some(index) = index {
                self.decoders[index] = draft;
            } else {
                self.decoders.push(draft);
            }
            self.update_decoders(ctx);
        } else if action.is_none() && open {
            self.decoder_edit = Some((index, draft));
        }
    }

    fn shortcuts(&mut self, ctx: &Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        ctx.input(|input| {
            if input.modifiers.command {
                if input.key_pressed(Key::Z) {
                    if input.modifiers.shift {
                        self.nav.redo();
                    } else {
                        self.nav.undo();
                    }
                }
                return;
            }
            if self.decoder_edit.is_some() {
                return;
            }
            if input.key_pressed(Key::F) {
                self.nav.fit();
            }
            if input.key_pressed(Key::M) {
                self.nav.measuring = !self.nav.measuring;
                if self.nav.measuring {
                    self.panel = Panel::Measure;
                    self.sidebar_open = true;
                }
            }
            if input.key_pressed(Key::J)
                && let Some(sample) = self.capture.trigger_sample
            {
                self.nav.jump_to_trigger(sample);
            }
            if input.key_pressed(Key::Plus) || input.key_pressed(Key::Equals) {
                self.nav.zoom_center(0.5);
            }
            if input.key_pressed(Key::Minus) {
                self.nav.zoom_center(2.0);
            }
            if input.key_pressed(Key::ArrowLeft) {
                self.nav.pan_key(-0.15);
            }
            if input.key_pressed(Key::ArrowRight) {
                self.nav.pan_key(0.15);
            }
        });
    }

    fn status_bar(&self, ui: &mut Ui) {
        egui::Panel::bottom("status bar")
            .exact_size(29.0)
            .show_separator_line(true)
            .frame(
                Frame::new()
                    .fill(FOOTER)
                    .inner_margin(Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let read_error = self.capture.read_error();
                    let has_error = self.error || read_error.is_some() || self.truncated;
                    let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                    let tint = match &self.capture_job {
                        _ if has_error => ERROR,
                        CaptureJob::Recording {
                            phase: Some(Phase::Recording),
                            cancel,
                            ..
                        } if !cancel.load(Ordering::Relaxed) => ACCENT,
                        _ if self.capture_job.busy() || self.scan_running => WARNING,
                        _ => MUTED,
                    };
                    ui.painter().circle_filled(dot.center(), 2.6, tint);

                    if !self.recording_footer(ui) {
                        let exporting =
                            self.exporting_waveform.as_ref().map(|(format, progress)| {
                                ui.ctx()
                                    .request_repaint_after(std::time::Duration::from_millis(100));
                                if progress.cancelled() {
                                    "Cancelling waveform export…".to_owned()
                                } else {
                                    format!(
                                        "Exporting {} waveform · {}%",
                                        format.label(),
                                        progress.percent().min(99)
                                    )
                                }
                            });
                        let status = read_error.as_deref().unwrap_or_else(|| {
                            if let Some(status) = exporting.as_deref() {
                                status
                            } else if let Some(cancel) = &self.packet_export {
                                if cancel.load(Ordering::Relaxed) {
                                    "Cancelling packet export…"
                                } else {
                                    "Exporting decoded packets…"
                                }
                            } else if self.truncated && !self.error && !self.capture_job.busy() {
                                "Packet view capped · use Scope to inspect later traffic"
                            } else {
                                &self.status
                            }
                        });
                        let color = if has_error { ERROR } else { MUTED };
                        ui.add(
                            egui::Label::new(RichText::new(status).color(color).size(11.5))
                                .truncate(),
                        )
                        .on_hover_text(status);
                    }
                });
            });
    }

    fn workspace(&mut self, ui: &mut Ui) {
        Frame::new()
            .inner_margin(Margin::same(PANE_GAP))
            .show(ui, |ui| {
                let (bounds, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                let gap = f32::from(PANE_GAP);
                let side_width = if bounds.width() < 1060.0 {
                    314.0
                } else {
                    336.0
                };
                let side = self.sidebar_open.then(|| {
                    egui::Rect::from_min_max(
                        egui::pos2(bounds.right() - side_width, bounds.top()),
                        bounds.max,
                    )
                });
                let left = egui::Rect::from_min_max(
                    bounds.min,
                    egui::pos2(
                        side.map_or(bounds.right(), |side| side.left() - gap),
                        bounds.bottom(),
                    ),
                );
                let mut waveform = left;
                let live = self.show_live && self.continuous_progress().is_some();
                let packets = (self.packet_list && !live).then(|| {
                    let table_height = (bounds.height() * 0.29).clamp(195.0, 240.0);
                    waveform.max.y -= table_height + gap;
                    egui::Rect::from_min_max(
                        egui::pos2(left.left(), waveform.bottom() + gap),
                        left.max,
                    )
                });
                let inner = waveform.shrink(1.0);
                let tools_bottom =
                    child(ui, inner, "waveform tools", |ui| self.waveform_toolbar(ui));
                let mut canvas =
                    egui::Rect::from_min_max(egui::pos2(inner.left(), tools_bottom), inner.max);
                let alignment = if live { None } else { self.comparison_rows() };
                if let Some(alignment) = &alignment {
                    let mut reference = canvas;
                    if canvas.width() >= 850.0 {
                        let middle = canvas.center().x;
                        canvas.max.x = middle - gap / 2.0;
                        reference.min.x = middle + gap / 2.0;
                    } else {
                        let middle = canvas.center().y;
                        canvas.max.y = middle - gap / 2.0;
                        reference.min.y = middle + gap / 2.0;
                    }
                    child(ui, reference, "reference waveform", |ui| {
                        self.draw_comparison(ui, reference, alignment)
                    });
                    let top = child(ui, canvas, "primary comparison header", |ui| {
                        self.primary_comparison_header(ui)
                    });
                    canvas.min.y = top;
                }
                child(ui, canvas, "wave", |ui| {
                    if live {
                        let preview = self.shown_preview();
                        let labels = self
                            .reuse_live_labels
                            .then_some((self.capture.as_ref(), &self.nav.layout));
                        self.live_drawing.draw(ui, canvas, preview.as_ref(), labels);
                        return;
                    }
                    self.nav.measurement_pin = (self.sidebar_open && self.panel == Panel::Measure)
                        .then(|| self.measurement_pin());
                    let before = (self.nav.view, self.nav.row_offset);
                    if let Some(index) = waveform::draw(
                        ui,
                        canvas,
                        &self.capture,
                        &mut self.nav,
                        waveform::Annotations {
                            events: &self.events,
                            selected: self.selected,
                            longest_event: self.longest_event,
                            visible_protocols: &self.visible_protocols,
                            alignment: alignment.as_ref(),
                        },
                    ) {
                        self.selected = Some(index);
                        self.nav.reveal_packet = true;
                    }
                    if alignment.is_some() && before != (self.nav.view, self.nav.row_offset) {
                        ui.ctx().request_repaint();
                    }
                });
                ui.painter().rect_stroke(
                    waveform,
                    PANE_RADIUS,
                    egui::Stroke::new(1.0, LINE),
                    egui::StrokeKind::Inside,
                );
                if let Some(packets) = packets {
                    child(ui, packets, "packets panel", |ui| self.packets(ui));
                }
                if let Some(side) = side {
                    child(ui, side, "inspector", |ui| self.side(ui));
                }
            });
    }

    fn screenshot(&mut self, ctx: &Context) {
        let Some(path) = &self.screenshot else {
            return;
        };
        self.frames += 1;
        if self.frames == 120 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        let image = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            if let Err(error) = write_png(path, &image) {
                eprintln!("Could not save screenshot: {error}");
                std::process::exit(1);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.frames > 300 {
            eprintln!("Screenshot did not arrive from the window renderer.");
            std::process::exit(1);
        } else {
            ctx.request_repaint();
        }
    }
}

fn index_annotations(events: &[Event]) -> (usize, Vec<Protocol>) {
    let mut longest = 0;
    let mut observed = [false; Protocol::ALL.len()];
    for event in events {
        longest = longest.max(event.end - event.start);
        let index = Protocol::ALL
            .iter()
            .position(|&item| item == event.protocol)
            .unwrap();
        observed[index] = true;
    }
    (
        longest,
        Protocol::ALL
            .into_iter()
            .zip(observed)
            .filter_map(|(item, visible)| visible.then_some(item))
            .collect(),
    )
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|input| input.viewport().close_requested())
            && matches!(
                self.capture_job,
                CaptureJob::Recording {
                    progress: Some(_),
                    ..
                }
            )
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_after_recording = true;
            self.toggle_capture(&ctx);
        }
        self.receive(&ctx);
        if self.trace_view.is_none() {
            self.shortcuts(&ctx);
        }
        self.nav.tick(ctx.input(|input| input.time));
        let dropped =
            ctx.input(|input| input.raw.dropped_files.first().map(|f| f.path().to_owned()));
        if let Some(path) = dropped {
            self.open_capture(&ctx, path, None);
        }
        self.status_bar(ui);
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BACKGROUND))
            .show(ui, |ui| {
                if let Some(trace) = &mut self.trace_view {
                    let action = Frame::new()
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| trace.show(ui, self.window_buttons))
                        .inner;
                    match action {
                        Some(trace_view::Action::Back) => self.trace_view = None,
                        Some(trace_view::Action::Open) => self.choose_file(&ctx),
                        None => {}
                    }
                } else {
                    self.window_toolbar(ui);
                    self.workspace(ui);
                }
            });
        #[cfg(not(target_os = "macos"))]
        window::resize_edges(ui);
        self.show_device_info(&ctx);
        self.edit_decoder(&ctx);
        self.show_analysis_layout(&ctx);
        self.screenshot(&ctx);
    }
}

fn child<R>(ui: &mut Ui, rect: egui::Rect, id: &'static str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    add(&mut child)
}

fn write_png(path: &Path, image: &egui::ColorImage) -> Result<(), Box<dyn std::error::Error>> {
    let mut encoder = png::Encoder::new(
        BufWriter::new(std::fs::File::create(path)?),
        image.size[0] as u32,
        image.size[1] as u32,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    let mut stream = writer.stream_writer()?;
    let mut bytes = [0; 16 * 1024];
    for pixels in image.pixels.chunks(bytes.len() / 4) {
        let chunk = &mut bytes[..pixels.len() * 4];
        for (destination, pixel) in chunk.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
            destination.copy_from_slice(&pixel.to_array());
        }
        stream.write_all(chunk)?;
    }
    stream.finish()?;
    writer.finish()?;
    Ok(())
}

pub(crate) fn protocol_color(protocol: Protocol) -> Color32 {
    match protocol {
        Protocol::Uart => ACCENT,
        Protocol::I2c => Color32::from_rgb(196, 174, 254),
        Protocol::Spi => Color32::from_rgb(116, 203, 252),
    }
}

fn key_value(ui: &mut Ui, key: &str, value: &str) -> egui::Response {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).size(12.0).color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).size(12.0).color(TEXT).monospace())
        })
        .inner
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i2c_decoder_actions_stay_close_to_the_signal_inputs() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        let i2c = app
            .decoders
            .iter()
            .position(|decoder| decoder.protocol == Protocol::I2c)
            .unwrap();
        app.decoder_edit = Some((Some(i2c), app.decoders[i2c].clone()));
        let render = |app: &mut App| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(900.0, 655.0),
                    )),
                    ..Default::default()
                },
                |_| app.edit_decoder(&ctx),
            );
            output.textures_delta.clear();
            output.shapes
        };
        render(&mut app);
        let shapes = render(&mut app);
        let position = |label| {
            shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == label
                            && shape.clip_rect.contains(text.pos + text.galley.size()) =>
                    {
                        Some(text.pos)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing decoder dialog label {label}"))
        };
        let gap = position("Apply").y - position("Clock (SCL)").y;
        assert!(
            gap < 76.0,
            "distance from clock input to Apply: {gap:.1} points"
        );
        position("D1 · I²C SDA");
        position("D2 · I²C SCL");

        app.decoder_edit.as_mut().unwrap().1.pins[1] = 1;
        let shapes = render(&mut app);
        assert!(shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.text() == "Choose different inputs for SDA and SCL.")
        }));
    }

    #[test]
    fn focused_commands_activate_with_enter() {
        let ctx = Context::default();
        theme::install_dark(&ctx);
        let mut clicked = false;
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        for (step, events) in [Vec::new(), vec![enter]].into_iter().enumerate() {
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let response = ui.add(Command::new("Measure").icon(Icon::Ruler));
                    if step == 0 {
                        response.request_focus();
                    } else {
                        assert!(response.has_focus());
                        clicked = response.clicked();
                    }
                },
            );
            frame.textures_delta.clear();
        }
        assert!(clicked);
    }

    #[test]
    fn capture_context_and_sidebar_recovery_fit_the_minimum_window() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        let mut draw = |sidebar_open| {
            app.sidebar_open = sidebar_open;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(900.0, 655.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    app.window_toolbar(ui);
                    app.workspace(ui);
                },
            );
            output.textures_delta.clear();
            output
        };
        let shows = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().any(|shape| {
                if let egui::Shape::Text(text) = &shape.shape {
                    return text.galley.text() == label
                        && shape.clip_rect.contains(text.pos)
                        && shape.clip_rect.contains(text.pos + text.galley.size());
                }
                false
            })
        };
        let open = draw(true);
        assert!(shows(&open, "Example · Bench bring-up"));
        assert!(shows(&open, "Next capture"));
        let closed = draw(false);
        assert!(shows(&closed, "Show sidebar"));
        assert!(!shows(&closed, "Next capture"));
    }

    #[test]
    fn hover_keeps_controls_and_their_neighbors_in_place() {
        let measure = |ui: &mut Ui| {
            ui.add(
                Command::new("Measure")
                    .appearance(Appearance::Quiet)
                    .icon(Icon::Ruler)
                    .selected(false),
            )
        };
        let history = |ui: &mut Ui| buttons::selectable(ui, false, "Example capture");
        type AddControl = fn(&mut Ui) -> egui::Response;
        let cases: [(Layout, AddControl); 3] = [
            (Layout::left_to_right(Align::Center), measure),
            (Layout::right_to_left(Align::Center), measure),
            (Layout::top_down(Align::Min), history),
        ];
        for (layout, add_control) in cases {
            let ctx = Context::default();
            theme::install_dark(&ctx);
            let draw = |event| {
                let mut row = None;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(900.0, 655.0),
                        )),
                        events: vec![event],
                        ..Default::default()
                    },
                    |ui| {
                        row = Some(
                            ui.with_layout(layout, |ui| {
                                let control = add_control(ui);
                                (control, ui.add(Command::new("Neighbor")).rect)
                            })
                            .inner,
                        );
                    },
                );
                output.textures_delta.clear();
                row.unwrap()
            };

            let (idle, neighbor) = draw(egui::Event::PointerGone);
            let (hovered, hovered_neighbor) = draw(egui::Event::PointerMoved(idle.rect.center()));
            assert!(hovered.hovered());
            assert_eq!(
                hovered.rect, idle.rect,
                "hover changed the control's bounds"
            );
            assert_eq!(hovered_neighbor, neighbor, "hover moved the next command");
        }
    }
}
