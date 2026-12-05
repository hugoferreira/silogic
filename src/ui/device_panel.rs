use super::{App, CaptureJob, Message, Phase, key_value};
use crate::{
    acquisition,
    device::{self, CaptureMode, Device, LinkSpeed},
};
use eframe::egui::{
    self, Color32, ComboBox, Context, Frame, Margin, RichText, ScrollArea, Ui, vec2,
};
#[cfg(test)]
use silogic_controls::theme;
use silogic_controls::{
    Appearance, Command, Icon, SettingsWindow, buttons, rule, settings_window, surface,
    theme::{ACCENT, ERROR, MUTED, RAISED, SELECTED, TEXT, WARNING},
    trailing,
};
use slogic_usb::{DieTemperature, FirmwareDiagnostics};
use std::sync::atomic::Ordering;

#[derive(Default)]
pub(super) enum DiagnosticsStatus {
    #[default]
    Unread,
    Reading,
    Ready(Result<FirmwareDiagnostics, String>),
}

impl DiagnosticsStatus {
    pub(super) fn reading(&self) -> bool {
        matches!(self, Self::Reading)
    }
}

impl App {
    pub(super) fn connection_status(&self) -> (&'static str, Color32) {
        if self.scan_running {
            ("Scanning…", WARNING)
        } else if self.selected_device().is_some() {
            ("Connected", ACCENT)
        } else {
            ("Offline", MUTED)
        }
    }

    pub(super) fn capture_action(&self) -> (Command<'static>, bool) {
        if let CaptureJob::Recording {
            cancel,
            phase,
            progress,
        } = &self.capture_job
        {
            let stopping = cancel.load(Ordering::Relaxed);
            match phase {
                Some(Phase::Finishing) => return (Command::new("Processing…"), false),
                Some(Phase::Recording) if !stopping => {
                    return (
                        Command::new(if progress.is_some() {
                            "Stop recording"
                        } else {
                            "Stop capture"
                        })
                        .icon(Icon::Stop)
                        .appearance(Appearance::Primary),
                        true,
                    );
                }
                _ => {}
            }
            let label = if stopping {
                "Stopping…"
            } else if *phase == Some(Phase::WaitingForTrigger) {
                "Cancel trigger"
            } else {
                "Cancel setup"
            };
            return (
                Command::new(label)
                    .icon(Icon::Stop)
                    .selected(true)
                    .tint(WARNING),
                !stopping,
            );
        }

        if self.selected_device().is_none() {
            return (
                Command::new("Find analyzer")
                    .icon(Icon::Device)
                    .appearance(Appearance::Primary),
                !self.device_busy(),
            );
        }
        let has_inputs = self.library.settings.enabled_channels != 0;
        let speed = self.device_link();
        let has_rate = !self.library.settings.sample_rates(speed).is_empty();
        let valid_trigger = self.library.settings.mode != CaptureMode::Trigger
            || self.library.settings.trigger_condition().is_ok();
        let (label, hint) = match self.library.settings.mode {
            CaptureMode::Timer => (
                "Start capture",
                "Record immediately for the configured duration",
            ),
            CaptureMode::Trigger => ("Arm trigger", "Wait for the configured trigger condition"),
            CaptureMode::Continuous => ("Start recording", "Record to disk until stopped"),
        };
        let start = Command::new(label)
            .icon(Icon::Record)
            .appearance(Appearance::Primary);
        let start = if self.device_diagnostics.reading() {
            start.tooltip("Wait for the firmware diagnostics read")
        } else if !has_inputs {
            start.tooltip("Select at least one digital input")
        } else if !has_rate {
            start.tooltip("Connect the analyzer to a faster USB port")
        } else if !valid_trigger {
            start.tooltip("Check the trigger settings")
        } else {
            start.tooltip(hint)
        };
        (start, has_rate && valid_trigger && !self.device_busy())
    }

    pub(super) fn device_link(&self) -> LinkSpeed {
        self.selected_device()
            .map(Device::link_speed)
            .unwrap_or_default()
    }

