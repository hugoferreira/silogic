//! Composable egui controls for compact desktop toolbars, panels, and dialogs.

mod icons;
pub mod theme;

pub use icons::Icon;
pub use logicraft_ui::icons::Icon as SharedIcon;
pub use logicraft_ui::{
    Property, SettingsWindow, buttons, menu_field, menus, segments, settings_group,
    settings_window, tabs,
};

use egui::{
    Align, Atom, AtomExt, Atoms, Button, Frame, Id, InnerResponse, Layout, Margin, Response,
    RichText, Sense, Stroke, Ui, Widget, WidgetInfo, WidgetType, vec2,
};
use theme::{
    ACCENT, CONTEXT, CONTROL_RADIUS, LINE, MUTED, ON_ACCENT, PANE_RADIUS, SURFACE, TEXT, TOOLBAR,
};

const COMMAND_HEIGHT: f32 = 28.0;
const COMMAND_MIN_WIDTH: f32 = 30.0;
const COMMAND_ICON_SIZE: f32 = 16.0;
const TRAILING_ICON_SIZE: f32 = 13.0;
const TOOLBAR_MARGIN: Margin = Margin::symmetric(10, 5);

#[derive(Clone, Copy, Default)]
pub enum Appearance {
    #[default]
    Standard,
    Quiet,
    Primary,
    Context,
}

/// A text or icon command with a consistent hit target, focus behavior, and accessible name.
pub struct Command<'a> {
    label: &'a str,
    show_label: bool,
    icon: Option<Icon>,
    trailing: Option<Icon>,
    appearance: Appearance,
    selected: Option<bool>,
    label_width: f32,
    min_width: f32,
    tint: Option<egui::Color32>,
    tooltip: Option<&'a str>,
}

impl<'a> Command<'a> {
    pub fn new(label: &'a str) -> Self {
        Self {
            label,
            show_label: true,
            icon: None,
            trailing: None,
            appearance: Appearance::Standard,
            selected: None,
            label_width: f32::INFINITY,
            min_width: COMMAND_MIN_WIDTH,
            tint: None,
            tooltip: None,
        }
    }

    pub fn icon_only(label: &'a str, icon: Icon) -> Self {
        Self {
            show_label: false,
            icon: Some(icon),
            appearance: Appearance::Quiet,
            tooltip: Some(label),
            ..Self::new(label)
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn trailing_icon(mut self, icon: Icon) -> Self {
        self.trailing = Some(icon);
        self
    }

    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = appearance;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    pub fn label_width(mut self, width: f32) -> Self {
        self.label_width = width;
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// Use a semantic color to distinguish a command within a group of choices.
    pub fn tint(mut self, color: egui::Color32) -> Self {
        self.tint = Some(color);
        self
    }

    pub fn tooltip(mut self, tooltip: &'a str) -> Self {
        self.tooltip = Some(tooltip);
        self
    }

    /// Attach a Logicraft menu to this command.
    pub fn menu<R>(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let response = ui.add(self);
        menus::Menu::default().anchored(&response, contents)
    }
}

impl Widget for Command<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let icon_id = Id::new("leading icon");
        let trailing_id = Id::new("trailing icon");
        let mut atoms = Atoms::default();
        if self.icon.is_some() {
            atoms.push_right(Atom::custom(icon_id, egui::Vec2::splat(COMMAND_ICON_SIZE)));
        }
        let text_color = self.tint.unwrap_or_else(|| match self.appearance {
            Appearance::Primary => ON_ACCENT,
            _ if self.selected == Some(true) => ACCENT,
            _ if self.selected == Some(false) => MUTED,
            _ => TEXT,
        });
        if self.show_label {
            let text = RichText::new(self.label).size(13.0).color(text_color);
            let text = if matches!(self.appearance, Appearance::Primary | Appearance::Context) {
                text.strong()
            } else {
                text
            };
            atoms.push_right(text.atom_max_size(vec2(self.label_width, f32::INFINITY)));
        }
        if self.trailing.is_some() {
            atoms.push_right(Atom::custom(
                trailing_id,
                egui::Vec2::splat(TRAILING_ICON_SIZE),
            ));
        }

        let mut button = Button::new(atoms)
            .gap(5.0)
            .min_size(vec2(self.min_width, COMMAND_HEIGHT))
            .corner_radius(CONTROL_RADIUS)
            .truncate();
        button = match self.appearance {
            Appearance::Quiet if self.selected != Some(true) => buttons::quiet_frame(ui, button),
            Appearance::Standard | Appearance::Quiet => button,
            Appearance::Primary => button.fill(ACCENT),
            Appearance::Context => button.fill(CONTEXT),
        };
        if let Some(selected) = self.selected {
            button = button.selected(selected);
            if selected && let Some(tint) = self.tint {
                button = button
                    .fill(tint.gamma_multiply(0.22))
                    .stroke(Stroke::new(1.0, tint.gamma_multiply(0.64)));
            }
        }
        let response = button.atom_ui(ui);
        for (icon, id) in [(self.icon, icon_id), (self.trailing, trailing_id)] {
            if let (Some(icon), Some(rect)) = (icon, response.rect(id)) {
                icon.paint(ui.painter(), rect, text_color);
            }
        }
        let response = response.response;
        if !self.show_label {
            response.widget_info(|| match self.selected {
                Some(selected) => WidgetInfo::selected(
                    WidgetType::Button,
                    response.enabled(),
                    selected,
                    self.label,
                ),
                None => WidgetInfo::labeled(WidgetType::Button, response.enabled(), self.label),
            });
        }
        match self.tooltip {
            Some(text) if response.enabled() => response.on_hover_text(text),
            Some(text) => response.on_disabled_hover_text(text),
            None => response,
        }
    }
}

/// A horizontal command row that can host any egui widgets.
#[derive(Clone, Copy)]
pub enum Toolbar {
    Window,
    Panel,
}

impl Toolbar {
    pub fn show<R>(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        let frame = match self {
            Self::Window => Frame::new().fill(TOOLBAR).inner_margin(TOOLBAR_MARGIN),
            Self::Panel => Frame::new()
                .fill(SURFACE)
                .inner_margin(TOOLBAR_MARGIN)
                .corner_radius(egui::CornerRadius {
                    nw: PANE_RADIUS - 1,
                    ne: PANE_RADIUS - 1,
                    sw: 0,
                    se: 0,
                }),
        };
        let result = frame.show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().interact_size.y = COMMAND_HEIGHT;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                contents(ui)
            })
            .inner
        });
        if matches!(self, Self::Panel) {
            let rect = result.response.rect;
            ui.painter()
                .hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, LINE));
        }
        result
    }
}

/// Place a group against the right edge. Add its commands from right to left.
pub fn trailing<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    ui.with_layout(Layout::right_to_left(Align::Center), contents)
}

/// Separate neighboring groups without filling the toolbar's height.
pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 21.0), Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), Stroke::new(1.0, LINE));
}

/// A framed content surface. Use nested egui layouts to arrange its contents.
pub fn surface(fill: egui::Color32, margin: Margin) -> Frame {
    Frame::new()
        .fill(fill)
        .inner_margin(margin)
        .corner_radius(PANE_RADIUS)
        .stroke(Stroke::new(1.0, LINE))
}

/// A horizontal divider for an inspector or a settings form.
pub fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.center().y, Stroke::new(1.0, LINE));
}

pub fn heading(ui: &mut Ui, text: &str) -> Response {
    ui.label(RichText::new(text).strong().size(14.0).color(TEXT))
}

pub fn metric(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(RichText::new(text).monospace().size(11.5).color(MUTED))
}
