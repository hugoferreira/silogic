mod pinout;

use crate::{
    capture::channel_indices,
    device::{self, CaptureMode, LinkSpeed, Settings, Trigger},
    waveform,
};
use eframe::egui::{self, Atoms, Button, DragValue, Grid, Margin, RichText, Stroke, Ui, vec2};
use silogic_controls::{
    Command, Property, heading, metric, rule, segments,
    theme::{ACCENT, ERROR, MUTED, RAISED, TEXT},
    trailing,
};

pub fn setup(ui: &mut Ui, settings: &mut Settings, link: LinkSpeed) {
    ui.horizontal(|ui| {
        heading(ui, "Digital inputs");
        trailing(ui, |ui| {
            if ui
                .add(Command::new("Clear").tooltip("Unselect all inputs"))
                .clicked()
            {
                settings.enabled_channels = 0;
            }
            if ui
                .add(Command::new("All").tooltip("Select all 16 inputs"))
                .clicked()
            {
                settings.enabled_channels = device::ALL_CHANNELS;
            }
        });
    });
    ui.add_space(4.0);
    pinout::show(ui, &mut settings.enabled_channels);
    settings.apply_channel_limits(link);

    ui.add_space(6.0);
    let count = settings.enabled_channels.count_ones();
    let rates = settings.sample_rates(link);
    if count == 0 {
        ui.label(
            RichText::new("Select at least one input to record.")
                .size(12.0)
                .color(ERROR),
        );
    } else if let Some(max) = rates.last() {
        let bank = settings.channel_mode();
        let highest = u16::BITS - settings.enabled_channels.leading_zeros() - 1;
        ui.label(RichText::new(format!("{count} selected · highest pin D{highest}")).color(TEXT));
        metric(ui, format!("Bank D0–D{} · up to {max} MS/s", bank - 1)).on_hover_text(
            "The highest selected input chooses the smallest hardware bank that contains it. Only selected inputs appear in the capture.",
        );
    } else {
        ui.label(
            RichText::new("Connect to a faster USB port to record.")
                .size(12.0)
                .color(ERROR),
        );
    }
    ui.add_space(9.0);
    Property::settings("Sample rate")
        .enabled(!rates.is_empty())
        .placeholder(if count == 0 {
            "Select inputs"
        } else {
            "Unavailable"
        })
        .choice(
            ui,
            &mut settings.rate_mhz,
            rates.iter().map(|&rate| (rate, format!("{rate} MS/s"))),
        );
    if Property::settings("Threshold")
        .number(
            ui,
            "Shared digital switching threshold, 0–6 V",
            |ui, _| {
                ui.add(
                    DragValue::new(&mut settings.threshold)
                        .range(device::THRESHOLD_VOLTS)
                        .speed(0.1)
                        .fixed_decimals(1)
                        .suffix(" V"),
                )
            },
        )
        .changed()
    {
        settings.threshold = (settings.threshold * 10.0).round() / 10.0;
    }

    ui.add_space(12.0);
    rule(ui);
    ui.add_space(10.0);
    heading(ui, "Capture mode");
    ui.add_space(5.0);
    segments(
        ui,
        &mut settings.mode,
        &[
            (
                CaptureMode::Timer,
                "Timer",
                "Record immediately for the set duration",
            ),
            (
                CaptureMode::Trigger,
                "Trigger",
                "Wait for a signal condition before recording",
            ),
            (
                CaptureMode::Continuous,
                "Continuous",
                "Record to disk until you stop",
            ),
        ],
    );
    ui.add_space(7.0);
    if settings.mode == CaptureMode::Continuous {
        settings.apply_channel_limits(link);
        return;
    }
    if settings.mode == CaptureMode::Trigger {
        trigger_setup(ui, settings);
    }

    settings.apply_channel_limits(link);
    let max_duration = settings.max_duration_ms().max(1);
    let duration_hint = format!("Up to {max_duration} ms at this sample rate");
    Property::settings("Capture duration")
        .hover(&duration_hint)
        .count(ui, &mut settings.milliseconds, 1..=max_duration, " ms");
}