    pub(super) fn device_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        let device = self.selected_device();
        let link_label = device
            .map(|device| device.link_speed().label())
            .unwrap_or("USB 3");
        let show_info_button = device.is_some() && !self.scan_running;
        let (label, tint) = self.connection_status();
        Frame::new()
            .inner_margin(Margin::symmetric(0, 4))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (mark, _) = ui.allocate_exact_size(vec2(38.0, 38.0), egui::Sense::hover());
                    ui.painter().rect_filled(mark, 8, tint.gamma_multiply(0.22));
                    Icon::Device.paint(ui.painter(), mark.shrink(9.0), tint);
                    ui.add_space(5.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("SLogic16U3").strong().size(17.0).color(TEXT));
                        ui.label(
                            RichText::new(format!("{link_label} · 16 digital inputs"))
                                .size(12.0)
                                .color(MUTED),
                        );
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3.0, tint);
                    ui.label(RichText::new(label).size(12.0).color(tint));
                    trailing(ui, |ui| {
                        let idle = !self.device_busy();
                        if ui.add_enabled(idle, Command::new("Scan USB")).clicked() {
                            self.scan(ctx);
                        }
                        if show_info_button {
                            let info = Command::new("Info")
                                .tooltip("Show USB information and firmware diagnostics");
                            let info = if self.device_info_open {
                                info.selected(true)
                            } else {
                                info
                            };
                            if ui.add(info).clicked() {
                                self.device_info_open = !self.device_info_open;
                                if self.device_info_open && !self.device_diagnostics.reading() {
                                    self.device_diagnostics = DiagnosticsStatus::Unread;
                                }
                            }
                        }
                    });
                });
                if self.devices.len() > 1 {
                    ui.add_space(4.0);
                    ui.add_enabled_ui(!self.device_busy(), |ui| {
                        ComboBox::from_id_salt("hardware source")
                            .width(ui.available_width() - 8.0)
                            .selected_text(self.devices[self.device_index].name())
                            .show_ui(ui, |ui| {
                                for (i, device) in self.devices.iter().enumerate() {
                                    if buttons::selectable(
                                        ui,
                                        i == self.device_index,
                                        device.name(),
                                    )
                                    .clicked()
                                        && self.device_index != i
                                    {
                                        self.device_index = i;
                                        self.device_diagnostics = DiagnosticsStatus::Unread;
                                    }
                                }
                            });
                    });
                }
            });

        if self.devices.is_empty() && !self.scan_running && !self.error {
            ui.add_space(6.0);
            ui.label(
                RichText::new("Connect the analyzer to a USB 3 port, then scan.")
                    .size(12.0)
                    .color(MUTED),
            );
        }
        if self.error {
            ui.add_space(5.0);
            ui.label(RichText::new(&self.status).size(12.0).color(ERROR));
        }
        ui.add_space(12.0);
        rule(ui);
        ui.add_space(9.0);

        let before = self.library.settings.clone();
        let link = self.device_link();
        ui.add_enabled_ui(!self.capture_job.busy(), |ui| {
            acquisition::setup(ui, &mut self.library.settings, link);
        });
        if before != self.library.settings {
            self.persist();
        }
    }

    pub(super) fn show_device_info(&mut self, ctx: &Context) {
        if !self.device_info_open {
            return;
        }
        if matches!(self.device_diagnostics, DiagnosticsStatus::Unread) {
            self.refresh_device_diagnostics(ctx);
        }
        let Some(device) = self.devices.get(self.device_index) else {
            self.device_info_open = false;
            return;
        };
        let can_refresh = !self.device_busy();
        let refresh = device_info_window(
            ctx,
            &mut self.device_info_open,
            device.usb_info(),
            device.link_speed(),
            &self.device_diagnostics,
            can_refresh,
        );
        if self.device_info_open && refresh {
            self.refresh_device_diagnostics(ctx);
        }
    }

    fn refresh_device_diagnostics(&mut self, ctx: &Context) {
        if self.device_busy() {
            return;
        }
        if let Some(device) = self.selected_device().cloned() {
            self.device_diagnostics = DiagnosticsStatus::Reading;
            self.worker(ctx, move || {
                Message::DeviceDiagnostics(
                    device
                        .firmware_diagnostics()
                        .map_err(|error| error.to_string()),
                )
            });
        }
    }
}

