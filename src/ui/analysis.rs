use super::{App, Message, child};
use crate::{
    capture::{self, Capture, channel_indices},
    library,
    session::{self, Bookmark, Bus, Radix, Reference, Session, Workspace},
    waveform::{self, Annotations, Navigation},
};
use eframe::egui::{self, Context, Rect, RichText, ScrollArea, TextEdit, Ui, vec2};
use silogic_controls::{
    Appearance, Command, Icon, Property, SettingsWindow, Toolbar, heading, settings_group,
    settings_window, theme::MUTED, trailing,
};
use std::sync::Arc;

pub(super) struct Comparison {
    capture: Arc<Capture>,
    nav: Navigation,
    linked: bool,
    decoders: Vec<crate::decode::Decoder>,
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
                })
            };
            Message::Compared(result.map(Box::new))
        });
    }

    pub(super) fn draw_comparison(&mut self, ui: &mut Ui, bounds: Rect) {
        let Some(reference) = &mut self.comparison else {
            return;
        };
        let mut close = false;
        let bar = Toolbar::Panel
            .show(ui, |ui| {
                heading(ui, "Reference");
                ui.add(egui::Label::new(&reference.capture.title).truncate());
                trailing(ui, |ui| {
                    close = ui
                        .add(Command::icon_only("Close comparison", Icon::Close))
                        .clicked();
                    if ui
                        .add(
                            Command::new("Link time")
                                .selected(reference.linked)
                                .tooltip("Pan and zoom both captures on the same time axis"),
                        )
                        .clicked()
                    {
                        reference.linked = !reference.linked;
                    }
                });
            })
            .response
            .rect;
        let canvas = Rect::from_min_max(egui::pos2(bounds.left(), bar.bottom()), bounds.max);
        reference.nav.tick(ui.input(|input| input.time));
        if reference.linked {
            reference.nav.synchronize(self.nav.align_view(
                &self.capture,
                &reference.nav,
                &reference.capture,
            ));
        }
        let before = reference.nav.view;
        child(ui, canvas, "reference trace", |ui| {
            waveform::draw(
                ui,
                canvas,
                &reference.capture,
                &mut reference.nav,
                Annotations {
                    events: &[],
                    selected: None,
                    longest_event: 0,
                    visible_protocols: &[],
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
