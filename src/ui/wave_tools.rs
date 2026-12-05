use super::{App, Message};
use crate::{
    capture::{
        channel_indices,
        timing::{self, Stats},
    },
    waveform,
};
use eframe::egui::{
    self, Align, Color32, Context, DragValue, Frame, Label, Layout, Margin, RichText, Sense, Ui,
    vec2,
};
use silogic_controls::{
    Appearance, Command, Icon, Property, buttons, heading, menu_field, rule, segments, surface,
    theme::{ACCENT, ERROR, LINE, MUTED, RAISED, TEXT, WARNING},
    trailing,
};
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default)]
pub(super) struct Tools {
    search_mode: SearchMode,
    search_pin: Option<usize>,
    measure_pin: Option<usize>,
    mask: u16,
    value: u16,
    pulse_high: bool,
    pulse_min_ns: u64,
    pulse_max_ns: u64,
    pending: Option<Arc<AtomicBool>>,
    search_result: Option<Option<Range<usize>>>,
    measurement: Option<Measurement>,
}

impl Tools {
    pub(super) fn reset(&mut self) {
        self.cancel();
        *self = Self::default();
    }

    fn cancel(&mut self) {
        if let Some(cancel) = self.pending.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SearchMode {
    #[default]
    Edge,
    Pattern,
    Pulse,
}

struct Measurement {
    pin: usize,
    range: Range<usize>,
    stats: Stats,
}

enum Query {
    Edge {
        pin: usize,
        backwards: bool,
    },
    Pattern {
        mask: u16,
        value: u16,
        backwards: bool,
    },
    Measure {
        pin: usize,
        range: Range<usize>,
    },
    Pulse {
        query: timing::PulseSearch,
        backwards: bool,
    },
}

enum Outcome {
    Found(Option<Range<usize>>),
    Measured(Measurement),
    Empty,
}

pub(super) struct Completed {
    cancel: Arc<AtomicBool>,
    outcome: Result<Outcome, String>,
}

impl App {
    pub(super) fn timing_marker_card(&mut self, ui: &mut Ui) {
        let [a, b] = [self.nav.a, self.nav.b];
        let duration = a
            .zip(b)
            .map(|(a, b)| time(a.abs_diff(b), self.capture.rate));
        let clear = surface(RAISED, Margin::same(10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().interact_size.y = 18.0;
                let clear = ui
                    .horizontal(|ui| {
                        ui.vertical(|ui| {
                            caption(ui, "A–B duration");
                            reading(
                                ui,
                                duration.as_deref().unwrap_or("—"),
                                23.0,
                                if duration.is_some() { TEXT } else { MUTED },
                            );
                        });
                        trailing(ui, |ui| {
                            ui.add_enabled(
                                a.is_some() || b.is_some(),
                                Command::new("Clear")
                                    .appearance(Appearance::Quiet)
                                    .tooltip("Clear both timing markers"),
                            )
                            .clicked()
                        })
                        .inner
                    })
                    .inner;
                ui.add_space(5.0);
                rule(ui);
                ui.add_space(4.0);
                ui.columns(2, |columns| {
                    for (column, (name, sample)) in columns.iter_mut().zip([("A", a), ("B", b)]) {
                        let value = sample.map(|sample| {
                            waveform::duration(self.nav.time_at(&self.capture, sample))
                        });
                        marker_reading(column, name, value.as_deref());
                    }
                });
                clear
            })
            .inner;
        if clear {
            self.nav.a = None;
            self.nav.b = None;
            self.wave_tools.measurement = None;
        }
    }

    pub(super) fn measurement_pin(&self) -> usize {
        self.wave_tools
            .measure_pin
            .unwrap_or(self.capture.enabled_channels.trailing_zeros() as usize)
    }

    pub(super) fn measurement_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.horizontal(|ui| {
            heading(ui, "A–B measurement");
            trailing(ui, |ui| {
                if ui
                    .add(
                        Command::new("Place markers")
                            .icon(Icon::Ruler)
                            .appearance(Appearance::Quiet)
                            .selected(self.nav.measuring)
                            .tooltip("Toggle marker placement on the waveform"),
                    )
                    .clicked()
                {
                    self.nav.measuring = !self.nav.measuring;
                }
            });
        });
        ui.add_space(4.0);
        let mut pin = self.measurement_pin();
        if Property::settings("Input").choice(ui, &mut pin, self.input_choices()) {
            self.wave_tools.measure_pin = Some(pin);
        }
        ui.add_space(8.0);
        self.timing_marker_card(ui);
        if self.nav.measuring && (self.nav.a.is_none() || self.nav.b.is_none()) {
            let hint = if self.nav.a.is_some() {
                "Click the waveform to place B."
            } else {
                "Click the waveform to place A, then B."
            };
            ui.add_space(2.0);
            caption(ui, hint);
        }
        ui.add_space(5.0);

        let busy = self.wave_tools.pending.is_some();
        let range = self.nav.marker_range();
        if ui
            .add_enabled(
                !busy && range.is_some(),
                Command::new("Measure A–B")
                    .appearance(Appearance::Context)
                    .tooltip("Calculate signal statistics between A and B"),
            )
            .clicked()
            && let Some(range) = range.clone()
        {
            self.start_wave_tool(ctx, Query::Measure { pin, range });
        }
        if let Some(result) = &self.wave_tools.measurement
            && result.pin == pin
            && range.as_ref() == Some(&result.range)
        {
            ui.add_space(12.0);
            summary(ui, self.capture.rate, &result.stats);
        }
        self.wave_tool_progress(ui);
    }

    pub(super) fn search_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        let choices = self.input_choices();
        let inputs = self.capture.enabled_channels;
        let rate = self.capture.rate;
        let tools = &mut self.wave_tools;
        let busy = tools.pending.is_some();
        let (changed, target, queries) = ui
            .add_enabled_ui(!busy, |ui| {
                let mut changed = ui
                    .horizontal(|ui| {
                        heading(ui, "Find signals");
                        ui.add_space(4.0);
                        segments(
                            ui,
                            &mut tools.search_mode,
                            &[
                                (SearchMode::Edge, "Edge", "Find a signal transition"),
                                (
                                    SearchMode::Pattern,
                                    "Pattern",
                                    "Find inputs at the specified levels",
                                ),
                                (
                                    SearchMode::Pulse,
                                    "Pulse",
                                    "Find a pulse of the specified width",
                                ),
                            ],
                        )
                    })
                    .inner;

                ui.add_space(6.0);
                let mut pin = tools.search_pin.unwrap_or(inputs.trailing_zeros() as usize);
                let directions = [true, false];
                let criteria_frame = if tools.search_mode == SearchMode::Edge {
                    Frame::NONE
                } else {
                    surface(RAISED, Margin::same(8)).corner_radius(8)
                };
                let (target, queries) = criteria_frame
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        match tools.search_mode {
                            SearchMode::Edge => {
                                changed |= search_input(ui, &choices, &mut pin);
                                (
                                    "edge",
                                    directions
                                        .map(|backwards| Some(Query::Edge { pin, backwards })),
                                )
                            }
                            SearchMode::Pattern => {
                                changed |= crate::acquisition::input_pattern(
                                    ui,
                                    inputs,
                                    &mut tools.mask,
                                    &mut tools.value,
                                );
                                if tools.mask == 0 {
                                    ui.add_space(3.0);
                                    caption(ui, "Click an input to require Low or High.");
                                }
                                (
                                    "match",
                                    directions.map(|backwards| {
                                        (tools.mask != 0).then_some(Query::Pattern {
                                            mask: tools.mask,
                                            value: tools.value,
                                            backwards,
                                        })
                                    }),
                                )
                            }
                            SearchMode::Pulse => {
                                changed |= pulse_criteria(ui, tools, &choices, &mut pin);
                                let width = timing::pulse_bounds(
                                    rate,
                                    tools.pulse_min_ns,
                                    tools.pulse_max_ns,
                                );
                                if width.is_none() {
                                    ui.label(
                                        RichText::new("No whole sample width fits these limits.")
                                            .size(11.5)
                                            .color(ERROR),
                                    );
                                }
                                (
                                    "pulse",
                                    directions.map(|backwards| {
                                        width.clone().map(|width| Query::Pulse {
                                            query: timing::PulseSearch {
                                                pin,
                                                high: tools.pulse_high,
                                                width,
                                            },
                                            backwards,
                                        })
                                    }),
                                )
                            }
                        }
                    })
                    .inner;
                if tools.search_mode != SearchMode::Pattern {
                    tools.search_pin = Some(pin);
                }
                (changed, target, queries)
            })
            .inner;

        if changed {
            self.clear_wave_search();
        }
        ui.add_space(5.0);
        ui.columns(2, |columns| {
            for ((ui, query), label) in columns.iter_mut().zip(queries).zip(["Previous", "Next"]) {
                let hint = format!("Find {} {target}", label.to_ascii_lowercase());
                let command = Command::new(label)
                    .min_width(ui.available_width())
                    .tooltip(&hint);
                let command = if label == "Previous" {
                    command.icon(Icon::ChevronLeft)
                } else {
                    command
                        .trailing_icon(Icon::ChevronRight)
                        .appearance(Appearance::Context)
                };
                let response = ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    ui.add_enabled(!busy && query.is_some(), command)
                });
                if response.inner.clicked()
                    && let Some(query) = query
                {
                    self.start_wave_tool(ctx, query);
                }
            }
        });

        if let Some(hit) = &self.wave_tools.search_result {
            let label = hit.as_ref().map_or_else(
                || "No match in this direction".to_owned(),
                |hit| {
                    let when = waveform::duration(self.nav.time_at(&self.capture, hit.start));
                    if hit.is_empty() {
                        format!("Match at {when}")
                    } else {
                        format!("{} pulse at {when}", time(hit.len(), self.capture.rate))
                    }
                },
            );
            let color = if hit.is_some() { ACCENT } else { MUTED };
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(label).size(11.5).color(color));
                if self.nav.search_hit.is_some() {
                    trailing(ui, |ui| {
                        if ui
                            .add(Command::icon_only("Clear search result", Icon::Close))
                            .clicked()
                        {
                            self.clear_wave_search();
                        }
                    });
                }
            });
        }
        self.wave_tool_progress(ui);
    }

    pub(super) fn input_choices(&self) -> Vec<(usize, String)> {
        channel_indices(self.capture.enabled_channels)
            .map(|pin| {
                let name = waveform::input_name(&self.capture, &self.nav.layout, pin);
                let number = format!("D{pin}");
                let label = if name == number {
                    number
                } else {
                    format!("{number} · {name}")
                };
                (pin, label)
            })
            .collect()
    }

    fn wave_tool_progress(&mut self, ui: &mut Ui) {
        if self.wave_tools.pending.is_some() {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Reading waveform…").color(MUTED));
                if ui.add(Command::new("Cancel")).clicked() {
                    self.wave_tools.cancel();
                }
            });
        }
    }

    fn clear_wave_search(&mut self) {
        self.wave_tools.search_result = None;
        self.nav.search_hit = None;
        self.nav.search_end = None;
    }

    fn start_wave_tool(&mut self, ctx: &Context, query: Query) {
        let capture = self.capture.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.wave_tools.pending = Some(cancel.clone());
        if matches!(query, Query::Measure { .. }) {
            self.wave_tools.measurement = None;
        } else {
            self.wave_tools.search_result = None;
        }
        let from = self
            .nav
            .search_hit
            .or(self.nav.a)
            .unwrap_or(self.nav.view.first as usize);
        let skip_match = self.nav.search_hit.is_some();
        self.worker(ctx, move || {
            let outcome = capture
                .background_reader()
                .map_err(|error| error.to_string())
                .and_then(|capture| {
                    let cancelled = || cancel.load(Ordering::Relaxed);
                    let outcome = match query {
                        Query::Edge { pin, backwards } => {
                            let hit = timing::edge(
                                &capture, from, pin, backwards, skip_match, &cancelled,
                            );
                            Outcome::Found(hit.map(|at| at..at))
                        }
                        Query::Pattern {
                            mask,
                            value,
                            backwards,
                        } => Outcome::Found(
                            timing::pattern(
                                &capture, from, mask, value, backwards, skip_match, &cancelled,
                            )
                            .map(|at| at..at),
                        ),
                        Query::Pulse { query, backwards } => Outcome::Found(timing::pulse(
                            &capture, &query, from, backwards, skip_match, &cancelled,
                        )),
                        Query::Measure { pin, range } => {
                            timing::measure(&capture, range.clone(), pin, || {
                                cancel.load(Ordering::Relaxed)
                            })
                            .map_or(Outcome::Empty, |stats| {
                                Outcome::Measured(Measurement { pin, range, stats })
                            })
                        }
                    };
                    capture.read_error().map_or(Ok(outcome), Err)
                });
            Message::WaveResult(Completed { cancel, outcome })
        });
    }

    pub(super) fn finish_wave_tool(&mut self, completed: Completed) {
        if !self
            .wave_tools
            .pending
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(pending, &completed.cancel))
        {
            return;
        }
        self.wave_tools.pending = None;
        match completed.outcome {
            Ok(Outcome::Found(hit)) => {
                if let Some(hit) = &hit {
                    self.nav.search_hit = Some(hit.start);
                    self.nav.search_end = (!hit.is_empty()).then_some(hit.end);
                    let span = self
                        .nav
                        .view
                        .span
                        .min(self.capture.len() as f64 / 16.0)
                        .max(2.5 * hit.len() as f64);
                    self.nav.jump(hit.start + hit.len() / 2, span);
                }
                self.wave_tools.search_result = Some(hit);
            }
            Ok(Outcome::Measured(result)) => self.wave_tools.measurement = Some(result),
            Ok(Outcome::Empty) => {}
            Err(error) => self.report(error, true),
        }
    }
}