fn device_info_window(
    ctx: &Context,
    open: &mut bool,
    info: slogic_usb::UsbInfo<'_>,
    link: LinkSpeed,
    status: &DiagnosticsStatus,
    can_refresh: bool,
) -> bool {
    settings_window(
        ctx,
        SettingsWindow {
            id: egui::Id::new("device information"),
            title: "Device information",
            default_pos: ctx.content_rect().center() - vec2(193.0, 168.0),
            width: 386.0,
        },
        open,
        |ui| {
            ui.add_enabled(
                can_refresh,
                Command::new("Refresh").tooltip("Read firmware diagnostics while idle"),
            )
            .clicked()
        },
        |ui| {
            ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 100.0).max(80.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let spacing = ui.spacing_mut();
                    spacing.item_spacing.y = 4.0;
                    spacing.interact_size.y = 16.0;
                    device_info_fields(ui, info, link);
                    firmware_diagnostic_fields(ui, status);
                });
        },
    )
    .is_some_and(|(refresh, ())| refresh)
}

fn firmware_diagnostic_fields(ui: &mut Ui, status: &DiagnosticsStatus) {
    info_section(ui, "Firmware diagnostics");
    let diagnostics = match status {
        DiagnosticsStatus::Unread => {
            ui.label(
                RichText::new("Readings are available when the analyzer is idle.").color(MUTED),
            );
            return;
        }
        DiagnosticsStatus::Reading => {
            ui.label(RichText::new("Reading firmware diagnostics…").color(MUTED));
            return;
        }
        DiagnosticsStatus::Ready(Err(error)) => {
            ui.label(RichText::new(error).color(ERROR));
            return;
        }
        DiagnosticsStatus::Ready(Ok(diagnostics)) => diagnostics,
    };
    let temperature = match diagnostics.die_temperature {
        DieTemperature::Unavailable => "Unavailable".into(),
        DieTemperature::NotUpdating => "No new reading".into(),
        DieTemperature::Celsius(value) => format!("{value:.2} °C"),
    };
    key_value(ui, "Die temperature", &temperature);
    if let Some(state) = diagnostics.state {
        key_value(
            ui,
            "USB bus power",
            if state.vbus_present {
                "Present"
            } else {
                "Absent"
            },
        );
        key_value(ui, "DDR", if state.ddr_off { "Off" } else { "On" });
        key_value(ui, "PLL", if state.pll_off { "Off" } else { "On" });
    }
    if let Some(readbacks) = diagnostics.readbacks {
        ui.collapsing("Diagnostic register readbacks", |ui| {
            for (address, value) in readbacks {
                let value =
                    value.map_or_else(|| "Unavailable".into(), |word| format!("{word:#010x}"));
                key_value(ui, &format!("{address:#06x}"), &value);
            }
        });
    }
}

fn device_info_fields(ui: &mut Ui, info: slogic_usb::UsbInfo<'_>, link: LinkSpeed) {
    surface(RAISED, Margin::same(10)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let (mark, _) = ui.allocate_exact_size(vec2(36.0, 36.0), egui::Sense::hover());
            ui.painter().rect_filled(mark, 8, SELECTED);
            Icon::Device.paint(ui.painter(), mark.shrink(8.0), ACCENT);
            ui.add_space(3.0);
            let name_width = (ui.available_width() - 100.0).max(0.0);
            ui.vertical(|ui| {
                ui.set_max_width(name_width);
                ui.add(
                    egui::Label::new(
                        RichText::new(usb_text(info.product).unwrap_or("SLogic16U3"))
                            .size(17.0)
                            .strong()
                            .color(TEXT),
                    )
                    .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            usb_text(info.manufacturer).unwrap_or("Manufacturer unavailable"),
                        )
                        .size(12.0)
                        .color(MUTED),
                    )
                    .truncate(),
                );
            });
            trailing(ui, |ui| {
                if let Some(speed) = info.negotiated_speed {
                    Frame::new()
                        .fill(SELECTED)
                        .corner_radius(6)
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.label(RichText::new(speed).size(11.5).monospace().color(ACCENT));
                        })
                        .response
                        .on_hover_text("Negotiated USB link speed");
                } else {
                    ui.label(
                        RichText::new("Link speed unavailable")
                            .size(11.0)
                            .color(MUTED),
                    );
                }
            });
        });
    });

    info_section(ui, "USB details");
    key_value(
        ui,
        "Serial number",
        usb_text(info.serial).unwrap_or("Unavailable"),
    );
    key_value(
        ui,
        "Vendor / product ID",
        &format!("{:04X}:{:04X}", info.vendor_id, info.product_id),
    );
    key_value(ui, "USB specification", &usb_release(info.usb_version));
    key_value(ui, "Device revision", &usb_release(info.device_revision));

    if info.negotiated_speed.is_some() {
        info_section(ui, "Maximum sample rates");
        ui.columns(3, |columns| {
            for (column, bank) in columns.iter_mut().zip([4, 8, device::CHANNEL_COUNT]) {
                let mask = ((1_u32 << bank) - 1) as u16;
                let rate = slogic_usb::sample_rates(mask, link)
                    .last()
                    .map_or_else(|| "Unavailable".into(), |rate| format!("{rate} MS/s"));
                column.label(
                    RichText::new(format!("{bank} inputs"))
                        .size(11.5)
                        .color(MUTED),
                );
                column.label(RichText::new(rate).size(13.0).monospace().color(TEXT));
            }
        });
    }
}

