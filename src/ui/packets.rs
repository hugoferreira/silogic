use super::{App, Message, protocol_color};
use crate::{
    decode::{Event, Protocol},
    waveform,
};
use eframe::egui::{
    self, Context, FontId, Frame, Margin, RichText, ScrollArea, Stroke, TextEdit, Ui, vec2,
};
use silogic_controls::{
    Appearance, Command, Icon, analysis_toolbar, segments, surface,
    theme::{ACCENT, ERROR, HOVER, LINE, MUTED, PANE_GAP, RAISED, SELECTED, SURFACE, TEXT},
};
use std::{
    io::{BufWriter, Write},
    path::Path,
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
                    export(&path, rate, &rows)
                        .map(|_| "Decoded data exported".into())
                        .map_err(|e| e.to_string()),
                )
            });
        }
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
                                let export = if compact {
                                    Command::icon_only("Export CSV", Icon::Download)
                                } else {
                                    Command::new("Export CSV")
                                        .icon(Icon::Download)
                                        .appearance(Appearance::Quiet)
                                };
                                if ui.add_enabled(!self.filtered.is_empty(), export).clicked() {
                                    self.csv(&ctx);
                                }
                                if ui
                                    .add(
                                        TextEdit::singleline(&mut self.search)
                                            .hint_text("Search packets")
                                            .desired_width(120.0),
                                    )
                                    .changed()
                                {
                                    self.filter_events();
                                }
                            }
                        },
                    );
                });
            let widths = [0.21, 0.16, 0.16, 0.47];
            let columns = ui.available_width() - 28.0;
            let place = |rect: egui::Rect, col: usize| {
                egui::pos2(
                    rect.left() + 14.0 + widths[..col].iter().sum::<f32>() * columns,
                    rect.center().y,
                )
            };
            let (header, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 23.0), egui::Sense::hover());
            ui.painter().rect_filled(header, 0, RAISED);
            for (i, label) in ["Time", "Protocol", "Value", "Details"]
                .into_iter()
                .enumerate()
            {
                ui.painter().text(
                    place(header, i),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(11.5),
                    MUTED,
                );
            }
            if self.filtered.is_empty() {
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
            } else {
                let mut pick = None;
                let mut scroll = ScrollArea::vertical()
                    .id_salt("packets")
                    .max_height((ui.available_height() - f32::from(PANE_GAP)).max(0.0))
                    .auto_shrink([false, false]);
                if let Some(row) = self
                    .selected
                    .and_then(|s| self.filtered.binary_search(&s).ok())
                    && self.nav.reveal_packet
                {
                    scroll = scroll.vertical_scroll_offset((row as f32 * 25.0 - 45.0).max(0.0));
                    self.nav.reveal_packet = false;
                }
                scroll.show_rows(ui, 23.0, self.filtered.len(), |ui, rows| {
                    for row in rows {
                        let event_idx = self.filtered[row];
                        let e = &self.events[event_idx];
                        let (rect, response) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 23.0),
                            egui::Sense::click(),
                        );
                        let color = if self.selected == Some(event_idx) {
                            SELECTED
                        } else if response.hovered() {
                            HOVER
                        } else {
                            SURFACE
                        };
                        ui.painter().rect_filled(rect, 0, color);
                        ui.painter()
                            .hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, LINE));
                        let time = waveform::duration(e.start as f64 / self.capture.rate as f64);
                        let labels = [&time, e.protocol.name(), &e.value, &e.detail];
                        for (i, label) in labels.into_iter().enumerate() {
                            let color = if e.warning && i == 3 {
                                ERROR
                            } else if i == 1 {
                                protocol_color(e.protocol)
                            } else if i == 3 {
                                MUTED
                            } else {
                                TEXT
                            };
                            let font = if i == 0 || i == 2 {
                                FontId::monospace(11.5)
                            } else {
                                FontId::proportional(12.0)
                            };
                            ui.painter().text(
                                place(rect, i),
                                egui::Align2::LEFT_CENTER,
                                label,
                                font,
                                color,
                            );
                        }
                        if response.clicked() {
                            pick = Some(event_idx);
                        }
                    }
                });
                if let Some(index) = pick {
                    let e = &self.events[index];
                    self.selected = Some(index);
                    self.nav.focus(e.start, e.end);
                }
            }
        });
    }
}

fn export(path: &Path, rate: u64, rows: &[Event]) -> std::io::Result<()> {
    let mut output = BufWriter::new(std::fs::File::create(path)?);
    writeln!(output, "Start (s),End (s),Protocol,Value,Details")?;
    for row in rows {
        writeln!(
            output,
            "{:.12},{:.12},{},\"{}\",\"{}\"",
            row.start as f64 / rate as f64,
            row.end as f64 / rate as f64,
            row.protocol.name(),
            row.value.replace('"', "\"\""),
            row.detail.replace('"', "\"\"")
        )?;
    }
    output.flush()
}