pub(crate) fn capture_summary(ui: &mut Ui, settings: &Settings, link: LinkSpeed) {
    egui::Frame::new()
        .inner_margin(Margin::same(8))
        .fill(RAISED)
        .corner_radius(6)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            heading(ui, "Next capture");
            if settings.sample_rates(link).is_empty() {
                ui.label("Select inputs and check the USB connection.");
                return;
            }
            if settings.mode == CaptureMode::Continuous {
                ui.label("Continuous · record to disk until stopped");
                return;
            }
            ui.label(format!(
                "{} ms · {} samples",
                settings.milliseconds,
                waveform::grouped(settings.sample_count())
            ));
            if settings.mode == CaptureMode::Timer {
                ui.label(RichText::new("Timer starts immediately").color(MUTED));
                return;
            }
            if let Err(error) = settings.trigger_condition() {
                ui.label(RichText::new(error).color(ERROR));
                return;
            }
            ui.label(RichText::new(trigger_summary(settings)).color(TEXT));
            if settings.qualifier_mask != 0 {
                let levels = channel_indices(settings.qualifier_mask)
                    .map(|pin| {
                        let level = if settings.qualifier_value & (1 << pin) != 0 {
                            "high"
                        } else {
                            "low"
                        };
                        format!("D{pin} {level}")
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let when = if settings.trigger.is_pulse() && settings.qualifier_during_pulse {
                    "Throughout pulse"
                } else {
                    "At trigger"
                };
                ui.label(format!("{when} · {levels}"));
            }
            let total = settings.sample_count();
            let before = total * u64::from(settings.pretrigger_percent) / 100;
            let time =
                |samples| waveform::duration(samples as f64 / (settings.rate_mhz as f64 * 1e6));
            ui.label(
                RichText::new(format!(
                    "{} before · {} after",
                    time(before),
                    time(total - before)
                ))
                .color(MUTED),
            );
        });
}

fn trigger_summary(settings: &Settings) -> String {
    let pin = settings.trigger_pin;
    match settings.trigger {
        Trigger::HighPulse | Trigger::LowPulse => {
            let level = if settings.trigger == Trigger::HighPulse {
                "high"
            } else {
                "low"
            };
            let min = waveform::grouped(settings.pulse.min_ns);
            let max = waveform::grouped(settings.pulse.max_ns);
            let width = if settings.pulse.max_ns == 0 {
                format!("at least {min} ns")
            } else {
                format!("{min}–{max} ns")
            };
            format!("D{pin} {level} pulse · {width}")
        }
        Trigger::SpiWord => {
            let spi = settings.spi_trigger;
            let order = if spi.lsb_first {
                "LSB first"
            } else {
                "MSB first"
            };
            let mut text = format!(
                "SPI {:#X} · {} bits, mode {}, {order} · CLK D{pin}, data D{}",
                spi.expected, spi.bits, spi.mode, spi.data_pin
            );
            if let Some(select) = spi.select_pin {
                let level = if spi.select_high { "high" } else { "low" };
                text.push_str(&format!(" · CS D{select} {level}"));
            }
            text
        }
        condition => format!("D{pin} · {}", condition.name().to_ascii_lowercase()),
    }
}

fn trigger_setup(ui: &mut Ui, settings: &mut Settings) {
    let input_label = if settings.trigger == Trigger::SpiWord {
        "SPI clock"
    } else {
        "Trigger input"
    };
    Property::settings(input_label)
        .placeholder("No input")
        .choice(
            ui,
            &mut settings.trigger_pin,
            channel_indices(settings.enabled_channels).map(|pin| (pin, format!("D{pin}"))),
        );
    Property::settings("Condition").choice(
        ui,
        &mut settings.trigger,
        Trigger::CONDITIONS.map(|condition| (condition, condition.name())),
    );
    if settings.trigger.is_pulse() {
        const MAX_WIDTH_NS: u64 = 120_000_000_000;
        Property::settings("Minimum width").count(
            ui,
            &mut settings.pulse.min_ns,
            0..=MAX_WIDTH_NS,
            " ns",
        );
        Property::settings("Maximum width")
            .hover("Set to 0 for no maximum. A pulse triggers when it ends.")
            .count(ui, &mut settings.pulse.max_ns, 0..=MAX_WIDTH_NS, " ns");
    }
    if settings.trigger == Trigger::SpiWord {
        spi_trigger_setup(ui, settings);
    }
    let inputs = settings.enabled_channels & !(1 << settings.trigger_pin.min(15));
    if inputs != 0 {
        let count = (settings.qualifier_mask & inputs).count_ones();
        ui.collapsing(format!("Qualifying inputs ({count})"), |ui| {
            ui.label(
                RichText::new("Require these levels when the trigger fires.")
                    .size(11.5)
                    .color(MUTED),
            );
            input_pattern(
                ui,
                inputs,
                &mut settings.qualifier_mask,
                &mut settings.qualifier_value,
            );
            if settings.trigger.is_pulse() {
                Property::settings("Hold through pulse")
                    .enabled(count != 0)
                    .hover(
                        "Require the selected levels throughout the pulse and at its ending edge",
                    )
                    .toggle(ui, &mut settings.qualifier_during_pulse);
            }
        });
    }
    Property::settings("Pre-trigger")
        .hover("Percentage of the capture reserved for samples before the trigger")
        .count(ui, &mut settings.pretrigger_percent, 0..=100, "%");
    ui.add_space(6.0);
}

