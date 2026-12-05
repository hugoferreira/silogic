use super::{App, Message, protocol_color};
use crate::{
    decode::{self, Protocol, Scope},
    library, waveform,
};
use eframe::egui::{self, Context, FontId, Frame, Margin, RichText, TextEdit, Ui, vec2};
use egui_extras::{Column, TableBuilder};
use silogic_controls::{
    Appearance, Command, Icon, analysis_toolbar, segments, surface,
    theme::{ACCENT, ERROR, LINE, MUTED, PANE_GAP, RAISED, SURFACE, TEXT},
};
use std::{
    io::BufWriter,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

impl App {
    fn csv(&mut self, ctx: &Context) {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name("decoded-data.csv")
            .add_filter("CSV", &["csv"])
            .save_file()
        {
            let rows: Vec<_> = self
                .filtered
                .iter()
                .map(|&i| self.events[i].clone())
                .collect();
            let rate = self.capture.rate;
            self.worker(ctx, move || {
                Message::Saved(
                    library::write_atomic(&path, |file| {
                        decode::csv::displayed(file, rate, &rows).map_err(|err| err.to_string())
                    })
                    .map(|()| "Decoded data exported".into()),
                )
            });
        }
    }

    fn export_all_packets(&mut self, ctx: &Context) {
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("decoded-data.csv")
            .add_filter("CSV", &["csv"])
            .save_file()
        else {
            return;
        };
        let capture = self.capture.clone();
        let decoders = self.decoders.clone();
        let selection = decode::csv::Selection {
            range: match &self.decode_scope {
                Scope::Time(range) => Some(range.clone()),
                _ => None,
            },
            protocol: self.filter,
            text: self.search.trim().to_lowercase(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.packet_export = Some(cancel.clone());
        self.report("Exporting decoded packets…", false);
        self.worker(ctx, move || {
            let cancelled = || cancel.load(Relaxed);
            let mut stopped = false;
            let result = library::write_atomic(&path, |file| {
                let capture = capture.background_reader().map_err(|err| err.to_string())?;
                let folder = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                decode::csv::all(
                    &capture,
                    &decoders,
                    &selection,
                    folder,
                    BufWriter::new(file),
                    &cancelled,
                )
                .and_then(|()| {
                    if cancelled() {
                        Err(std::io::ErrorKind::Interrupted.into())
                    } else {
                        Ok(())
                    }
                })
                .map_err(|err| {
                    stopped = cancelled() && err.kind() == std::io::ErrorKind::Interrupted;
                    err.to_string()
                })
            });
            Message::PacketsExported(if stopped {
                Ok("Packet export cancelled".into())
            } else {
                result.map(|()| "Decoded data exported".into())
            })
        });
    }

    fn packet_actions(&mut self, ui: &mut Ui, ctx: &Context, compact: bool) {
        let command = if compact {
            Command::icon_only("Decode range and export", Icon::More)
        } else {
            Command::new("Decode range")
                .trailing_icon(Icon::ChevronDown)
                .appearance(Appearance::Quiet)
        };
        command.menu(ui, |ui| {
            let label = match &self.decode_scope {
                Scope::Full => "Showing the start of the capture".to_owned(),
                Scope::Time(range) => format!(
                    "{} – {}",
                    waveform::duration(range.start as f64 / self.capture.rate as f64),
                    waveform::duration(range.end as f64 / self.capture.rate as f64)
                ),
                Scope::Search { text, .. } => format!("Full search for {text:?}"),
            };
            ui.label(RichText::new(label).color(MUTED));
            let selected = self.nav.marker_range();
            let visible = self.nav.view.first.floor() as usize
                ..((self.nav.view.first + self.nav.view.span).ceil() as usize)
                    .min(self.capture.len());
            let mut chosen = None;
            for (label, scope) in [
                ("Decode from start", Some(Scope::Full)),
                ("Decode visible time", Some(Scope::Time(visible))),
                ("Decode between A and B", selected.map(Scope::Time)),
                (
                    "Search entire capture",
                    (!self.search.trim().is_empty() || self.filter.is_some()).then(|| {
                        Scope::Search {
                            protocol: self.filter,
                            text: self.search.trim().to_lowercase(),
                        }
                    }),
                ),
            ] {
                if ui
                    .add_enabled(
                        !self.decoders.is_empty() && scope.is_some(),
                        Command::new(label),
                    )
                    .clicked()
                {
                    chosen = scope;
                }
            }
            if let Some(scope) = chosen {
                ui.close();
                self.decode_scope = scope;
                self.decode(ctx);
            }
            if self.decoding && ui.add(Command::new("Cancel decode")).clicked() {
                ui.close();
                self.decoder_generation.fetch_add(1, Relaxed);
                self.decoding = false;
                self.report("Packet decode cancelled", false);
            }
            ui.separator();
            if let Some(cancel) = &self.packet_export {
                if ui
                    .add_enabled(!cancel.load(Relaxed), Command::new("Cancel packet export"))
                    .clicked()
                {
                    cancel.store(true, Relaxed);
                    ui.close();
                }
            } else {
                if ui
                    .add_enabled(
                        !self.filtered.is_empty(),
                        Command::new("Export displayed rows…").icon(Icon::Download),
                    )
                    .clicked()
                {
                    ui.close();
                    self.csv(ctx);
                }
                if ui
                    .add_enabled(
                        !self.decoders.is_empty(),
                        Command::new("Export all matches…").icon(Icon::Download),
                    )
                    .clicked()
                {
                    ui.close();
                    self.export_all_packets(ctx);
                }
            }
        });
    }

    pub(super) fn packets(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        surface(SURFACE, Margin::same(0)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            Frame::new()
                .inner_margin(Margin::symmetric(12, 5))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    let count = waveform::grouped(self.filtered.len());
                    let compact = ui.available_width() < 560.0;
                    analysis_toolbar::show(
                        ui,
                        "Decoded packets",
                        Some((&count, ACCENT)),
                        560.0,
                        |ui, section| match section {
                            analysis_toolbar::Section::Controls => {
                                ui.add_space(8.0);
                                ui.allocate_ui(vec2(172.0, 26.0), |ui| {
                                    if segments(
                                        ui,
                                        &mut self.filter,
                                        &[
                                            (None, "All", "Show every protocol"),
                                            (Some(Protocol::Uart), "UART", "Show UART packets"),
                                            (Some(Protocol::I2c), "I²C", "Show I²C packets"),
                                            (Some(Protocol::Spi), "SPI", "Show SPI packets"),
                                        ],
                                    ) {
                                        self.filter_events();
                                    }
                                });
                            }
                            analysis_toolbar::Section::Actions => {
                                self.packet_actions(ui, &ctx, compact);
                                let response = ui
                                    .add(
                                        TextEdit::singleline(&mut self.search)
                                            .hint_text("Search packets")
                                            .desired_width(120.0),
                                    )
                                    .on_hover_text("Filter displayed packets, or press Enter to search the entire capture.");
                                if response.changed() {
                                    self.filter_events();
                                }
                                if response.lost_focus()
                                    && ui.input(|input| input.key_pressed(egui::Key::Enter))
                                    && !self.decoders.is_empty()
                                {
                                    let text = self.search.trim().to_lowercase();
                                    self.decode_scope = if text.is_empty() && self.filter.is_none() {
                                        Scope::Full
                                    } else {
                                        Scope::Search { protocol: self.filter, text }
                                    };
                                    self.decode(&ctx);
                                }
                            }
                        },
                    );
                });
            self.packet_table(ui);
        });
    }

    fn packet_table(&mut self, ui: &mut Ui) {
        const ROW_HEIGHT: f32 = 23.0;
        let empty = self.filtered.is_empty();
        let mut pick = None;
        let height = ui.available_height() - ROW_HEIGHT - ui.spacing().item_spacing.y;
        let mut table = TableBuilder::new(ui)
            .id_salt("packets")
            .column(Column::remainder())
            .max_scroll_height((height - f32::from(PANE_GAP)).max(0.0))
            .min_scrolled_height(0.0)
            .auto_shrink([false, empty])
            .animate_scrolling(false)
            .striped(false)
            .sense(egui::Sense::click());

        if std::mem::take(&mut self.nav.reveal_packet)
            && let Some(row) = self
                .selected
                .and_then(|s| self.filtered.binary_search(&s).ok())
        {
            table = table.scroll_to_row(row, Some(egui::Align::Center));
        }
        table
            .header(ROW_HEIGHT, |mut row| {
                row.col(|ui| {
                    ui.painter().rect_filled(ui.max_rect(), 0, RAISED);
                    let labels = ui.fonts_mut(|fonts| {
                        ["Time", "Protocol", "Value", "Details"].map(|label| {
                            fonts.layout(
                                label.into(),
                                FontId::proportional(11.5),
                                MUTED,
                                f32::INFINITY,
                            )
                        })
                    });
                    paint_packet_cells(ui, labels, [MUTED; 4]);
                });
            })
            .body(|body| {
                // Adjacent rows often share protocol and detail text. Galleys
                // are reused only within this frame, while their atlas is live.
                let mut previous = [None, None, None];
                body.rows(ROW_HEIGHT, self.filtered.len(), |mut row| {
                    let index = self.filtered[row.index()];
                    let event = &self.events[index];
                    row.set_selected(self.selected == Some(index));
                    let (_, response) = row.col(|ui| {
                        let rect = ui.max_rect();
                        if !ui.is_rect_visible(rect) {
                            return;
                        }
                        ui.painter().hline(
                            rect.x_range(),
                            rect.bottom(),
                            egui::Stroke::new(1.0, LINE),
                        );
                        let time =
                            waveform::duration(event.start as f64 / self.capture.rate as f64);
                        let colors = [
                            TEXT,
                            protocol_color(event.protocol),
                            TEXT,
                            if event.warning { ERROR } else { MUTED },
                        ];
                        let labels = ui.fonts_mut(|fonts| {
                            let time =
                                fonts.layout(time, FontId::monospace(11.5), TEXT, f32::INFINITY);
                            let text = [event.protocol.name(), &event.value, &event.detail];
                            let sizes = [
                                FontId::proportional(12.0),
                                FontId::monospace(11.5),
                                FontId::proportional(12.0),
                            ];
                            let [protocol, value, detail] = std::array::from_fn(|column| {
                                let key = (text[column], colors[column + 1]);
                                let saved: &mut Option<(_, Arc<egui::Galley>)> =
                                    &mut previous[column];
                                if let Some((old, galley)) = saved
                                    && *old == key
                                {
                                    return galley.clone();
                                }
                                let galley = fonts.layout(
                                    key.0.to_owned(),
                                    sizes[column].clone(),
                                    key.1,
                                    f32::INFINITY,
                                );
                                *saved = Some((key, galley.clone()));
                                galley
                            });
                            [time, protocol, value, detail]
                        });
                        paint_packet_cells(ui, labels, colors);
                    });
                    if response.clicked() {
                        pick = Some(index);
                    }
                });
            });
        if empty {
            let message = if self.decoding {
                "Decoding capture…"
            } else if self.decoders.is_empty() {
                "Add a protocol decoder to see packets."
            } else if self.events.is_empty() {
                "No packets found. Check the channel mapping and decoder settings."
            } else {
                "No matching packets."
            };
            Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
                ui.label(RichText::new(message).color(MUTED));
            });
        }
        if let Some(index) = pick {
            let event = &self.events[index];
            self.selected = Some(index);
            self.nav.focus(event.start, event.end);
        }
    }
}

