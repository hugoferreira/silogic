use super::{App, Message, protocol_color};
use crate::{
    decode::{self, Event, Protocol, Scope},
    library, waveform,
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
                        export(file, rate, &rows).map_err(|err| err.to_string())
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
        let text = self.search.trim().to_lowercase();
        let protocol = self.filter;
        let scope = match &self.decode_scope {
            Scope::Time(range) => Scope::Time(range.clone()),
            _ => Scope::Search {
                protocol,
                text: text.clone(),
            },
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.packet_export = Some(cancel.clone());
        self.report("Exporting decoded packets…", false);
        self.worker(ctx, move || {
            let cancelled = || cancel.load(Relaxed);
            let mut stopped = false;
            let result = library::write_atomic(&path, |file| {
                let capture = capture.background_reader().map_err(|err| err.to_string())?;
                let mut output = BufWriter::new(file);
                writeln!(output, "Start (s),End (s),Protocol,Value,Details,Decoder")
                    .map_err(|err| err.to_string())?;
                for (index, decoder) in decoders.iter().enumerate() {
                    if cancelled() {
                        break;
                    }
                    if protocol.is_some_and(|p| decoder.protocol != p) {
                        continue;
                    }
                    let mut error = None;
                    decode::visit(&capture, decoder, index, &scope, &cancelled, |event| {
                        if matches!(&scope, Scope::Time(_)) && !event.matches(protocol, &text) {
                            return true;
                        }
                        if let Err(err) = write_row(&mut output, capture.rate, &event, true) {
                            error = Some(err);
                        }
                        error.is_none()
                    });
                    if let Some(error) = error {
                        return Err(error.to_string());
                    }
                    if let Some(error) = capture.read_error() {
                        return Err(error);
                    }
                }
                if !cancelled() {
                    output.flush().map_err(|err| err.to_string())?;
                }
                stopped = cancelled();
                if stopped {
                    Err("Packet export cancelled".into())
                } else {
                    Ok(())
                }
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
            let selected = self
                .nav
                .a
                .zip(self.nav.b)
                .filter(|(a, b)| a != b)
                .map(|(a, b)| a.min(b)..a.max(b));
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

fn export(file: &mut std::fs::File, rate: u64, rows: &[Event]) -> std::io::Result<()> {
    let mut output = BufWriter::new(file);
    writeln!(output, "Start (s),End (s),Protocol,Value,Details")?;
    for row in rows {
        write_row(&mut output, rate, row, false)?;
    }
    output.flush()
}

fn write_row(
    mut output: impl Write,
    rate: u64,
    row: &Event,
    include_decoder: bool,
) -> std::io::Result<()> {
    write!(
        output,
        "{:.12},{:.12},{},\"{}\",\"{}\"",
        row.start as f64 / rate as f64,
        row.end as f64 / rate as f64,
        row.protocol.name(),
        row.value.replace('"', "\"\""),
        row.detail.replace('"', "\"\"")
    )?;
    if include_decoder {
        write!(output, ",{}", row.decoder + 1)?;
    }
    writeln!(output)
}