fn spi_trigger_setup(ui: &mut Ui, settings: &mut Settings) {
    let inputs = settings.enabled_channels & !(1 << settings.trigger_pin.min(15));
    let spi = &mut settings.spi_trigger;
    Property::settings("SPI data")
        .placeholder("Choose input")
        .choice(
            ui,
            &mut spi.data_pin,
            channel_indices(inputs).map(|pin| (pin, format!("D{pin}"))),
        );
    let select_inputs = channel_indices(inputs).filter(|&pin| pin != spi.data_pin);
    Property::settings("Chip select").choice(
        ui,
        &mut spi.select_pin,
        [(None, "None".into())]
            .into_iter()
            .chain(select_inputs.map(|pin| (Some(pin), format!("D{pin}")))),
    );
    Property::settings("SPI mode").choice(
        ui,
        &mut spi.mode,
        [(0, "Mode 0"), (1, "Mode 1"), (2, "Mode 2"), (3, "Mode 3")],
    );
    Property::settings("Word size").count(ui, &mut spi.bits, slogic_usb::spi::WORD_BITS, " bits");
    let max = u32::MAX >> (32 - spi.bits.clamp(1, 32));
    let digits = usize::from(spi.bits.div_ceil(4));
    Property::settings("Match value").number(ui, "Hexadecimal SPI word to match", |ui, _| {
        ui.add(
            DragValue::new(&mut spi.expected)
                .range(0..=max)
                .hexadecimal(digits, false, true)
                .prefix("0x"),
        )
    });
    Property::settings("LSB first").toggle(ui, &mut spi.lsb_first);
    Property::settings("Active-high select")
        .enabled(spi.select_pin.is_some())
        .toggle(ui, &mut spi.select_high);
}

