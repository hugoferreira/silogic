use super::{App, Message, key_value};
use crate::{
    capture::{
        channel_indices,
        timing::{self, Stats},
    },
    waveform,
};
use eframe::egui::{Context, RichText, Ui};
use silogic_controls::{
    Command, Icon, Property, heading, rule, segments,
    theme::{ERROR, MUTED},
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
    pub(super) fn measurement_pin(&self) -> usize {
        self.wave_tools
            .measure_pin
            .unwrap_or(self.capture.enabled_channels.trailing_zeros() as usize)
    }

    pub(super) fn measurement_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        heading(ui, "A–B measurement");
        let mut pin = self.measurement_pin();
        if Property::settings("Input").choice(ui, &mut pin, self.input_choices()) {
            self.wave_tools.measure_pin = Some(pin);
        }
        if ui
            .add(
                Command::new("Place markers")
                    .icon(Icon::Ruler)
                    .selected(self.nav.measuring),
            )
            .clicked()
        {
            self.nav.measuring = !self.nav.measuring;
        }
        if self.nav.measuring {
            ui.label(
                RichText::new("Click two points on the waveform to set A and B.").color(MUTED),
            );
        }
        for (name, sample) in [("Marker A", self.nav.a), ("Marker B", self.nav.b)] {
            let value =
                sample.map(|sample| waveform::duration(self.nav.time_at(&self.capture, sample)));
            key_value(ui, name, value.as_deref().unwrap_or("Unset"));
        }
        let range = self.nav.marker_range();
        if let Some(range) = &range {
            key_value(ui, "A–B duration", &time(range.len(), self.capture.rate));
        }
        let busy = self.wave_tools.pending.is_some();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!busy && range.is_some(), Command::new("Measure A–B"))
                .clicked()
                && let Some(range) = range.clone()
            {
                self.start_wave_tool(ctx, Query::Measure { pin, range });
            }
            if self.nav.a.is_some() && ui.add(Command::new("Clear markers")).clicked() {
                self.nav.a = None;
                self.nav.b = None;
                self.wave_tools.measurement = None;
            }
        });
        if let Some(result) = &self.wave_tools.measurement
            && result.pin == pin
            && self.nav.marker_range().as_ref() == Some(&result.range)
        {
            ui.add_space(8.0);
            rule(ui);
            ui.add_space(6.0);
            summary(ui, self.capture.rate, &result.stats);
        }
        self.wave_tool_progress(ui);
    }

    pub(super) fn search_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        heading(ui, "Find signals");
        let choices = self.input_choices();
        let tools = &mut self.wave_tools;
        let busy = tools.pending.is_some();
        let (criteria_changed, labels, queries) = ui
            .add_enabled_ui(!busy, |ui| {
                let mut criteria_changed = segments(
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
                );
                ui.add_space(7.0);
                let mut pin = tools
                    .search_pin
                    .unwrap_or(self.capture.enabled_channels.trailing_zeros() as usize);
                if tools.search_mode != SearchMode::Pattern {
                    criteria_changed |= Property::settings("Input").choice(ui, &mut pin, choices);
                    tools.search_pin = Some(pin);
                }
                let directions = [true, false];
                let (labels, queries) = match tools.search_mode {
                    SearchMode::Edge => (
                        ["Previous edge", "Next edge"],
                        directions.map(|backwards| Some(Query::Edge { pin, backwards })),
                    ),
                    SearchMode::Pattern => {
                        let before = (tools.mask, tools.value);
                        crate::acquisition::input_pattern(
                            ui,
                            self.capture.enabled_channels,
                            &mut tools.mask,
                            &mut tools.value,
                            !busy,
                        );
                        let (mask, value) = (tools.mask, tools.value);
                        criteria_changed |= before != (mask, value);
                        if mask == 0 {
                            ui.label(
                                RichText::new("Set at least one input to Low or High.")
                                    .color(MUTED),
                            );
                        }
                        (
                            ["Previous match", "Next match"],
                            directions.map(|backwards| {
                                (mask != 0).then_some(Query::Pattern {
                                    mask,
                                    value,
                                    backwards,
                                })
                            }),
                        )
                    }
                    SearchMode::Pulse => {
                        let before = (tools.pulse_high, tools.pulse_min_ns, tools.pulse_max_ns);
                        Property::settings("Level").choice(
                            ui,
                            &mut tools.pulse_high,
                            [(false, "Low pulse"), (true, "High pulse")],
                        );
                        Property::settings("Minimum").count(
                            ui,
                            &mut tools.pulse_min_ns,
                            0..=120_000_000_000,
                            " ns",
                        );
                        Property::settings("Maximum")
                            .hover("Use 0 for any maximum")
                            .count(ui, &mut tools.pulse_max_ns, 0..=120_000_000_000, " ns");
                        criteria_changed |=
                            before != (tools.pulse_high, tools.pulse_min_ns, tools.pulse_max_ns);
                        let high = tools.pulse_high;
                        let width = timing::pulse_bounds(
                            self.capture.rate,
                            tools.pulse_min_ns,
                            tools.pulse_max_ns,
                        );
                        if width.is_none() {
                            ui.label(
                                RichText::new("No whole sample width fits these limits.")
                                    .color(ERROR),
                            );
                        }
                        (
                            ["Previous pulse", "Next pulse"],
                            directions.map(|backwards| {
                                width.clone().map(|width| Query::Pulse {
                                    query: timing::PulseSearch { pin, high, width },
                                    backwards,
                                })
                            }),
                        )
                    }
                };
                (criteria_changed, labels, queries)
            })
            .inner;
        if criteria_changed {
            self.clear_wave_search();
        }
        ui.horizontal_wrapped(|ui| {
            for ((label, icon), query) in labels
                .into_iter()
                .zip([Icon::Back, Icon::Forward])
                .zip(queries)
            {
                if ui
                    .add_enabled(!busy && query.is_some(), Command::new(label).icon(icon))
                    .clicked()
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
            ui.label(RichText::new(label).color(MUTED));
            if self.nav.search_hit.is_some()
                && ui.add(Command::new("Clear search result")).clicked()
            {
                self.clear_wave_search();
            }
        }
        self.wave_tool_progress(ui);
    }

    fn input_choices(&self) -> Vec<(usize, String)> {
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

fn time(sample: usize, rate: u64) -> String {
    waveform::duration(sample as f64 / rate as f64)
}

fn summary(ui: &mut Ui, rate: u64, stats: &Stats) {
    heading(ui, "Results");
    key_value(
        ui,
        "Time high",
        &format!(
            "{:.2}%",
            100.0 * stats.high_samples as f64 / stats.samples as f64
        ),
    );
    key_value(
        ui,
        "Edges",
        &format!("{} rising · {} falling", stats.rising, stats.falling),
    );
    if let Some(span) = stats.rising_span {
        let period = span as f64 / (stats.rising - 1) as f64 / rate as f64;
        key_value(
            ui,
            "Average frequency",
            &waveform::rate((1.0 / period).round() as u64),
        );
        key_value(ui, "Average period", &waveform::duration(period));
    }
    ui.add_space(5.0);
    heading(ui, "Complete pulse widths");
    for (name, widths) in [
        ("High (min–max)", stats.high_pulse),
        ("Low (min–max)", stats.low_pulse),
    ] {
        let value = match widths {
            Some((min, max)) if min == max => time(min, rate),
            Some((min, max)) => format!("{} – {}", time(min, rate), time(max, rate)),
            None => "None in range".to_owned(),
        };
        key_value(ui, name, &value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

        let mut output = ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
            app.measurement_panel(ui, &ctx)
        });
        output.textures_delta.clear();
        for label in ["D2 · I²C SCL", "326.667 µs", "50.00%", "61.224 kHz"] {
            assert!(output.shapes.iter().any(|shape| {
                matches!(&shape.shape, eframe::egui::Shape::Text(text) if text.galley.text() == label)
            }), "missing measurement value {label}");
        }
    }
}
