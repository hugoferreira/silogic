use super::{App, CaptureJob, Phase};
use crate::{
    acquisition,
    device::{self, CaptureMode, Device, LinkSpeed},
};
use eframe::egui::{self, Color32, ComboBox, Context, Margin, RichText, Ui, vec2};
#[cfg(test)]
use silogic_controls::theme;
use silogic_controls::{
    Appearance, Command, Icon, Property, SettingsWindow, buttons, rule, settings_group,
    settings_window, surface,
    theme::{ACCENT, ERROR, MUTED, RAISED, TEXT, WARNING},
    trailing,
};
use std::sync::atomic::Ordering;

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
        if let CaptureJob::Recording { cancel, phase, .. } = &self.capture_job {
            let stopping = cancel.load(Ordering::Relaxed);
            match phase {
                Some(Phase::Finishing) => return (Command::new("Processing…"), false),
                Some(Phase::Recording) if !stopping => {
                    return (
                        Command::new("Stop capture")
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

        let has_inputs = self.library.settings.enabled_channels != 0;
        let speed = self.device_link();
        let has_rate = !self.library.settings.sample_rates(speed).is_empty();
        let valid_trigger = self.library.settings.mode != CaptureMode::Trigger
            || self.library.settings.trigger_condition().is_ok();
        let start = Command::new("Start capture")
            .icon(Icon::Record)
            .appearance(Appearance::Context);
        let start = if !has_inputs {
            start.tooltip("Select at least one digital input")
        } else if !has_rate {
            start.tooltip("Connect the analyzer to a faster USB port")
        } else if !valid_trigger {
            start.tooltip("Adjust the trigger pulse width limits")
        } else {
            start
        };
        (
            start,
            has_rate && valid_trigger && !self.capture_job.busy() && !self.scan_running,
        )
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
        surface(RAISED, Margin::same(9)).show(ui, |ui| {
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
                    let idle = !self.scan_running && !self.capture_job.busy();
                    if ui.add_enabled(idle, Command::new("Scan USB")).clicked() {
                        self.scan(ctx);
                    }
                    if show_info_button {
                        let info = Command::new("Info")
                            .tooltip("Show USB details for the connected analyzer");
                        let info = if self.device_info_open {
                            info.selected(true)
                        } else {
                            info
                        };
                        if ui.add(info).clicked() {
                            self.device_info_open = !self.device_info_open;
                        }
                    }
                });
            });
            if self.devices.len() > 1 {
                ui.add_space(4.0);
                ui.add_enabled_ui(!self.capture_job.busy() && !self.scan_running, |ui| {
                    ComboBox::from_id_salt("hardware source")
                        .width(ui.available_width() - 8.0)
                        .selected_text(self.devices[self.device_index].name())
                        .show_ui(ui, |ui| {
                            for (i, device) in self.devices.iter().enumerate() {
                                if buttons::selectable(ui, i == self.device_index, device.name())
                                    .clicked()
                                {
                                    self.device_index = i;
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
        let Some(device) = self.devices.get(self.device_index) else {
            self.device_info_open = false;
            return;
        };
        let info = device.usb_info();
        let link = device.link_speed();
        settings_window(
            ctx,
            SettingsWindow {
                id: egui::Id::new("device information"),
                title: "Device information",
                default_pos: ctx.content_rect().center() - vec2(170.0, 202.0),
                width: 340.0,
            },
            &mut self.device_info_open,
            |_| (),
            |ui| device_info_fields(ui, info, link),
        );
    }
}

fn device_info_fields(ui: &mut Ui, info: slogic_usb::UsbInfo<'_>, link: LinkSpeed) {
    settings_group(ui, "USB identity", |ui| {
        for (label, value) in [
            ("Product", info.product),
            ("Manufacturer", info.manufacturer),
            ("Serial number", info.serial),
        ] {
            let reported = value.map(str::trim).filter(|value| !value.is_empty());
            Property::settings(label).value(ui, reported.unwrap_or("Unavailable"), TEXT);
        }
        let id = format!("{:04X}:{:04X}", info.vendor_id, info.product_id);
        Property::settings("USB vendor / product ID").value(ui, &id, TEXT);
        Property::settings("USB device revision")
            .hover("Release number reported in the USB descriptor")
            .value(ui, &usb_release(info.device_revision), TEXT);
    });
    settings_group(ui, "USB connection", |ui| {
        Property::settings("USB specification").value(ui, &usb_release(info.usb_version), TEXT);
        Property::settings("Negotiated speed").value(
            ui,
            info.negotiated_speed.unwrap_or("Unavailable"),
            TEXT,
        );
    });
    if info.negotiated_speed.is_some() {
        settings_group(ui, "SiLogic limits on this connection", |ui| {
            for bank in [4, 8, device::CHANNEL_COUNT] {
                let mask = ((1_u32 << bank) - 1) as u16;
                let speed = slogic_usb::sample_rates(mask, link)
                    .last()
                    .map_or_else(|| "Unavailable".into(), |rate| format!("{rate} MS/s"));
                Property::settings(&format!("{bank} digital inputs")).value(ui, &speed, TEXT);
            }
        });
    }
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

    #[test]
    fn displays_usb_release_fields_as_bcd_with_a_raw_fallback() {
        assert_eq!(usb_release(0x0320), "3.20");
        assert_eq!(usb_release(0x0002), "0.02");
        assert_eq!(usb_release(0x12a0), "0x12a0");
    }

    #[test]
    fn device_information_renders_reported_values_and_link_limits() {
        fn contains_text(shape: &egui::Shape, text: &str) -> bool {
            match shape {
                egui::Shape::Text(shape) => shape.galley.text() == text,
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains_text(shape, text)),
                _ => false,
            }
        }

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
            let mut frame = ctx.run_ui(egui::RawInput::default(), |_| {
                settings_window(
                    &ctx,
                    SettingsWindow {
                        id: egui::Id::new("device information test"),
                        title: "Device information",
                        default_pos: egui::Pos2::ZERO,
                        width: 340.0,
                    },
                    &mut open,
                    |_| (),
                    |ui| device_info_fields(ui, info, LinkSpeed::Usb2),
                );
            });
            frame.textures_delta.clear();
            output = Some(frame);
        }
        let shapes = output.unwrap().shapes;
        for expected in [
            "Test serial",
            "Unavailable",
            "359F:3031",
            "2.10",
            "0.02",
            "480 Mb/s",
            "80 MS/s",
            "40 MS/s",
            "20 MS/s",
        ] {
            assert!(
                shapes
                    .iter()
                    .any(|shape| contains_text(&shape.shape, expected)),
                "missing device information value {expected}"
            );
        }
    }
}
