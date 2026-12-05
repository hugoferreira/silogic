use super::{App, Message, child, index_annotations};
use crate::{
    capture::{self, Capture, channel_indices},
    decode::{self, Event, Protocol},
    library,
    session::{self, Bookmark, Bus, Radix, Reference, Session, Workspace},
    waveform::{self, AlignedRows, Annotations, Navigation},
};
use eframe::egui::{self, Context, Rect, RichText, ScrollArea, TextEdit, Ui, vec2};
use silogic_controls::{
    Appearance, Command, Icon, Property, SettingsWindow, heading, settings_group, settings_window,
    theme::{MUTED, SURFACE},
    trailing,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct Comparison {
    capture: Arc<Capture>,
    nav: Navigation,
    linked: bool,
    decoders: Vec<crate::decode::Decoder>,
    events: Vec<Event>,
    protocols: Vec<Protocol>,
    longest_event: usize,
    decode_job: Option<Arc<AtomicBool>>,
}

impl From<Reference> for Comparison {
    fn from(reference: Reference) -> Self {
        let mut nav = Navigation::new(reference.capture.len());
        let decoders = reference.state.restore(&mut nav);
        Self {
            capture: reference.capture,
            nav,
            linked: reference.linked,
            decoders,
            events: Vec::new(),
            protocols: Vec::new(),
            longest_event: 0,
            decode_job: None,
        }
    }
}

impl Drop for Comparison {
    fn drop(&mut self) {
        if let Some(job) = &self.decode_job {
            job.store(true, Ordering::Relaxed);
        }
    }
}

impl App {
    pub(super) fn save_session(&mut self, ctx: &Context) {
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{}.{}", self.capture.title, session::EXTENSION))
            .add_filter("SiLogic analysis session", &[session::EXTENSION])
            .save_file()
        else {
            return;
        };
        let state = Workspace {
            primary: Session::snapshot(&self.capture, &self.nav, &self.decoders),
            reference: self.comparison.as_ref().map(|reference| Reference {
                capture: reference.capture.clone(),
                state: Session::snapshot(&reference.capture, &reference.nav, &reference.decoders),
                linked: reference.linked,
            }),
        };
        let capture = self.capture.clone();
        self.report("Saving analysis session…", false);
        self.worker(ctx, move || {
            let result =
                library::write_atomic(&path, |file| session::write(file, &capture, &state));
            Message::Saved(result.map(|()| "Analysis session saved".into()))
        });
    }

    pub(super) fn choose_comparison(&mut self, ctx: &Context) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "Captures and sessions",
                &["silogic", "sr", session::EXTENSION],
            )
            .pick_file()
        else {
            return;
        };
        self.opening_comparison = true;
        self.report("Opening reference capture…", false);
        self.worker(ctx, move || {
            let result = if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(session::EXTENSION))
            {
                session::open(&path).map(|(capture, state)| {
                    Comparison::from(Reference {
                        capture,
                        state: state.primary,
                        linked: false,
                    })
                })
            } else {
                capture::open(&path).map(|capture| Comparison {
                    nav: Navigation::new(capture.len()),
                    capture,
                    linked: false,
                    decoders: Vec::new(),
                    events: Vec::new(),
                    protocols: Vec::new(),
                    longest_event: 0,
                    decode_job: None,
                })
            };
            Message::Compared(result.map(Box::new))
        });
    }

    pub(super) fn prepare_comparison(&mut self, ctx: &Context) {
        let Some(reference) = &mut self.comparison else {
            return;
        };
        self.packet_list = false;
        if reference.decoders.is_empty() {
            reference.decoders = self
                .decoders
                .iter()
                .filter(|decoder| decoder.valid(reference.capture.enabled_channels))
                .cloned()
                .collect();
        }
        if !reference.decoders.iter().any(|decoder| decoder.enabled) {
            return;
        }
        let capture = reference.capture.clone();
        let decoders = reference.decoders.clone();
        let job = Arc::new(AtomicBool::new(false));
        reference.decode_job = Some(job.clone());
        self.worker(ctx, move || {
            let result = capture
                .background_reader()
                .map_err(|error| error.to_string())
                .and_then(|capture| {
                    let (events, _) =
                        decode::run_cancellable(&capture, &decoders, &decode::Scope::Full, || {
                            job.load(Ordering::Relaxed)
                        });
                    capture.read_error().map_or(Ok(events), Err)
                });
            Message::ReferenceDecoded(job, result)
        });
    }

    pub(super) fn finish_reference_decode(
        &mut self,
        job: Arc<AtomicBool>,
        result: Result<Vec<Event>, String>,
    ) {
        let Some(reference) = &mut self.comparison else {
            return;
        };
        if !reference
            .decode_job
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, &job))
        {
            return;
        }
        reference.decode_job = None;
        match result {
            Ok(events) => {
                (reference.longest_event, reference.protocols) = index_annotations(&events);
                reference.events = events;
            }
            Err(error) => self.report(format!("Could not decode reference capture. {error}"), true),
        }
    }

    pub(super) fn comparison_rows(&self) -> Option<AlignedRows> {
        let reference = self.comparison.as_ref()?;
        Some(AlignedRows::new(
            (
                &self.capture,
                &self.nav.layout,
                self.visible_protocols.len(),
            ),
            (
                &reference.capture,
                &reference.nav.layout,
                reference.protocols.len(),
            ),
        ))
    }

    pub(super) fn primary_comparison_header(&self, ui: &mut Ui) -> f32 {
        comparison_header(ui, "Primary", &self.capture, &self.nav, 0.0, None, |_| ());
        ui.cursor().top()
    }

    pub(super) fn draw_comparison(&mut self, ui: &mut Ui, bounds: Rect, alignment: &AlignedRows) {
        let Some(reference) = &mut self.comparison else {
            return;
        };
        reference.nav.tick(ui.input(|input| input.time));
        if reference.linked {
            reference.nav.synchronize(self.nav.align_view(
                &self.capture,
                &reference.nav,
                &reference.capture,
            ));
        }
        let start = |nav: &Navigation, capture: &Capture| {
            (nav.view.first - nav.time_origin(capture) as f64) / capture.rate as f64
        };
        let delta = start(&reference.nav, &reference.capture) - start(&self.nav, &self.capture);
        let mut close = false;
        let mut linked = reference.linked;
        comparison_header(
            ui,
            "Reference",
            &reference.capture,
            &reference.nav,
            179.0,
            Some(delta),
            |ui| {
                close = ui
                    .add(Command::icon_only(
                        "Close reference comparison",
                        Icon::Close,
                    ))
                    .clicked();
                if ui
                    .add(
                        Command::new("Link pan & zoom").selected(linked).tooltip(
                            "Synchronize pan and zoom using the time zero of each capture",
                        ),
                    )
                    .clicked()
                {
                    linked = !linked;
                }
            },
        );
        if linked && !reference.linked {
            reference.nav.synchronize(self.nav.align_view(
                &self.capture,
                &reference.nav,
                &reference.capture,
            ));
        }
        reference.linked = linked;
        let canvas = Rect::from_min_max(egui::pos2(bounds.left(), ui.cursor().top()), bounds.max);
        let before = reference.nav.view;
        let rows_before = self.nav.row_offset;
        reference.nav.row_offset = rows_before;
        child(ui, canvas, "reference trace", |ui| {
            waveform::draw(
                ui,
                canvas,
                &reference.capture,
                &mut reference.nav,
                Annotations {
                    events: &reference.events,
                    selected: None,
                    longest_event: reference.longest_event,
                    visible_protocols: &reference.protocols,
                    alignment: Some(alignment),
                },
            );
        });
        if reference.linked && reference.nav.view != before {
            self.nav.set_view(reference.nav.align_view(
                &reference.capture,
                &self.nav,
                &self.capture,
            ));
        }
        if reference.nav.row_offset != rows_before {
            self.nav.row_offset = reference.nav.row_offset;
        }
        if close {
            self.comparison = None;
        }
    }

    pub(super) fn show_analysis_layout(&mut self, ctx: &Context) {
        if !self.layout_open {
            return;
        }
        let mut open = self.layout_open;
        let enabled = self.capture.enabled_channels;
        let rate = self.capture.rate;
        let layout = &mut self.nav.layout;
        let mut jump = None;
        settings_window(
            ctx,
            SettingsWindow {
                id: egui::Id::new("analysis layout"),
                title: "Analysis layout",
                default_pos: ctx.content_rect().right_top() + vec2(-420.0, 68.0),
                width: 378.0,
            },
            &mut open,
            |_| (),
            |ui| {
                ScrollArea::vertical().max_height((ctx.content_rect().height() - 180.0).max(180.0))
                    .show(ui, |ui| {
                        ui.collapsing("Channel names and order", |ui| {
                            let mut order: Vec<_> = layout.pins(enabled).collect();
                            let mut swap = None;
                            for (row, &pin) in order.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.label(format!("D{pin}"));
                                    ui.add(TextEdit::singleline(&mut layout.aliases[pin])
                                        .hint_text(&self.capture.names[pin]).char_limit(64).desired_width(158.0));
                                    if ui.add_enabled(row > 0, Command::new("Up").appearance(Appearance::Quiet)).clicked() {
                                        swap = Some((row, row - 1));
                                    }
                                    if ui.add_enabled(row + 1 < order.len(), Command::new("Down").appearance(Appearance::Quiet)).clicked() {
                                        swap = Some((row, row + 1));
                                    }
                                });
                            }
                            if let Some((a, b)) = swap {
                                order.swap(a, b);
                                layout.order = order;
                            }
                        });
                        settings_group(ui, "Buses", |ui| {
                            let mut remove = None;
                            for (index, bus) in layout.buses.iter_mut().enumerate() {
                                if edit_bus(ui, index, bus, enabled) {
                                    remove = Some(index);
                                }
                            }
                            if let Some(index) = remove {
                                layout.buses.remove(index);
                            }
                            if ui.add(Command::new("Add bus").icon(Icon::Add)).clicked() {
                                layout.buses.push(Bus {
                                    name: format!("Bus {}", layout.buses.len() + 1),
                                    pins: channel_indices(enabled).take(2).collect(),
                                    radix: Radix::Hex,
                                });
                            }
                        });
                        settings_group(ui, "Bookmarks", |ui| {
                            let mut remove = None;
                            for (index, mark) in layout.bookmarks.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.add(TextEdit::singleline(&mut mark.name).char_limit(64).desired_width(152.0));
                                    if ui.add(Command::new(&waveform::duration(mark.sample as f64 / rate as f64))
                                        .tooltip("Jump to bookmark")).clicked()
                                    {
                                        jump = Some(mark.sample);
                                    }
                                    if ui.add(Command::icon_only("Remove bookmark", Icon::Close)).clicked() {
                                        remove = Some(index);
                                    }
                                });
                            }
                            if let Some(index) = remove {
                                layout.bookmarks.remove(index);
                            }
                            if ui.add(Command::new("Add bookmark").icon(Icon::Add)
                                .tooltip("Bookmark the last search result, marker A, or the center of the view")).clicked()
                            {
                                let sample = self.nav.search_hit.or(self.nav.a)
                                    .unwrap_or((self.nav.view.first + self.nav.view.span * 0.5) as usize);
                                layout.bookmarks.push(Bookmark { name: format!("Bookmark {}", layout.bookmarks.len() + 1), sample });
                            }
                        });
                    });
            },
        );
        self.layout_open = open;
        if let Some(sample) = jump {
            self.nav.jump(
                sample,
                self.nav.view.span.min(self.capture.len() as f64 / 16.0),
            );
        }
    }
}