fn info_section(ui: &mut Ui, title: &str) {
    ui.add_space(5.0);
    rule(ui);
    ui.add_space(3.0);
    ui.label(RichText::new(title).size(12.0).strong().color(TEXT));
}

fn usb_text(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn usb_release(raw: u16) -> String {
    if (0..4).all(|digit| (raw >> (digit * 4)) & 0xf <= 9) {
        format!("{:x}.{:02x}", raw >> 8, raw & 0xff)
    } else {
        format!("{raw:#06x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contains_text(shape: &egui::Shape, text: &str) -> bool {
        match shape {
            egui::Shape::Text(shape) => shape.galley.text() == text,
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains_text(shape, text)),
            _ => false,
        }
    }

    #[test]
    fn displays_usb_release_fields_as_bcd_with_a_raw_fallback() {
        assert_eq!(usb_release(0x0320), "3.20");
        assert_eq!(usb_release(0x0002), "0.02");
        assert_eq!(usb_release(0x12a0), "0x12a0");
    }

    #[test]
    fn device_information_renders_reported_values_and_link_limits() {
        let ctx = Context::default();
        theme::install_dark(&ctx);
        let mut open = true;
        let info = slogic_usb::UsbInfo {
            product: Some("SLogic16 U3"),
            manufacturer: None,
            serial: Some("Test serial"),
            vendor_id: 0x359f,
            product_id: 0x3031,
            usb_version: 0x0210,
            device_revision: 0x0002,
            negotiated_speed: Some("480 Mb/s"),
        };
        let mut output = None;
        for _ in 0..2 {
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(456.0, 390.0),
                    )),
                    ..Default::default()
                },
                |_| {
                    device_info_window(
                        &ctx,
                        &mut open,
                        info,
                        LinkSpeed::Usb2,
                        &DiagnosticsStatus::Ready(Ok(FirmwareDiagnostics::default())),
                        true,
                    );
                },
            );
            frame.textures_delta.clear();
            output = Some(frame);
        }
        let shapes = output.unwrap().shapes;
        for expected in [
            "SLogic16 U3",
            "Test serial",
            "Manufacturer unavailable",
            "359F:3031",
            "2.10",
            "0.02",
            "480 Mb/s",
            "80 MS/s",
            "40 MS/s",
            "20 MS/s",
            "Die temperature",
            "Unavailable",
        ] {
            assert!(
                shapes.iter().any(|shape| {
                    contains_text(&shape.shape, expected)
                        && shape
                            .clip_rect
                            .contains_rect(shape.shape.visual_bounding_rect())
                }),
                "clipped or missing device information value {expected}"
            );
        }
    }

    #[test]
    fn diagnostics_show_the_reported_temperature_or_its_availability() {
        let ctx = Context::default();
        theme::install_dark(&ctx);
        for (die_temperature, expected) in [
            (DieTemperature::Unavailable, "Unavailable"),
            (DieTemperature::NotUpdating, "No new reading"),
            (DieTemperature::Celsius(36.25), "36.25 °C"),
        ] {
            let status = DiagnosticsStatus::Ready(Ok(FirmwareDiagnostics {
                die_temperature,
                ..Default::default()
            }));
            let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
                firmware_diagnostic_fields(ui, &status);
            });
            frame.textures_delta.clear();
            for text in ["Die temperature", expected] {
                assert!(
                    frame
                        .shapes
                        .iter()
                        .any(|shape| contains_text(&shape.shape, text)),
                    "missing diagnostic text {text}"
                );
            }
        }
    }
}
