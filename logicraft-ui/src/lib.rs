//! Reusable Logicraft controls for egui applications.

pub mod analysis_toolbar;
pub mod buttons;
pub mod icons;
pub mod menus;
pub mod tabs;
pub mod theme;

mod properties;
mod segments;

pub use buttons::{bar_button, bar_button_sized, icon_button};
pub use properties::{CONTROL_NUMBER, Form, Property, menu_field, multiline};
pub use segments::{segments, vertical_segments};

use egui::{
    Align, Color32, Context, FontId, Frame, Id, Layout, Margin, Painter, Pos2, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use icons::Icon;
use theme::{BG, BORDER, DIM, MINT, MINT_BG, MUTED, ORANGE, PANEL, SURFACE, TEXT};

/// Outer corner radius of a Logicraft control, in points.
pub const CONTROL_RADIUS: u8 = 6;
const CARD_RADIUS: u8 = 6;

/// Default height of a property control.
const CONTROL_HEIGHT: f32 = 26.0;
/// Space between a control's left or right border and its content.
pub const CONTROL_PADDING: f32 = 7.0;

fn control_stroke(hovered: bool, focused: bool) -> Stroke {
    let color = if focused {
        MINT.gamma_multiply(0.5)
    } else if hovered {
        DIM
    } else {
        BORDER
    };
    Stroke::new(1.0, color)
}

/// The frame shared by every property control.
pub fn control_frame_shape(rect: Rect, hovered: bool, focused: bool) -> egui::Shape {
    egui::epaint::RectShape::new(
        rect,
        CONTROL_RADIUS,
        SURFACE,
        control_stroke(hovered, focused),
        StrokeKind::Inside,
    )
    .into()
}

pub fn configure(ctx: &Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = BG;
    visuals.override_text_color = Some(TEXT);
    visuals.widgets.inactive.bg_fill = SURFACE;
    visuals.widgets.inactive.weak_bg_fill = SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.bg_fill = BORDER;
    visuals.widgets.active.bg_fill = MINT_BG;
    visuals.selection.bg_fill = MINT_BG;
    visuals.selection.stroke = Stroke::new(1.0, MINT);
    let widgets = &mut visuals.widgets;
    for state in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.corner_radius = CONTROL_RADIUS.into();
    }
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals(visuals);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = vec2(6.0, 7.0);
        style.spacing.interact_size.y = 28.0;
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.0));
    });
}

pub fn visible_rows(ui: &mut Ui, height: f32, count: usize, mut draw: impl FnMut(&mut Ui, usize)) {
    let top = ui.cursor().top();
    let spacing = ui.spacing().item_spacing.y;
    let stride = height + spacing;
    let visible = clipped_rows(ui.clip_rect(), top, stride, count);
    let skip = |ui: &mut Ui, rows| {
        if rows > 0 {
            ui.allocate_space(vec2(0.0, stride * rows as f32 - spacing));
            ui.skip_ahead_auto_ids(rows - 1);
        }
    };
    skip(ui, visible.start);
    let after = count - visible.end;
    for row in visible {
        draw(ui, row);
    }
    skip(ui, after);
}

/// Render clipped rows inside an already scrolling panel.
pub fn panel_rows(
    ui: &mut Ui,
    id: &'static str,
    count: usize,
    height: f32,
    mut draw: impl FnMut(&mut Ui, usize),
) {
    let spacing = ui.spacing().item_spacing.y;
    let step = height + spacing;
    let total = (count as f32 * step - spacing).max(0.0);
    let (block, _) = ui.allocate_exact_size(vec2(ui.available_width(), total), Sense::hover());
    let clip = ui.clip_rect().intersect(block);
    if clip.is_negative() || count == 0 {
        return;
    }
    let visible = clipped_rows(clip, block.top(), step, count);
    let bounds = Rect::from_min_max(
        pos2(block.left(), block.top() + visible.start as f32 * step),
        pos2(block.right(), block.bottom()),
    );
    let mut rows = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(bounds));
    for index in visible {
        rows.push_id(index, |ui| draw(ui, index));
    }
}

fn clipped_rows(clip: Rect, top: f32, stride: f32, count: usize) -> std::ops::Range<usize> {
    let first = (((clip.top() - top) / stride).floor() as usize).min(count);
    let end = (((clip.bottom() - top) / stride).ceil() as usize).clamp(first, count);
    first..end
}