fn edit_bus(ui: &mut Ui, index: usize, bus: &mut Bus, enabled: u16) -> bool {
    let mut remove = false;
    ui.push_id(index, |ui| {
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut bus.name)
                    .hint_text("Bus name")
                    .char_limit(64)
                    .desired_width(154.0),
            );
            if ui
                .add(Command::icon_only("Remove bus", Icon::Close))
                .clicked()
            {
                remove = true;
            }
        });
        Property::settings("Display").choice(
            ui,
            &mut bus.radix,
            [
                (Radix::Hex, "Hexadecimal"),
                (Radix::Binary, "Binary"),
                (Radix::Decimal, "Decimal"),
            ],
        );
        let order = bus
            .pins
            .iter()
            .map(|pin| format!("D{pin}"))
            .collect::<Vec<_>>()
            .join(" → ");
        ui.label(
            RichText::new(format!("MSB to LSB  {order}"))
                .color(MUTED)
                .size(11.5),
        );
        ui.horizontal_wrapped(|ui| {
            for pin in channel_indices(enabled) {
                let position = bus.pins.iter().position(|&selected| selected == pin);
                if ui
                    .add_enabled(
                        position.is_none() || bus.pins.len() > 1,
                        Command::new(&format!("D{pin}"))
                            .selected(position.is_some())
                            .tooltip("Click to remove or append as the least significant bit"),
                    )
                    .clicked()
                {
                    match position {
                        Some(position) => {
                            bus.pins.remove(position);
                        }
                        None => bus.pins.push(pin),
                    }
                }
            }
        });
    });
    remove
}