// Paint four independent text columns in one table cell to keep one UI and hit
// target per virtual row.
fn paint_packet_cells(ui: &Ui, labels: [Arc<egui::Galley>; 4], colors: [egui::Color32; 4]) {
    let rect = ui.max_rect();
    let painter = ui.painter();
    let width = (rect.width() - 28.0).max(0.0);
    let positions = [0.0, 0.21, 0.37, 0.53, 1.0].map(|x| rect.left() + 14.0 + x * width);
    for (index, (galley, color)) in labels.into_iter().zip(colors).enumerate() {
        let left = positions[index];
        let position = egui::Align2::LEFT_CENTER
            .anchor_size(egui::pos2(left, rect.center().y), galley.size())
            .min;
        if galley.mesh_bounds.max.x + left <= positions[index + 1]
            && galley.size().y <= rect.height()
        {
            painter.galley(position, galley, color);
        } else {
            let clip = egui::Rect::from_x_y_ranges(left..=positions[index + 1], rect.y_range());
            painter.with_clip_rect(clip).galley(position, galley, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{capture::Capture, decode::Event, waveform::Navigation};

    #[test]
    fn packet_table_reveals_and_selects_a_filtered_row_far_from_the_start() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        app.capture = Arc::new(Capture::new(
            "Packets".into(),
            1_000_000,
            vec!["D0".into()],
            vec![0; 30_000],
        ));
        app.nav = Navigation::new(app.capture.len());
        app.nav.view.span = 20.0;
        app.events = (0..10_000)
            .map(|index| Event {
                start: index * 3,
                end: index * 3 + 1,
                decoder: 0,
                protocol: Protocol::Spi,
                value: format!("Packet {index}"),
                detail: String::new(),
                warning: false,
            })
            .collect();
        app.filtered = (0..app.events.len()).step_by(2).collect();

        let draw = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(500.0, 140.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| app.packet_table(ui),
            );
            output.textures_delta.clear();
            output
        };
        let text = |out: egui::FullOutput, value: &str| {
            out.shapes.into_iter().find_map(|item| {
                if let egui::Shape::Text(shape) = item.shape
                    && shape.galley.text() == value
                    && item.clip_rect.contains(shape.pos)
                {
                    return Some(shape.pos + shape.galley.size() / 2.0);
                }
                None
            })
        };
        let header = text(draw(&mut app, vec![]), "Time").unwrap();

        let index = 9_998;
        app.selected = Some(index);
        app.nav.reveal_packet = true;
        draw(&mut app, vec![]);
        assert!(!app.nav.reveal_packet);
        assert_eq!(text(draw(&mut app, vec![]), "Time"), Some(header));
        let pos = text(draw(&mut app, vec![]), "Packet 9998").unwrap();

        app.selected = None;
        draw(&mut app, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(
                &mut app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        assert_eq!(app.selected, Some(index));
        let view = app.nav.view;
        assert!((view.first..view.first + view.span).contains(&(app.events[index].start as f64)));
    }
}
