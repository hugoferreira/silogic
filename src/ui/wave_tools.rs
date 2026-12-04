use super::{App, Message};
use crate::{
    capture::{
        channel_indices,
        timing::{self, Stats},
    },
    waveform,
};
use eframe::egui::{self, Context, RichText, Ui, vec2};
use silogic_controls::{
    Command, Icon, Property, SettingsWindow, heading, settings_group, settings_window, theme::MUTED,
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
    pub(super) open: bool,
    pin: Option<usize>,
    mask: u16,
    value: u16,
    pulse_high: bool,
    pulse_min_ns: u64,
    pulse_max_ns: u64,
    pending: Option<Arc<AtomicBool>>,
    result: Option<Outcome>,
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
    Measured(usize, Range<usize>, Stats),
    Empty,
}

pub(super) struct Completed {
    cancel: Arc<AtomicBool>,
    outcome: Result<Outcome, String>,
}

impl App {
    pub(super) fn show_wave_tools(&mut self, ctx: &Context) {
        let tools = &mut self.wave_tools;
        if !tools.open {
            return;
        }
        let channels = self.capture.enabled_channels;
        let (mut open, mut query) = (true, None);
        let mut pin = tools
            .pin
            .unwrap_or_else(|| channels.trailing_zeros() as usize);
        let busy = tools.pending.is_some();
        let capture = &self.capture;
        settings_window(
            ctx,
            SettingsWindow {
                id: egui::Id::new("wave tools"),
                title: "Find and measure",
                default_pos: ctx.content_rect().right_top() + vec2(-361.0, 80.0),
                width: 326.0,
            },
            &mut open,
            |_| (),
            |ui| {
                settings_group(ui, "Signal", |ui| {
                    Property::settings("Input").choice(
                        ui,
                        &mut pin,
                        channel_indices(channels).map(|pin| (pin, format!("D{pin}"))),
                    );
                    ui.horizontal(|ui| {
                        for (backwards, label, icon) in [
                            (true, "Previous edge", Icon::Back),
                            (false, "Next edge", Icon::Forward),
                        ] {
                            if ui
                                .add_enabled(!busy, Command::new(label).icon(icon))
                                .clicked()
                            {
                                query = Some(Query::Edge { pin, backwards });
                            }
                        }
                    });
                });
                settings_group(ui, "Signal pattern", |ui| {
                    ui.label(
                        RichText::new("Click an input to cycle between Any, Low, and High.")
                            .size(11.5)
                            .color(MUTED),
                    );
                    crate::acquisition::input_pattern(
                        ui,
                        channels,
                        &mut tools.mask,
                        &mut tools.value,
                        !busy,
                    );
                    ui.horizontal(|ui| {
                        for (backwards, label) in [(true, "Previous match"), (false, "Next match")]
                        {
                            if ui
                                .add_enabled(!busy && tools.mask != 0, Command::new(label))
                                .clicked()
                            {
                                query = Some(Query::Pattern {
                                    mask: tools.mask,
                                    value: tools.value,
                                    backwards,
                                });
                            }
                        }
                    });
                });
                ui.collapsing("Find pulse by width", |ui| {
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
                    let bounds =
                        timing::pulse_bounds(capture.rate, tools.pulse_min_ns, tools.pulse_max_ns);
                    if let Some(width) = bounds {
                        ui.horizontal(|ui| {
                            for (backwards, label) in
                                [(true, "Previous pulse"), (false, "Next pulse")]
                            {
                                if ui.add_enabled(!busy, Command::new(label)).clicked() {
                                    query = Some(Query::Pulse {
                                        query: timing::PulseSearch {
                                            pin,
                                            high: tools.pulse_high,
                                            width: width.clone(),
                                        },
                                        backwards,
                                    });
                                }
                            }
                        });
                    } else {
                        ui.label(
                            RichText::new("No whole sample width fits these limits.")
                                .color(super::ERROR),
                        );
                    }
                });
                settings_group(ui, "Measurements", |ui| {
                    let range = self.nav.marker_range();
                    let has_range = range.is_some();
                    if ui
                        .add_enabled(
                            !busy && has_range,
                            Command::new("Measure A–B").icon(Icon::Ruler),
                        )
                        .clicked()
                    {
                        query = range.map(|range| Query::Measure { pin, range });
                    }
                    if !has_range {
                        ui.label(
                            RichText::new("Place two timing markers on the waveform.")
                                .size(11.5)
                                .color(MUTED),
                        );
                    }
                    if let Some(Outcome::Measured(pin, range, stats)) = &tools.result {
                        summary(ui, capture.rate, *pin, range, stats);
                    }
                });
                if busy {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Reading waveform…").color(MUTED));
                        if ui.add(Command::new("Cancel")).clicked() {
                            tools.cancel();
                        }
                    });
                } else if let Some(Outcome::Found(hit)) = &tools.result {
                    let label = hit.as_ref().map_or_else(
                        || "No match in this direction".to_owned(),
                        |hit| {
                            let when = waveform::duration(self.nav.time_at(capture, hit.start));
                            if hit.is_empty() {
                                format!("Match at {when}")
                            } else {
                                format!("{} pulse at {when}", time(hit.len(), capture.rate))
                            }
                        },
                    );
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(label).color(MUTED));
                        if self.nav.search_hit.is_some()
                            && ui
                                .add(Command::icon_only(
                                    "Clear search result and restart from A or the visible range",
                                    Icon::Close,
                                ))
                                .clicked()
                        {
                            self.nav.search_hit = None;
                            self.nav.search_end = None;
                            tools.result = None;
                        }
                    });
                }
            },
        );
        tools.open = open;
        tools.pin = Some(pin);
        if let Some(query) = query {
            self.start_wave_tool(ctx, query);
        }
    }

    fn start_wave_tool(&mut self, ctx: &Context, query: Query) {
        let capture = self.capture.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.wave_tools.pending = Some(cancel.clone());
        self.wave_tools.result = None;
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
                            .map_or(Outcome::Empty, |stats| Outcome::Measured(pin, range, stats))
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
            Ok(outcome) => {
                if let Outcome::Found(Some(hit)) = &outcome {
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
                self.wave_tools.result = Some(outcome);
            }
            Err(error) => self.report(error, true),
        }
    }
}

fn time(sample: usize, rate: u64) -> String {
    waveform::duration(sample as f64 / rate as f64)
}

fn summary(ui: &mut Ui, rate: u64, pin: usize, range: &Range<usize>, stats: &Stats) {
    heading(
        ui,
        &format!(
            "D{pin} · {} to {}",
            time(range.start, rate),
            time(range.end, rate)
        ),
    );
    super::key_value(
        ui,
        "High time",
        &format!(
            "{:.2}%",
            100.0 * stats.high_samples as f64 / stats.samples as f64
        ),
    );
    super::key_value(
        ui,
        "Edges",
        &format!("{} rising · {} falling", stats.rising, stats.falling),
    );
    if let Some(span) = stats.rising_span {
        let period = span as f64 / (stats.rising - 1) as f64 / rate as f64;
        super::key_value(
            ui,
            "Clock",
            &format!(
                "{} · {}",
                waveform::rate((1.0 / period).round() as u64),
                waveform::duration(period)
            ),
        );
    }
    for (name, widths) in [
        ("High pulse", stats.high_pulse),
        ("Low pulse", stats.low_pulse),
    ] {
        if let Some((min, max)) = widths {
            let value = if min == max {
                time(min, rate)
            } else {
                format!("{} – {}", time(min, rate), time(max, rate))
            };
            super::key_value(ui, name, &value);
        }
    }
}