pub fn panel_frame(fill: Color32, x: i8, y: i8) -> Frame {
    Frame::NONE
        .fill(fill)
        .inner_margin(Margin::symmetric(x, y))
        .stroke(Stroke::NONE)
}

pub fn text(ui: &mut Ui, value: impl Into<String>, size: f32, color: Color32) {
    ui.label(RichText::new(value).size(size).color(color));
}

/// A note under the row of a form that it explains.
pub fn hint(ui: &mut Ui, value: impl Into<String>) {
    text(ui, value, 11.5, MUTED);
}

/// A problem with a value of a form or with the selected item.
pub fn warning(ui: &mut Ui, value: impl Into<String>) {
    text(ui, value, 11.5, ORANGE);
}

pub fn section(ui: &mut Ui, value: &str) {
    ui.label(
        RichText::new(value)
            .size(10.5)
            .monospace()
            .strong()
            .color(MUTED),
    );
}

pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 24.0), Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), Stroke::new(1.0, BORDER));
}

pub fn focus_outline(painter: &Painter, rect: Rect, response: &Response) {
    focus_outline_with_color(painter, rect, response, MINT);
}

fn focus_outline_with_color(painter: &Painter, rect: Rect, response: &Response, color: Color32) {
    if response.enabled() && response.has_focus() && rect.width() > 4.0 && rect.height() > 4.0 {
        painter.rect_stroke(
            rect.shrink(1.0),
            CONTROL_RADIUS.saturating_sub(1),
            Stroke::new(1.0, color),
            StrokeKind::Inside,
        );
    }
}

pub fn card_frame(fill: Color32, radius: u8, margin: Margin) -> Frame {
    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(radius)
        .inner_margin(margin)
}

pub fn inspector_card(ui: &mut Ui, rows: impl FnOnce(&mut Ui)) {
    card_frame(BG, CARD_RADIUS, Margin::symmetric(9, 7)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        rows(ui);
    });
}

pub fn settings_group(ui: &mut Ui, title: &str, contents: impl FnOnce(&mut Ui)) {
    settings_card(ui, |ui| settings_group_title(ui, title), contents);
}

pub fn settings_card<T>(
    ui: &mut Ui,
    header: impl FnOnce(&mut Ui),
    contents: impl FnOnce(&mut Ui) -> T,
) -> T {
    let width = ui.available_width();
    card_frame(BG, CARD_RADIUS, Margin::symmetric(9, 6))
        .show(ui, |ui| {
            ui.set_min_width((width - 20.0).max(0.0));
            ui.spacing_mut().item_spacing.y = 5.0;
            header(ui);
            contents(ui)
        })
        .inner
}

pub fn settings_group_title(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).size(11.0).strong().color(MUTED));
}

pub struct SettingsWindow<'a> {
    pub id: Id,
    pub title: &'a str,
    pub default_pos: Pos2,
    pub width: f32,
}

pub fn settings_window<T, A>(
    ctx: &Context,
    window: SettingsWindow<'_>,
    open: &mut bool,
    actions: impl FnOnce(&mut Ui) -> A,
    contents: impl FnOnce(&mut Ui) -> T,
) -> Option<(A, T)> {
    let SettingsWindow {
        id,
        title,
        default_pos,
        width,
    } = window;
    let style = ctx.style_of(egui::Theme::Dark);
    let (actions, value, close) = egui::Window::new(title)
        .id(id)
        .open(open)
        .default_pos(default_pos)
        .default_width(width)
        .min_width(width)
        .max_width(width)
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .frame(
            Frame::window(&style)
                .fill(PANEL)
                .stroke(Stroke::new(1.0, BORDER))
                .inner_margin(Margin::same(12)),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            let (actions, close) = ui
                .horizontal(|ui| {
                    ui.label(RichText::new(title).size(15.0).strong().color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let close = icon_button(
                            ui,
                            Icon::Close,
                            false,
                            true,
                            &format!("Close {}", title.to_lowercase()),
                        )
                        .clicked();
                        (actions(ui), close)
                    })
                    .inner
                })
                .inner;
            ui.spacing_mut().item_spacing.y = 6.0;
            let inactive = &mut ui.visuals_mut().widgets.inactive;
            inactive.bg_fill = SURFACE;
            inactive.weak_bg_fill = SURFACE;
            inactive.bg_stroke = Stroke::new(1.0, BORDER);
            (actions, contents(ui), close)
        })
        .and_then(|response| response.inner)?;
    if close {
        *open = false;
        ctx.request_repaint();
    }
    Some((actions, value))
}