pub(crate) fn input_pattern(ui: &mut Ui, inputs: u16, mask: &mut u16, value: &mut u16) -> bool {
    let before = (*mask, *value);
    const COLUMNS: usize = 4;
    let spacing = vec2(5.0, 4.0);
    let width = (ui.available_width() - (COLUMNS - 1) as f32 * spacing.x) / COLUMNS as f32;
    Grid::new("input pattern")
        .num_columns(COLUMNS)
        .spacing(spacing)
        .min_col_width(width)
        .min_row_height(24.0)
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 24.0;
            ui.spacing_mut().button_padding = vec2(5.0, 2.0);
            for (index, pin) in channel_indices(inputs).enumerate() {
                let bit = 1 << pin;
                let required = *mask & bit != 0;
                let high = *value & bit != 0;
                let (state, next, tint) = match (required, high) {
                    (false, _) => ("Any", "Require Low", MUTED),
                    (true, false) => ("Low", "Require High", TEXT),
                    (true, true) => ("High", "Allow either level", ACCENT),
                };
                let name = format!("D{pin}");
                let mut label = Atoms::default();
                label.push_right(RichText::new(&name).monospace().size(11.0).color(TEXT));
                label.push_right(RichText::new(state).size(11.0).color(tint));
                let mut button = Button::new(label)
                    .gap(4.0)
                    .min_size(vec2(width, 24.0))
                    .truncate();
                if required {
                    button = button
                        .fill(tint.gamma_multiply(0.12))
                        .stroke(Stroke::new(1.0, tint.gamma_multiply(0.46)));
                }
                let response = ui
                    .add(button)
                    .on_hover_text(format!("{name} · {state}\n{next}"));
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        response.enabled(),
                        format!("{name} {state}"),
                    )
                });
                if required && (response.hovered() || response.has_focus()) {
                    ui.painter().rect_stroke(
                        response.rect,
                        6,
                        Stroke::new(1.0, ACCENT),
                        egui::StrokeKind::Inside,
                    );
                }
                if response.clicked() {
                    match (required, high) {
                        (false, _) => {
                            *mask |= bit;
                            *value &= !bit;
                        }
                        (true, false) => *value |= bit,
                        (true, true) => {
                            *mask &= !bit;
                            *value &= !bit;
                        }
                    }
                }
                if (index + 1) % COLUMNS == 0 {
                    ui.end_row();
                }
            }
        });
    before != (*mask, *value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    #[test]
    fn pattern_tiles_keep_their_positions_while_cycling_through_levels() {
        let context = egui::Context::default();
        silogic_controls::theme::install_dark(&context);
        let mut mask = 0;
        let mut value = 0;
        let mut draw = |events| {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(268.0, 200.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    input_pattern(ui, device::ALL_CHANNELS, &mut mask, &mut value);
                },
            );
            output.textures_delta.clear();
            let mut tiles = context.interactive_rects_last_pass();
            tiles.sort_by(|a, b| {
                a.min
                    .y
                    .total_cmp(&b.min.y)
                    .then(a.min.x.total_cmp(&b.min.x))
            });
            assert_eq!(tiles.len(), 16);
            (tiles, (mask, value))
        };
        let (tiles, _) = draw(vec![]);
        let pos = tiles[15].center();
        for expected in [(1 << 15, 0), (1 << 15, 1 << 15), (0, 0)] {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let (_, state) = draw(vec![
                egui::Event::PointerMoved(pos),
                button(true),
                button(false),
            ]);
            assert_eq!(state, expected);
            assert_eq!(draw(vec![]).0, tiles);
        }
    }

    #[test]
    fn pulse_summary_shows_the_active_qualifier_and_both_capture_intervals() {
        let context = egui::Context::default();
        let settings = Settings {
            enabled_channels: 0xff,
            mode: CaptureMode::Trigger,
            trigger: Trigger::HighPulse,
            trigger_pin: 7,
            pulse: device::PulseSettings {
                min_ns: 500,
                max_ns: 2000,
            },
            qualifier_mask: 1 << 6,
            pretrigger_percent: 25,
            ..Settings::default()
        };
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(288.0, 300.0),
                )),
                ..Default::default()
            },
            |ui| capture_summary(ui, &settings, LinkSpeed::Usb3),
        );
        output.textures_delta.clear();
        for label in [
            "20 ms · 2,000,000 samples",
            "D7 high pulse · 500–2,000 ns",
            "At trigger · D6 low",
            "5.000 ms before · 15.000 ms after",
        ] {
            assert!(
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label
                    && shape.clip_rect.contains(text.pos + text.galley.size()))
                }),
                "missing visible summary line {label}"
            );
        }
    }

    #[test]
    fn capture_modes_fit_the_narrow_sidebar() {
        for mode in [
            CaptureMode::Timer,
            CaptureMode::Trigger,
            CaptureMode::Continuous,
        ] {
            let context = egui::Context::default();
            silogic_controls::theme::install_dark(&context);
            let mut settings = Settings {
                mode,
                ..Settings::default()
            };
            for _ in 0..2 {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(288.0, 650.0),
                        )),
                        ..egui::RawInput::default()
                    },
                    |ui| {
                        egui::CentralPanel::default()
                            .frame(egui::Frame::NONE)
                            .show(ui, |ui| {
                                let available = ui.available_width();
                                let rendered = ui
                                    .scope(|ui| setup(ui, &mut settings, LinkSpeed::Unknown))
                                    .response
                                    .rect
                                    .width();
                                assert!(
                                    rendered <= available + 0.5,
                                    "{rendered} points in {available}"
                                );
                            });
                    },
                );
                output.textures_delta.clear();
            }
        }
    }
}