fn search_input(ui: &mut Ui, choices: &[(usize, String)], pin: &mut usize) -> bool {
    let before = *pin;
    let name = choices
        .iter()
        .find(|(pin, _)| *pin == before)
        .map_or("No input", |(_, name)| name.as_str());
    let response = menu_field(ui, "signal search input", name, |ui| {
        for (value, name) in choices {
            if buttons::selectable(ui, *pin == *value, name).clicked() {
                *pin = *value;
            }
        }
    });
    response.on_hover_text(format!("Search input · {name}"));
    before != *pin
}

fn pulse_criteria(
    ui: &mut Ui,
    tools: &mut Tools,
    choices: &[(usize, String)],
    pin: &mut usize,
) -> bool {
    let changed = ui
        .horizontal(|ui| {
            let input_width = ui.available_width() * 0.62;
            let input =
                ui.allocate_ui(vec2(input_width, 26.0), |ui| search_input(ui, choices, pin));
            segments(
                ui,
                &mut tools.pulse_high,
                &[
                    (false, "Low", "Find low pulses"),
                    (true, "High", "Find high pulses"),
                ],
            ) || input.inner
        })
        .inner;
    ui.add_space(5.0);
    let bounds_changed = ui.columns(2, |columns| {
        let min = pulse_bound(
            &mut columns[0],
            "Minimum (ns)",
            &mut tools.pulse_min_ns,
            false,
        );
        let max = pulse_bound(
            &mut columns[1],
            "Maximum (ns)",
            &mut tools.pulse_max_ns,
            true,
        );
        min || max
    });
    changed || bounds_changed
}

