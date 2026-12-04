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
}

enum Outcome {
    Found(Option<usize>),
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
                    ui.horizontal_wrapped(|ui| {
                        for pin in channel_indices(channels) {
                            let bit = 1 << pin;
                            let state = match (tools.mask & bit != 0, tools.value & bit != 0) {
                                (false, _) => "×",
                                (true, false) => "0",
                                (true, true) => "1",
                            };
                            if ui
                                .add_enabled(
                                    !busy,
                                    Command::new(&format!("D{pin} {state}")).selected(state != "×"),
                                )
                                .clicked()
                            {
                                match state {
                                    "×" => tools.mask |= bit,
                                    "0" => tools.value |= bit,
                                    _ => {
                                        tools.mask &= !bit;
                                        tools.value &= !bit;
                                    }
                                }
                            }
                        }
                    });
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
                settings_group(ui, "Measurements", |ui| {
                    let range = self
                        .nav
                        .a
                        .zip(self.nav.b)
                        .and_then(|(a, b)| (a != b).then_some(a.min(b)..a.max(b)));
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
                } else if let Some(Outcome::Found(hit)) = tools.result {
                    let label = hit.map_or_else(
                        || "No match in this direction".to_owned(),
                        |at| format!("Match at {}", time(at, capture.rate)),
                    );
                    ui.label(RichText::new(label).color(MUTED));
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
        self.worker(ctx, move || {
            let outcome = capture
                .background_reader()
                .map_err(|error| error.to_string())
                .and_then(|capture| {
                    let outcome = match query {
                        Query::Edge { pin, backwards } => {
                            let hit = if backwards {
                                from.checked_sub(1)
                                    .and_then(|before| capture.previous_edge(before, 1 << pin, 0))
                            } else {
                                capture.next_change(from, 1 << pin)
                            };
                            Outcome::Found(hit)
                        }
                        Query::Pattern {
                            mask,
                            value,
                            backwards,
                        } => {
                            Outcome::Found(timing::pattern(&capture, from, mask, value, backwards))
                        }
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
                if let Outcome::Found(Some(at)) = outcome {
                    self.nav.search_hit = Some(at);
                    self.nav
                        .jump(at, self.nav.view.span.min(self.capture.len() as f64 / 16.0));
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
