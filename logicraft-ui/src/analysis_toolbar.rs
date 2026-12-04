//! Shared layout and actions for the analysis panels.
use super::{icon_button, menus::Menu};
use crate::icons::Icon;
use egui::{Align, Color32, Layout, Response, RichText, Ui};

pub enum Section {
    Controls,
    Actions,
}

/// Lays out a panel title and its controls on the left, with actions on the right.
/// At narrow widths the actions wrap as a group onto their own row.
pub fn show(
    ui: &mut Ui,
    title: &str,
    status: Option<(&str, Color32)>,
    inline_width: f32,
    mut draw: impl FnMut(&mut Ui, Section),
) {
    ui.spacing_mut().item_spacing.y = 3.0;
    let stacked = ui.available_width() < inline_width;
    let heading = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.label(RichText::new(title).size(13.0).strong());
        if let Some((status, color)) = status {
            ui.add_space(4.0);
            ui.label(RichText::new(status).size(11.5).color(color));
        }
    };
    let right = |ui: &mut Ui, draw: &mut dyn FnMut(&mut Ui, Section)| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            draw(ui, Section::Actions);
        });
    };
    ui.horizontal(|ui| {
        heading(ui);
        draw(ui, Section::Controls);
        if !stacked {
            right(ui, &mut draw);
        }
    });
    if stacked {
        right(ui, &mut draw);
    }
}

pub fn end_buttons(
    ui: &mut Ui,
    close_hint: Option<&str>,
    more_hint: &str,
    more_active: bool,
) -> (bool, Response) {
    let close =
        close_hint.is_some_and(|hint| icon_button(ui, Icon::Close, false, true, hint).clicked());
    let more = icon_button(ui, Icon::More, more_active, true, more_hint);
    (close, more)
}

pub const OVERFLOW_MENU: Menu = Menu::compact(205.0);