fn pulse_bound(ui: &mut Ui, label: &str, value: &mut u64, is_maximum: bool) -> bool {
    let label = ui.label(RichText::new(label).size(11.5).color(MUTED));
    ui.spacing_mut().interact_size = vec2(ui.available_width(), 26.0);
    ui.style_mut().drag_value_text_style = egui::TextStyle::Monospace;
    let mut field = DragValue::new(value)
        .range(0..=120_000_000_000_u64)
        .fixed_decimals(0);
    if is_maximum {
        field = field.custom_formatter(|value, _| {
            if value == 0.0 {
                "No limit".into()
            } else {
                format!("{value:.0}")
            }
        });
    }
    let response = ui.add(field).labelled_by(label.id);
    if is_maximum {
        response.on_hover_text("Enter 0 for no maximum").changed()
    } else {
        response.changed()
    }
}

fn time(sample: usize, rate: u64) -> String {
    waveform::duration(sample as f64 / rate as f64)
}

fn caption(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).size(11.5).color(MUTED));
}

fn reading(ui: &mut Ui, value: &str, size: f32, color: Color32) {
    ui.add(Label::new(RichText::new(value).monospace().size(size).color(color)).truncate());
}

fn marker_reading(ui: &mut Ui, name: &str, value: Option<&str>) {
    ui.horizontal(|ui| {
        let tint = if value.is_some() { WARNING } else { MUTED };
        Frame::new()
            .fill(tint.gamma_multiply(0.16))
            .corner_radius(4)
            .inner_margin(Margin::symmetric(5, 1))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(name)
                        .monospace()
                        .size(11.0)
                        .strong()
                        .color(tint),
                );
            });
        reading(
            ui,
            value.unwrap_or("Unset"),
            12.0,
            if value.is_some() { TEXT } else { MUTED },
        );
    });
}

