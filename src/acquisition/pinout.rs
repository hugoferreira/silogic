use crate::{capture::channel_enabled, waveform::channel_color};
use eframe::egui::{
    self, Align2, Color32, FontId, Id, Popup, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, WidgetType, pos2, vec2,
};
use silogic_controls::theme::{BACKGROUND, LINE, MUTED, RAISED, TEXT, WARNING};

#[derive(Clone, Copy)]
enum Pin {
    Input(usize),
    Power,
    Ground,
    Clock,
}

use Pin::{Clock, Ground, Input, Power};

// Rear view of the SLogic16U3 connector, with its two key marks above VCC.
// https://wiki.sipeed.com/hardware/en/logic_analyzer/slogic16u3/Hardware_Specification.html
const ROWS: [[Pin; 12]; 2] = [
    [
        Power,
        Ground,
        Input(14),
        Input(12),
        Input(10),
        Input(8),
        Power,
        Ground,
        Input(6),
        Input(4),
        Input(2),
        Input(0),
    ],
    [
        Clock,
        Ground,
        Input(15),
        Input(13),
        Input(11),
        Input(9),
        Clock,
        Ground,
        Input(7),
        Input(5),
        Input(3),
        Input(1),
    ],
];
const LABELS: [&str; 16] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15",
];

pub(super) fn show(ui: &mut Ui, enabled_channels: &mut u16) {
    let (bounds, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.0), Sense::hover());
    let body = Rect::from_min_max(bounds.min + vec2(1.0, 20.0), bounds.max - vec2(1.0, 1.0));
    let header = Rect::from_min_max(
        body.min + vec2(13.0, 1.0),
        pos2(body.right() - 13.0, bounds.top() + 63.0),
    );
    let painter = ui.painter();
    let outline = Stroke::new(1.0, LINE);
    painter.rect(body, 10, RAISED, outline, StrokeKind::Inside);
    painter.rect(header, 3, BACKGROUND, outline, StrokeKind::Inside);
    for x in [body.left() + 8.0, body.right() - 8.0] {
        let center = pos2(x, header.center().y);
        painter.circle_stroke(center, 4.5, outline);
        painter.hline(x - 2.0..=x + 2.0, center.y, outline);
        painter.vline(x, center.y - 2.0..=center.y + 2.0, outline);
    }

    let pitch = header.width() / ROWS[0].len() as f32;
    for (row, pins) in ROWS.into_iter().enumerate() {
        let top = row == 0;
        let (label_y, socket_y, hit_top, hit_bottom) = if top {
            (7.0, 32.0, 0.0, 42.0)
        } else {
            (72.0, 52.0, 42.0, 82.0)
        };
        for (column, pin) in pins.into_iter().enumerate() {
            let x = header.left() + pitch * (column as f32 + 0.5);
            let hit = Rect::from_min_max(
                pos2(x - pitch / 2.0, bounds.top() + hit_top),
                pos2(x + pitch / 2.0, bounds.top() + hit_bottom),
            );
            let label = pos2(x, bounds.top() + label_y);
            let socket = pos2(x, bounds.top() + socket_y);
            if matches!(pin, Power) {
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        label + vec2(-3.5, 7.0),
                        label + vec2(3.5, 7.0),
                        label + vec2(0.0, 12.0),
                    ],
                    WARNING,
                    Stroke::NONE,
                ));
            }
            contact(
                ui,
                ui.id().with(("rear connector", row, column)),
                pin,
                hit,
                label,
                socket,
                enabled_channels,
            );
        }
    }
    ui.label(
        RichText::new("Rear view · Click a socket or number to toggle")
            .size(11.5)
            .color(MUTED),
    );
}

