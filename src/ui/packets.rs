use super::{App, Message, protocol_color};
use crate::{
    decode::{self, Protocol, Scope},
    library, waveform,
};
use eframe::egui::{self, Context, FontId, Frame, Margin, RichText, TextEdit, Ui, vec2};
use egui_extras::{Column, TableBuilder};
use silogic_controls::{
    Command, Icon, heading, segments, surface,
    theme::{ERROR, LINE, MUTED, PANE_GAP, RAISED, SURFACE, TEXT},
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
            range: self.decode_scope.range().cloned(),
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

    fn packet_scope_label(&self) -> String {
        match &self.decode_scope {
            Scope::Full => "Capture start".into(),
            Scope::Time(range) | Scope::Markers(range) => {
                let kind = if matches!(self.decode_scope, Scope::Markers(_)) {
                    "A–B snapshot"
                } else {
                    "Viewport snapshot"
                };
                let time = |sample| waveform::duration(self.nav.time_at(&self.capture, sample));
                format!("{kind} · {} to {}", time(range.start), time(range.end))
            }
            Scope::Search { protocol, text } => {
                let protocol = protocol.map_or("all protocols", Protocol::name);
                if text.is_empty() {
                    format!("Full capture · {protocol}")
                } else {
                    format!("Full capture · {protocol} · {text:?}")
                }
            }
        }
    }

    fn packet_scope(&mut self, ui: &mut Ui, ctx: &Context) {
        Command::new("Scope")
            .trailing_icon(Icon::ChevronDown)
            .tooltip("Choose the time range or search the full capture")
            .menu(ui, |ui| {
                let selected = self.nav.marker_range();
                let visible = self.nav.view.first.floor() as usize
                    ..((self.nav.view.first + self.nav.view.span).ceil() as usize)
                        .min(self.capture.len());
                let mut chosen = None;
                for (label, scope) in [
                    ("Decode from start", Some(Scope::Full)),
                    ("Decode visible time", Some(Scope::Time(visible))),
                    ("Decode between A and B", selected.map(Scope::Markers)),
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
            });
    }

    fn packet_exports(&mut self, ui: &mut Ui, ctx: &Context) {
        Command::new("Export CSV").icon(Icon::Download).trailing_icon(Icon::ChevronDown).menu(ui, |ui| {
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
                        Command::new("Export displayed rows…").tooltip("Export the filtered rows currently in the table"),
                    )
                    .clicked()
                {
                    ui.close();
                    self.csv(ctx);
                }
                if ui
                    .add_enabled(
                        !self.decoders.is_empty(),
                        Command::new("Export all matches…").tooltip("Apply the current filters to the selected time range, including results beyond the display limit"),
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
                    ui.horizontal_wrapped(|ui| {
                        heading(ui, "Packets");
                        ui.label(RichText::new(format!(
                            "{} of {} decoded{}",
                            waveform::grouped(self.filtered.len()),
                            waveform::grouped(self.events.len()),
                            if self.truncated { " · display limit" } else { "" },
                        )).color(MUTED));
                        ui.allocate_ui(vec2(172.0, 26.0), |ui| {
                            if segments(ui, &mut self.filter, &[
                                (None, "All", "Show every protocol"),
                                (Some(Protocol::Uart), "UART", "Show UART packets"),
                                (Some(Protocol::I2c), "I²C", "Show I²C packets"),
                                (Some(Protocol::Spi), "SPI", "Show SPI packets"),
                            ]) {
                                self.filter_events();
                            }
                        });
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Filter");
                        let response = ui.add(TextEdit::singleline(&mut self.search)
                            .hint_text("Value or details").desired_width(105.0))
                            .on_hover_text("Match value, details, or protocol. Press Enter to search the full capture.");
                        if response.changed() {
                            self.filter_events();
                        }
                        if ui.add_enabled(!self.search.is_empty(), Command::icon_only("Clear packet filter", Icon::Close)).clicked() {
                            self.search.clear();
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
                        self.packet_scope(ui, &ctx);
                        self.packet_exports(ui, &ctx);
                    });
                    ui.label(RichText::new(self.packet_scope_label()).size(11.5).color(MUTED))
                        .on_hover_text("Viewport and A–B results stay fixed when you pan or move markers. Decode again to update the range.");
                });
            self.packet_table(ui);
        });
    }

    fn packet_table(&mut self, ui: &mut Ui) {
        const ROW_HEIGHT: f32 = 23.0;
        let empty = self.filtered.is_empty();
        let spi_only = self.filter == Some(Protocol::Spi);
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
                        if spi_only {
                            ["Time", "MOSI", "MISO", "Chip select at"]
                        } else {
                            ["Time", "Protocol", "Value", "Details"]
                        }
                        .map(|label| {
                            fonts.layout(
                                label.into(),
                                FontId::proportional(11.5),
                                MUTED,
                                f32::INFINITY,
                            )
                        })
                    });
                    paint_packet_cells(ui, labels, [MUTED; 4], spi_only);
                });
            })
            .body(|body| {
                // Adjacent rows often share protocol and detail text. Galleys
                // are reused only within this frame, while their atlas is live.
                let mut previous = [None, None, None];
                body.rows(ROW_HEIGHT, self.filtered.len(), |mut row| {
                    let row_index = row.index();
                    let index = self.filtered[row_index];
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
                        let tint = protocol_color(event.protocol);
                        if self.selected == Some(index) {
                            let stripe =
                                egui::Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
                            ui.painter().rect_filled(stripe, 0, tint);
                        }
                        let time = waveform::duration(self.nav.time_at(&self.capture, event.start));
                        if spi_only && let Some(word) = event.spi {
                            let at = word.select_start;
                            let new_group = row_index == 0 || {
                                let prior = &self.events[self.filtered[row_index - 1]];
                                prior.decoder != event.decoder
                                    || prior.spi.and_then(|word| word.select_start) != at
                            };
                            if at.is_some() && new_group {
                                ui.painter().hline(
                                    rect.x_range(),
                                    rect.top(),
                                    egui::Stroke::new(1.0, tint.gamma_multiply(0.6)),
                                );
                            }
                            let digits = word.digits;
                            let hex = |value: Option<u32>| {
                                value.map_or_else(|| "—".into(), |val| format!("0x{val:0digits$X}"))
                            };
                            let values = [
                                time,
                                hex(word.mosi),
                                hex(word.miso),
                                at.map_or_else(
                                    || "No CS".into(),
                                    |sample| {
                                        waveform::duration(self.nav.time_at(&self.capture, sample))
                                    },
                                ),
                            ];
                            let colors = [TEXT, tint, tint, MUTED];
                            let labels = ui.fonts_mut(|fonts| {
                                let mut colors = colors.into_iter();
                                values.map(|value| {
                                    fonts.layout(
                                        value,
                                        FontId::monospace(11.5),
                                        colors.next().unwrap(),
                                        f32::INFINITY,
                                    )
                                })
                            });
                            paint_packet_cells(ui, labels, colors, true);
                            return;
                        }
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
                        paint_packet_cells(ui, labels, colors, spi_only);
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
fn paint_packet_cells(
    ui: &Ui,
    labels: [Arc<egui::Galley>; 4],
    colors: [egui::Color32; 4],
    spi_only: bool,
) {
    let rect = ui.max_rect();
    let painter = ui.painter();
    let width = (rect.width() - 28.0).max(0.0);
    let fractions = if spi_only {
        [0.0, 0.25, 0.47, 0.69, 1.0]
    } else {
        [0.0, 0.21, 0.37, 0.53, 1.0]
    };
    let positions = fractions.map(|x| rect.left() + 14.0 + x * width);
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
    fn spi_words_keep_their_chip_select_group_and_range_when_the_view_pans() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        app.filter = Some(Protocol::Spi);
        app.decode_scope = Scope::Time(7500..13_100);
        app.events =
            decode::run_cancellable(&app.capture, &app.decoders, &app.decode_scope, || false).0;
        app.filter_events();
        let words: Vec<_> = app
            .filtered
            .iter()
            .map(|&index| app.events[index].spi.unwrap())
            .collect();
        assert_eq!(words.len(), 4);
        assert_eq!(words[0].mosi, Some(0x9F));
        assert_eq!(words[0].miso, Some(0x00));
        let cs = words[0].select_start.unwrap();
        assert!(cs < app.events[app.filtered[0]].start);
        assert!(words.iter().all(|word| word.select_start == Some(cs)));

        let scope = app.packet_scope_label();
        app.nav.view.first = 15_000.0;
        assert_eq!(app.packet_scope_label(), scope);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(540.0, 172.0),
                )),
                ..Default::default()
            },
            |ui| app.packets(ui),
        );
        output.textures_delta.clear();
        for label in ["Scope", "Export CSV", "Chip select at", "0x9F", "0x00"] {
            assert!(
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label
                    && shape.clip_rect.contains(text.pos + text.galley.size()))
                }),
                "missing visible packet label {label}"
            );
        }
    }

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
                spi: None,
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
