mod pinout;

use crate::{
    capture::channel_indices,
    device::{self, CaptureMode, LinkSpeed, Settings, Trigger},
    waveform,
};
use eframe::egui::{self, DragValue, Margin, RichText, Ui};
use silogic_controls::{
    Appearance, Command, Property, heading, metric, rule, segments,
    theme::{ACCENT, ERROR, MUTED, RAISED},
    trailing,
};

pub fn setup(ui: &mut Ui, settings: &mut Settings, link: LinkSpeed) {
    ui.horizontal(|ui| {
        heading(ui, "Digital inputs");
        trailing(ui, |ui| {
            if ui
                .add(
                    Command::new("Clear")
                        .appearance(Appearance::Quiet)
                        .tooltip("Unselect all inputs"),
                )
                .clicked()
            {
                settings.enabled_channels = 0;
            }
            if ui
                .add(
                    Command::new("All")
                        .appearance(Appearance::Quiet)
                        .tooltip("Select all 16 inputs"),
                )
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
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{count} selected"))
                    .size(12.0)
                    .color(ACCENT),
            );
            trailing(ui, |ui| {
                metric(
                    ui,
                    format!("{}-ch mode · max {max} MS/s", settings.channel_mode()),
                );
            });
        });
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
        ui.label(RichText::new("Records to disk until you stop.").color(MUTED));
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
    ui.add_space(6.0);
    if !rates.is_empty() {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(8, 8))
            .fill(RAISED)
            .corner_radius(6)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let samples = format!(
                    "{} samples",
                    waveform::grouped(settings.sample_count() as usize)
                );
                Property::inspector("Capture size").value(ui, &samples, MUTED);
            });
    }
}

fn trigger_setup(ui: &mut Ui, settings: &mut Settings) {
    Property::settings("Trigger input")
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
    Property::settings("Pre-trigger")
        .hover("Percentage of the capture reserved for samples before the trigger")
        .count(ui, &mut settings.pretrigger_percent, 0..=100, "%");
    ui.add_space(6.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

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