fn contact(
    ui: &Ui,
    id: Id,
    pin: Pin,
    hit: Rect,
    label_pos: Pos2,
    socket: Pos2,
    enabled_channels: &mut u16,
) {
    let response = ui
        .interact(hit, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let highlighted = response.hovered() || response.has_focus();
    let (label, tint, filled) = match pin {
        Input(channel) => {
            if response.clicked() {
                *enabled_channels ^= 1 << channel;
            }
            let selected = channel_enabled(*enabled_channels, channel);
            response.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::Checkbox,
                    response.enabled(),
                    selected,
                    format!("Digital input D{channel}"),
                )
            });
            if response.enabled() {
                response.on_hover_ui(|ui| {
                    let action = if selected { "Disable" } else { "Enable" };
                    ui.label(format!("D{channel} · {action} for the next capture"));
                });
            } else {
                response.on_disabled_hover_text(format!("Digital input D{channel}"));
            }
            (LABELS[channel], channel_color(channel), selected)
        }
        special => {
            let (label, title, details, tint) = match special {
                Power => (
                    "VCC",
                    "3.3 V power output",
                    "Both VCC pins share a 500 mA limit.",
                    WARNING,
                ),
                Ground => (
                    "G",
                    "Ground",
                    "Common ground reference for the signals.",
                    MUTED,
                ),
                Clock => (
                    "CK",
                    "Reserved",
                    "Reserved for a sample clock or trigger output.",
                    MUTED,
                ),
                Input(_) => unreachable!(),
            };
            response
                .widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), title));
            if response.enabled() {
                let popup = Popup::menu(&response).show(|ui| {
                    ui.label(RichText::new(title).strong());
                    ui.label(details);
                });
                if popup.is_none() {
                    response.on_hover_text(title);
                }
            } else {
                response.on_disabled_hover_text(title);
            }
            (label, tint, !matches!(pin, Clock))
        }
    };

    let is_input = matches!(pin, Input(_));
    let side = (hit.width() - 4.0).clamp(1.0, if is_input { 16.0 } else { 10.0 });
    let square = Rect::from_center_size(socket, vec2(side, side));
    let border = if highlighted {
        TEXT
    } else if filled || !is_input {
        tint
    } else {
        MUTED
    };
    let fill = if filled {
        tint.gamma_multiply(if is_input { 0.46 } else { 0.13 })
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect(
        square,
        2,
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    if is_input && filled {
        let corner = socket + vec2(-1.0, 2.5);
        let tick = Stroke::new(1.25, TEXT);
        ui.painter()
            .line_segment([socket + vec2(-3.5, 0.0), corner], tick);
        ui.painter()
            .line_segment([corner, socket + vec2(4.0, -3.0)], tick);
    }
    ui.painter().text(
        label_pos,
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(10.5),
        border,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{CentralPanel, Context, Event, Frame, Modifiers, PointerButton, RawInput};

    #[test]
    fn rear_view_pins_select_their_physical_inputs() {
        let ctx = Context::default();
        silogic_controls::theme::install_dark(&ctx);
        let render = |mask: &mut u16, enabled, events| {
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(288.0, 320.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
                        ui.add_enabled_ui(enabled, |ui| show(ui, mask));
                    });
                },
            );
            output.textures_delta.clear();
            output.shapes
        };
        let click = |pos| {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            vec![Event::PointerMoved(pos), button(true), button(false)]
        };

        let mut mask = 0;
        render(&mut mask, true, vec![]);
        render(&mut mask, true, click(pos2(70.0, 32.0))); // Socket for D14.
        assert_eq!(mask, 1 << 14);
        render(&mut mask, true, click(pos2(260.0, 72.0))); // Label for D1.
        assert_eq!(mask, (1 << 14) | (1 << 1));

        render(&mut mask, false, vec![]);
        render(&mut mask, false, click(pos2(260.0, 32.0))); // D0 while busy.
        assert_eq!(mask, (1 << 14) | (1 << 1));

        render(&mut mask, true, vec![]);
        render(&mut mask, true, click(pos2(28.0, 32.0))); // VCC opens information.
        let shapes = render(&mut mask, true, vec![]);
        assert!(shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "3.3 V power output")
        }));
        assert_eq!(mask, (1 << 14) | (1 << 1));
    }
}
