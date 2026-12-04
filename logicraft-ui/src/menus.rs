//! Shared popup layout and command rows for editor menus.
use super::buttons::bar_button;
use crate::icons::{Icon, icon};
use crate::theme::MUTED;
use egui::{Response, Ui, WidgetText, vec2};

#[derive(Clone, Copy, Default)]
pub struct Menu {
    width: Option<f32>,
    compact: bool,
}

impl Menu {
    pub const fn with_width(width: f32) -> Self {
        Self {
            width: Some(width),
            compact: false,
        }
    }

    pub const fn compact(width: f32) -> Self {
        Self {
            width: Some(width),
            compact: true,
        }
    }

    pub fn anchored<R>(self, trigger: &Response, contents: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        self.show(egui::Popup::menu(trigger), contents)
    }

    pub fn context<R>(self, target: &Response, contents: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        self.show(egui::Popup::context_menu(target), contents)
    }

    fn show<R>(self, popup: egui::Popup<'_>, contents: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let popup = match self.width {
            Some(width) => popup.width(width),
            None => popup,
        };
        popup
            .show(|ui| {
                if self.compact {
                    ui.spacing_mut().interact_size.y = 20.0;
                    ui.spacing_mut().item_spacing.y = 2.0;
                }
                contents(ui)
            })
            .map(|response| response.inner)
    }
}

/// Close the active menu when a command row is activated.
pub fn close_on_click(ui: &mut Ui, response: Response) -> bool {
    if response.clicked() {
        ui.close();
        true
    } else {
        false
    }
}

/// Draw a plain command row, including its disabled state.
pub fn action(ui: &mut Ui, title: impl Into<WidgetText>, enabled: bool) -> bool {
    let response = ui.add_enabled(enabled, egui::Button::new(title));
    close_on_click(ui, response)
}

pub fn icon_action(ui: &mut Ui, symbol: Icon, title: &str, width: f32, tip: &str) -> bool {
    let response = bar_button(ui, symbol, title, width, false, true, tip);
    close_on_click(ui, response)
}

pub fn icon_submenu<R>(
    ui: &mut Ui,
    symbol: Icon,
    title: &str,
    width: f32,
    tip: &str,
    contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let trigger = bar_button(ui, symbol, title, width, false, true, tip);
    icon(
        ui.painter(),
        trigger.rect.right_center() - vec2(13.0, 0.0),
        12.0,
        MUTED,
        Icon::Next,
    );
    egui::containers::menu::SubMenu::new()
        .show(ui, &trigger, contents)
        .map(|response| response.inner)
}
