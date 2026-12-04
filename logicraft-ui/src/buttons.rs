//! Buttons shared by the toolbar, panels, and reference.
use super::{CONTROL_RADIUS, focus_outline, focus_outline_with_color};
use crate::icons::{Icon, icon};
use crate::theme::{DIM, MINT, MINT_BG, MUTED, ORANGE, SURFACE, TEXT, label};
use egui::{
    Align2, Button, Color32, IntoAtoms, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
    pos2, vec2, widget_style::WidgetState,
};

/// Hide an idle button's frame while reserving its border in every state.
/// Call before adding the button so egui's next widget ID identifies it.
pub fn quiet_frame<'a>(ui: &Ui, button: Button<'a>) -> Button<'a> {
    let state = ui
        .ctx()
        .read_response(ui.next_auto_id())
        .map_or(WidgetState::Inactive, |response| response.widget_state());
    if state == WidgetState::Inactive {
        let width = ui.visuals().widgets.inactive.bg_stroke.width;
        button
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(width, Color32::TRANSPARENT))
    } else {
        button
    }
}

/// A selectable row with a stable size when an unselected item is hovered.
pub fn selectable<'a>(ui: &mut Ui, selected: bool, title: impl IntoAtoms<'a>) -> Response {
    let button = Button::new(title).selected(selected).frame(true);
    let button = if selected {
        button
    } else {
        quiet_frame(ui, button)
    };
    ui.add(button)
}

pub const TOOLBAR_BUTTON_HEIGHT: f32 = if cfg!(target_os = "macos") {
    28.0
} else {
    33.0
};

pub fn bar_button(
    ui: &mut Ui,
    symbol: Icon,
    title: &str,
    width: f32,
    selected: bool,
    enabled: bool,
    tip: &str,
) -> Response {
    bar_button_sized(ui, symbol, title, vec2(width, 33.0), selected, enabled, tip)
}

pub fn bar_button_sized(
    ui: &mut Ui,
    symbol: Icon,
    title: &str,
    size: Vec2,
    selected: bool,
    enabled: bool,
    tip: &str,
) -> Response {
    let style = if selected {
        BarButtonStyle::Selected
    } else {
        BarButtonStyle::Plain
    };
    styled_bar_button(ui, symbol, title, size, style, enabled, tip)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BarButtonStyle {
    Plain,
    Selected,
    Warning,
}

// O(L) time and space for laying out a title of L characters.
pub fn styled_bar_button(
    ui: &mut Ui,
    symbol: Icon,
    title: &str,
    size: Vec2,
    style: BarButtonStyle,
    enabled: bool,
    tip: &str,
) -> Response {
    let enabled = enabled && ui.is_enabled();
    let (rect, response) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let p = ui.painter();
    let accent = match style {
        BarButtonStyle::Selected => Some((MINT, MINT_BG, MINT.gamma_multiply(0.32))),
        BarButtonStyle::Warning if enabled => {
            let strength = if response.hovered() { 0.25 } else { 0.15 };
            Some((
                ORANGE,
                ORANGE.gamma_multiply(strength),
                ORANGE.gamma_multiply(0.53),
            ))
        }
        BarButtonStyle::Plain | BarButtonStyle::Warning => None,
    };
    let color = if !enabled {
        DIM.gamma_multiply(0.62)
    } else {
        accent.map_or(MUTED, |(tint, _, _)| tint)
    };
    if let Some((_, fill, border)) = accent {
        p.rect(
            rect,
            CONTROL_RADIUS,
            fill,
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
    } else {
        let fill = if response.hovered() && enabled {
            SURFACE
        } else {
            Color32::TRANSPARENT
        };
        p.rect_filled(rect, CONTROL_RADIUS, fill);
    }
    let pos = if title.is_empty() {
        rect.center()
    } else {
        pos2(rect.left() + 16.0, rect.center().y)
    };
    icon(p, pos, 16.0, color, symbol);
    if !title.is_empty() {
        label(
            p,
            pos + vec2(13.0, 0.0),
            Align2::LEFT_CENTER,
            title,
            13.0,
            if enabled && accent.is_none() {
                TEXT
            } else {
                color
            },
        );
    }
    focus_outline_with_color(p, rect, &response, accent.map_or(MINT, |(tint, _, _)| tint));
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            enabled,
            style == BarButtonStyle::Selected,
            tip,
        )
    });
    let response = response.on_hover_text(tip);
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

pub fn icon_button(
    ui: &mut Ui,
    symbol: Icon,
    selected: bool,
    enabled: bool,
    tooltip: &str,
) -> Response {
    bar_button_sized(ui, symbol, "", vec2(25.0, 24.0), selected, enabled, tooltip)
}

pub fn toolbar_button(
    ui: &mut Ui,
    symbol: Icon,
    title: &str,
    width: f32,
    selected: bool,
    enabled: bool,
    tip: &str,
) -> Response {
    bar_button_sized(
        ui,
        symbol,
        title,
        vec2(width, TOOLBAR_BUTTON_HEIGHT),
        selected,
        enabled,
        tip,
    )
}

pub fn run_button(ui: &mut Ui, running: bool) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(88.0, TOOLBAR_BUTTON_HEIGHT), Sense::click());
    let (tint, icon_kind, title, action) = if running {
        (MINT, Icon::Pause, "Running", "Pause simulation (Space)")
    } else {
        (ORANGE, Icon::Play, "Paused", "Resume simulation (Space)")
    };
    let emphasis = if response.hovered() { 0.25 } else { 0.15 };
    ui.painter().rect(
        rect,
        CONTROL_RADIUS,
        tint.gamma_multiply(emphasis),
        Stroke::new(1.0, tint.gamma_multiply(0.53)),
        StrokeKind::Inside,
    );
    icon(
        ui.painter(),
        rect.left_center() + vec2(16.0, 0.0),
        16.0,
        tint,
        icon_kind,
    );
    label(
        ui.painter(),
        rect.left_center() + vec2(30.0, 0.0),
        Align2::LEFT_CENTER,
        title,
        13.0,
        tint,
    );
    focus_outline(ui.painter(), rect, &response);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), title)
    });
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(action)
}

/// A button for the action that completes a dialog or an edit.
pub fn primary_button(ui: &mut Ui, enabled: bool, title: &str) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(title).color(MINT)).fill(MINT_BG),
    )
}