fn stat_row(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        caption(ui, label);
        trailing(ui, |ui| reading(ui, value, 12.0, TEXT));
    });
}

fn summary(ui: &mut Ui, rate: u64, stats: &Stats) {
    heading(ui, "Results");
    ui.add_space(3.0);
    surface(RAISED, Margin::same(10)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().interact_size.y = 18.0;
        if let Some(span) = stats.rising_span {
            let period = span as f64 / (stats.rising - 1) as f64 / rate as f64;
            ui.columns(2, |columns| {
                caption(&mut columns[0], "Average frequency");
                reading(
                    &mut columns[0],
                    &waveform::rate((1.0 / period).round() as u64),
                    16.0,
                    TEXT,
                );
                caption(&mut columns[1], "Average period");
                reading(&mut columns[1], &waveform::duration(period), 16.0, TEXT);
            });
            ui.add_space(5.0);
            rule(ui);
            ui.add_space(3.0);
        }

        let high = stats.high_samples as f64 / stats.samples as f64;
        stat_row(ui, "Time high", &format!("{:.2}%", 100.0 * high));
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 3.0), Sense::hover());
        ui.painter().rect_filled(bar, 1, LINE);
        if high > 0.0 {
            let mut filled = bar;
            filled.max.x = bar.left() + bar.width() * high as f32;
            ui.painter().rect_filled(filled, 1, ACCENT);
        }
        ui.add_space(3.0);
        stat_row(ui, "Rising edges", &waveform::grouped(stats.rising));
        stat_row(ui, "Falling edges", &waveform::grouped(stats.falling));

        ui.add_space(6.0);
        rule(ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Complete pulse widths")
                    .size(12.0)
                    .strong()
                    .color(TEXT),
            );
            trailing(ui, |ui| caption(ui, "Min–max"));
        });
        for (name, widths) in [("High", stats.high_pulse), ("Low", stats.low_pulse)] {
            let value = match widths {
                Some((min, max)) if min == max => time(min, rate),
                Some((min, max)) => format!("{} – {}", time(min, rate), time(max, rate)),
                None => "None in range".to_owned(),
            };
            stat_row(ui, name, &value);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_and_measurement_show_the_same_timing_and_share_clear() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        let range = 29_640..38_813;
        app.nav.a = Some(range.start);
        app.nav.b = Some(range.end);
        let stats = timing::measure(&app.capture, range.clone(), 0, || false).unwrap();
        app.wave_tools.measurement = Some(Measurement {
            pin: 0,
            range,
            stats,
        });

        let draw = |app: &mut App, inspect, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(278.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if inspect {
                        app.inspect(ui, &ctx);
                    } else {
                        app.measurement_panel(ui, &ctx);
                    }
                },
            );
            output.textures_delta.clear();
            output.shapes
        };
        let center = |shapes: &[egui::epaint::ClippedShape], label| {
            shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == label
                            && shape.clip_rect.contains(text.pos + text.galley.size()) =>
                    {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing marker readout {label}"))
        };
        for inspect in [false, true] {
            let shapes = draw(&mut app, inspect, vec![]);
            let a = center(&shapes, "2.470 ms");
            let b = center(&shapes, "3.234 ms");
            assert_eq!(a.y, b.y);
            assert!(a.x < b.x);
            assert!(center(&shapes, "764.417 µs").y < a.y);
        }
        let pos = center(&draw(&mut app, true, vec![]), "Clear");
        draw(&mut app, true, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(
                &mut app,
                true,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        assert_eq!([app.nav.a, app.nav.b], [None, None]);
        assert!(app.wave_tools.measurement.is_none());
    }

    #[test]
    fn all_signal_search_modes_fit_the_small_sidebar() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        for (mode, expected) in [
            (SearchMode::Edge, "D0 · UART TX"),
            (
                SearchMode::Pattern,
                "Click an input to require Low or High.",
            ),
            (SearchMode::Pulse, "No limit"),
        ] {
            app.wave_tools.search_mode = mode;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(288.0, 330.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let bounds = ui.scope(|ui| app.search_panel(ui, &ctx)).response.rect;
                    assert!(
                        bounds.width() <= 288.5,
                        "search panel width: {}",
                        bounds.width()
                    );
                },
            );
            output.textures_delta.clear();
            for label in ["Find signals", "Previous", "Next", expected] {
                assert!(output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label
                        && shape.clip_rect.contains(text.pos + text.galley.size()))
                }), "missing search label {label}");
            }
        }
    }

    #[test]
    fn edge_pattern_and_pulse_navigation_advance_and_reverse_from_a_match() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        let queries: [fn(bool) -> Query; 3] = [
            |backwards| Query::Edge { pin: 2, backwards },
            |backwards| Query::Pattern {
                mask: 1 << 2,
                value: 1 << 2,
                backwards,
            },
            |backwards| Query::Pulse {
                query: timing::PulseSearch {
                    pin: 2,
                    high: true,
                    width: 90..106,
                },
                backwards,
            },
        ];
        let search = |app: &mut App, query| {
            app.start_wave_tool(&ctx, query);
            while let Ok(message) = app.rx.recv_timeout(std::time::Duration::from_secs(2)) {
                if let Message::WaveResult(completed) = message {
                    app.finish_wave_tool(completed);
                    return app.nav.search_hit.expect("a signal match");
                }
            }
            panic!("waveform search did not finish");
        };
        for query in queries {
            app.clear_wave_search();
            app.nav.a = Some(0);
            let first = search(&mut app, query(false));
            let next = search(&mut app, query(false));
            assert!(next > first);
            let previous = if matches!(query(false), Query::Pattern { .. }) {
                app.capture.next_change(first, 1 << 2).unwrap() - 1
            } else {
                first
            };
            assert_eq!(search(&mut app, query(true)), previous);
        }
    }

    #[test]
    fn search_results_do_not_displace_the_measurement_and_its_interval() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, Some("unused.png".into()), None);
        let range = 3326..7246;
        app.nav.a = Some(range.start);
        app.nav.b = Some(range.end);
        app.wave_tools.measure_pin = Some(2);
        let stats = timing::measure(&app.capture, range.clone(), 2, || false).unwrap();
        app.wave_tools.measurement = Some(Measurement {
            pin: 2,
            range,
            stats,
        });

        let cancel = Arc::new(AtomicBool::new(false));
        app.wave_tools.pending = Some(cancel.clone());
        app.finish_wave_tool(Completed {
            cancel,
            outcome: Ok(Outcome::Found(Some(7000..7000))),
        });

        let mut output = ctx.run_ui(
            eframe::egui::RawInput {
                screen_rect: Some(eframe::egui::Rect::from_min_size(
                    eframe::egui::Pos2::ZERO,
                    vec2(278.0, 500.0),
                )),
                ..Default::default()
            },
            |ui| app.measurement_panel(ui, &ctx),
        );
        output.textures_delta.clear();
        for label in [
            "D2 · I²C SCL",
            "277.167 µs",
            "603.833 µs",
            "326.667 µs",
            "50.00%",
            "61.224 kHz",
            "16.333 µs",
            "8.167 µs",
        ] {
            assert!(output.shapes.iter().any(|shape| {
                matches!(&shape.shape, eframe::egui::Shape::Text(text) if text.galley.text() == label)
            }), "missing measurement value {label}");
        }
    }
}
