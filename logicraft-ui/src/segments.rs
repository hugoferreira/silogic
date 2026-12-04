//! Shared segmented choices and switch rendering.
use super::{CONTROL_HEIGHT, CONTROL_PADDING, CONTROL_RADIUS, control_frame_shape};
use crate::theme::{BORDER, MINT, MINT_BG, MUTED, TEXT, one_line};
use egui::emath::GuiRounding;
use egui::{
    Align2, Color32, FontId, Id, Painter, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

/// Space between the control frame and a segment drawn inside it.
const SEGMENT_INSET: u8 = 3;
const SEGMENT_RADIUS: u8 = CONTROL_RADIUS.saturating_sub(SEGMENT_INSET);
const SEGMENT_TEXT_SIZE: f32 = 11.5;

pub(super) fn paint_toggle(ui: &Ui, rect: Rect, response: &Response, on: bool) {
    let painter = ui.painter();
    painter.add(control_frame_shape(
        rect,
        response.hovered(),
        response.has_focus(),
    ));
    let (off_half, on_half) = rect.split_left_right_at_fraction(0.5);
    let (thumb, title, state) = if on {
        (on_half, "On", Segment::Selected)
    } else {
        (off_half, "Off", Segment::Neutral)
    };
    paint_segment(
        painter,
        thumb.shrink(f32::from(SEGMENT_INSET)),
        title,
        state,
        false,
        Align2::CENTER_CENTER,
    );
}

fn segment_strip(ui: &mut Ui, height: f32) -> Option<(Id, Rect)> {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().add(control_frame_shape(rect, false, false));
    let inner = rect.shrink(f32::from(SEGMENT_INSET));
    inner.is_positive().then_some((response.id, inner))
}

#[derive(Clone, Copy, PartialEq)]
enum Segment {
    /// The chosen option.
    Selected,
    /// The thumb of a switch that is off.
    Neutral,
    Idle,
}

fn paint_segment(
    painter: &Painter,
    rect: Rect,
    title: &str,
    state: Segment,
    emphasis: bool,
    align: Align2,
) {
    let (fill, outline, color) = match state {
        Segment::Selected if emphasis => (MINT_BG.lerp_to_gamma(MINT, 0.14), MINT, MINT),
        Segment::Selected => (MINT_BG, MINT.gamma_multiply(0.45), MINT),
        Segment::Neutral => (BORDER, BORDER, MUTED),
        Segment::Idle if emphasis => (BORDER.gamma_multiply(0.6), Color32::TRANSPARENT, TEXT),
        Segment::Idle => (Color32::TRANSPARENT, Color32::TRANSPARENT, MUTED),
    };
    painter.rect(
        rect,
        SEGMENT_RADIUS,
        fill,
        Stroke::new(1.0, outline),
        StrokeKind::Inside,
    );
    let text_rect = if align == Align2::LEFT_CENTER {
        rect.shrink2(vec2(CONTROL_PADDING.min(rect.width() / 2.0), 0.0))
    } else {
        rect
    };
    let galley = one_line(
        painter,
        title,
        FontId::proportional(SEGMENT_TEXT_SIZE),
        color,
        text_rect.width(),
    );
    let position = align.align_size_within_rect(galley.size(), text_rect).min;
    painter.galley(position, galley, color);
}

/// A control holding one segment per option, with the chosen one filled.
/// Each option is `(value, title, hover text)`. Returns whether the value
/// changed.
/// Per draw: O(n + L) time and auxiliary space for n options and L label characters.
pub fn segments<T: Copy + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str, &str)],
) -> bool {
    if options.is_empty() {
        return false;
    }
    let Some((id, inner)) = segment_strip(ui, CONTROL_HEIGHT) else {
        return false;
    };
    let equal_width = inner.width() / options.len() as f32;
    let label_widths: Vec<_> = options
        .iter()
        .map(|&(_, title, _)| {
            ui.painter()
                .layout_no_wrap(
                    title.to_owned(),
                    FontId::proportional(SEGMENT_TEXT_SIZE),
                    TEXT,
                )
                .size()
                .x
                + 6.0
        })
        .collect();
    let equal = label_widths.iter().all(|&width| width <= equal_width);
    let total: f32 = label_widths.iter().sum();
    let scale = (inner.width() / total).min(1.0);
    let extra = (inner.width() - total).max(0.0) / options.len() as f32;
    let mut left = inner.left();
    let rects = label_widths.into_iter().map(|label_width| {
        let width = if equal {
            equal_width
        } else {
            label_width * scale + extra
        };
        let right = left + width;
        let rect =
            Rect::from_min_max(pos2(left, inner.top()), pos2(right, inner.bottom())).round_ui();
        left = right;
        rect
    });
    segment_choices(ui, id, value, options, rects, Align2::CENTER_CENTER)
}

/// Stack long choices in one frame, with full-width hit areas and leading labels.
/// Per draw: O(n + L) time and auxiliary space for n options and L label characters.
pub fn vertical_segments<T: Copy + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str, &str)],
) -> bool {
    const ROW_HEIGHT: f32 = 24.0;
    const ROW_GAP: f32 = 2.0;
    if options.is_empty() {
        return false;
    }
    let inset = f32::from(SEGMENT_INSET);
    let height =
        2.0 * inset + ROW_HEIGHT * options.len() as f32 + ROW_GAP * (options.len() - 1) as f32;
    let Some((id, inner)) = segment_strip(ui, height) else {
        return false;
    };
    let rects = (0..options.len()).map(|index| {
        let top = inner.top() + index as f32 * (ROW_HEIGHT + ROW_GAP);
        Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), ROW_HEIGHT)).round_ui()
    });
    segment_choices(ui, id, value, options, rects, Align2::LEFT_CENTER)
}

// O(n + L) time and auxiliary space for n responses and L label characters.
fn segment_choices<T: Copy + PartialEq>(
    ui: &Ui,
    id: egui::Id,
    value: &mut T,
    options: &[(T, &str, &str)],
    rects: impl Iterator<Item = Rect>,
    align: Align2,
) -> bool {
    let before = *value;
    let responses: Vec<_> = rects
        .enumerate()
        .map(|(index, rect)| {
            ui.interact(rect, id.with(index), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
        })
        .collect();
    if let Some(index) = responses.iter().position(Response::clicked) {
        *value = options[index].0;
    }
    for (segment, &(option, title, hint)) in responses.into_iter().zip(options) {
        let rect = segment.rect;
        let selected = *value == option;
        paint_segment(
            ui.painter(),
            rect,
            title,
            if selected {
                Segment::Selected
            } else {
                Segment::Idle
            },
            segment.hovered(),
            align,
        );
        if segment.has_focus() {
            ui.painter().rect_stroke(
                rect,
                SEGMENT_RADIUS,
                Stroke::new(1.0, MINT),
                StrokeKind::Inside,
            );
        }
        segment.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                segment.enabled(),
                selected,
                title,
            )
        });
        if !hint.is_empty() {
            segment.on_hover_text(hint);
        }
    }
    *value != before
}