fn comparison_header(
    ui: &mut Ui,
    role: &str,
    capture: &Capture,
    nav: &Navigation,
    reserved: f32,
    delta: Option<f64>,
    actions: impl FnOnce(&mut Ui),
) {
    egui::Frame::new()
        .fill(SURFACE)
        .inner_margin(egui::Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                heading(ui, role);
                let width = (ui.available_width() - reserved).max(28.0);
                ui.allocate_ui_with_layout(
                    vec2(width, 28.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(egui::Label::new(&capture.title).truncate())
                            .on_hover_text(&capture.title);
                    },
                );
                trailing(ui, actions);
            });
            let zero = if nav.zero_at_trigger && capture.trigger_sample.is_some() {
                "trigger"
            } else {
                "start"
            };
            let mut detail = format!("{} · 0 at {zero}", waveform::sample_rate(capture.rate));
            if let Some(delta) = delta {
                detail.push_str(&format!(" · View start Δ {}", waveform::duration(delta)));
            }
            ui.add(egui::Label::new(RichText::new(&detail).size(11.5).color(MUTED)).truncate())
                .on_hover_text(detail);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_view_preserves_its_extent_until_linking_is_enabled() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        let capture = Arc::new(Capture::new(
            "Reference".into(),
            6_000_000,
            app.capture.names.clone(),
            vec![0; 24_000],
        ));
        let mut nav = Navigation::new(capture.len());
        let independent = waveform::View {
            first: 1_000.0,
            span: 2_000.0,
        };
        nav.view = independent;
        app.comparison = Some(Box::new(
            Reference {
                state: Session::snapshot(&capture, &nav, &[]),
                capture,
                linked: false,
            }
            .into(),
        ));
        app.nav.view = waveform::View {
            first: 12_000.0,
            span: 6_000.0,
        };
        let bounds = Rect::from_min_size(egui::Pos2::ZERO, vec2(480.0, 420.0));
        for linked in [false, true] {
            app.comparison.as_mut().unwrap().linked = linked;
            let alignment = app.comparison_rows().unwrap();
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(bounds),
                    ..Default::default()
                },
                |ui| app.draw_comparison(ui, bounds, &alignment),
            );
            frame.textures_delta.clear();
            let view = app.comparison.as_ref().unwrap().nav.view;
            let expected = if linked {
                waveform::View {
                    first: 6_000.0,
                    span: 3_000.0,
                }
            } else {
                independent
            };
            assert_eq!((view.first, view.span), (expected.first, expected.span));
        }
    }
}
