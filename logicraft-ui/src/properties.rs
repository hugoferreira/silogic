//! Shared inspector and settings fields.

use super::segments::{paint_toggle, segments};
use super::{CONTROL_HEIGHT, CONTROL_PADDING, CONTROL_RADIUS, buttons, control_stroke, text};
use crate::theme::{MUTED, SURFACE};
use egui::{
    Align, Color32, FontId, Layout, Margin, Rect, Response, RichText, Sense, Ui, Vec2, pos2, vec2,
};

/// Size of text and choices inside a control.
const CONTROL_TEXT: f32 = 12.5;
/// Size of the monospace numbers inside a control.
pub const CONTROL_NUMBER: f32 = 11.5;

/// Give the egui widgets added to `ui` the control frame, size, padding and
/// fonts. Text fields, combo boxes, drag fields and buttons then draw the
/// same frame as [`control_frame_shape`](super::control_frame_shape).
fn control_style(ui: &mut Ui, size: Vec2) {
    let spacing = ui.spacing_mut();
    spacing.interact_size = size;
    spacing.button_padding = vec2(CONTROL_PADDING, 0.0);
    spacing.item_spacing.x = 4.0;
    let style = ui.style_mut();
    style.drag_value_text_style = egui::TextStyle::Monospace;
    style.text_styles.insert(
        egui::TextStyle::Monospace,
        FontId::monospace(CONTROL_NUMBER),
    );
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(CONTROL_TEXT));
    let visuals = &mut style.visuals;
    visuals.text_edit_bg_color = Some(SURFACE);
    visuals.selection.stroke = control_stroke(false, true);
    let widgets = &mut visuals.widgets;
    for (state, hovered, focused) in [
        (&mut widgets.noninteractive, false, false),
        (&mut widgets.inactive, false, false),
        (&mut widgets.hovered, true, false),
        (&mut widgets.active, false, true),
        (&mut widgets.open, false, true),
    ] {
        state.bg_fill = SURFACE;
        state.weak_bg_fill = SURFACE;
        state.bg_stroke = control_stroke(hovered, focused);
        state.corner_radius = CONTROL_RADIUS.into();
        state.expansion = 0.0;
    }
}

/// Where a property row puts its control.
#[derive(Clone, Copy)]
pub enum Form {
    /// The control takes 45 % of the row at its right edge.
    Inspector,
    /// The title takes a fixed column and the control fills the rest.
    Settings,
}

/// One row of a property form: a title on the left and a control on the
/// right. Every control has the same height, frame and padding, so the rows
/// of a form line up.
#[derive(Clone, Copy)]
pub struct Property<'a> {
    title: &'a str,
    form: Form,
    hover: &'a str,
    disabled_hover: &'a str,
    enabled: bool,
    placeholder: &'a str,
    clamp: bool,
    step: f64,
}

impl<'a> Property<'a> {
    pub fn new(form: Form, title: &'a str) -> Self {
        Self {
            title,
            form,
            hover: "",
            disabled_hover: "",
            enabled: true,
            placeholder: "",
            clamp: true,
            step: 1.0,
        }
    }

    pub fn inspector(title: &'a str) -> Self {
        Self::new(Form::Inspector, title)
    }

    pub fn settings(title: &'a str) -> Self {
        Self::new(Form::Settings, title)
    }

    /// Text shown when the pointer rests on the control. A quantity control
    /// uses it as the name in its own hover text.
    pub fn hover(mut self, hover: &'a str) -> Self {
        self.hover = hover;
        self
    }

    /// Text shown when the pointer rests on the control while it is disabled.
    pub fn disabled_hover(mut self, hover: &'a str) -> Self {
        self.disabled_hover = hover;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Text a choice shows while its value matches none of the options.
    pub fn placeholder(mut self, placeholder: &'a str) -> Self {
        self.placeholder = placeholder;
        self
    }

    /// Keep a count that is already outside its range until it is edited.
    pub fn keep_out_of_range(mut self) -> Self {
        self.clamp = false;
        self
    }

    /// Change of a count per dragged point.
    pub fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    /// Lay out the row and run `contents` in the control's rectangle. Special
    /// controls use this directly; egui widgets added there get the shared
    /// frame and fill the rectangle.
    pub fn show<T>(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> T) -> T {
        self.row(ui, Align::Center, |ui, _| contents(ui))
    }

    /// `contents` also receives the rectangle of the title.
    fn row<T>(self, ui: &mut Ui, align: Align, contents: impl FnOnce(&mut Ui, Rect) -> T) -> T {
        let width = ui.available_width();
        let (field_width, gap, font) = match self.form {
            Form::Inspector => ((width * 0.45).clamp(76.0, 110.0), 9.0, 12.5),
            Form::Settings => ((width - 98.0).max(1.0), 7.0, 12.0),
        };
        let color = if self.enabled {
            MUTED
        } else {
            MUTED.gamma_multiply(0.5)
        };
        let title_width = (width - field_width - gap).max(1.0);
        let caption = ui.painter().layout(
            self.title.into(),
            FontId::proportional(font),
            color,
            title_width,
        );
        let (row, _) = ui.allocate_exact_size(
            vec2(width, CONTROL_HEIGHT.max(caption.size().y + 5.0)),
            Sense::hover(),
        );
        ui.painter().galley(
            pos2(row.left(), row.center().y - caption.size().y / 2.0),
            caption,
            color,
        );
        let field = Rect::from_min_size(
            pos2(
                row.right() - field_width,
                row.center().y - CONTROL_HEIGHT * 0.5,
            ),
            vec2(field_width, CONTROL_HEIGHT),
        );
        let mut builder = egui::UiBuilder::new()
            .max_rect(field)
            .layout(Layout::left_to_right(Align::Center).with_main_align(align));
        if matches!(self.form, Form::Settings) {
            builder = builder.id_salt(self.title);
        }
        let mut child = ui.new_child(builder);
        child.set_clip_rect(child.clip_rect().intersect(row));
        if !self.enabled {
            child.disable();
        }
        control_style(&mut child, field.size());
        contents(&mut child, row.with_max_x(field.left() - gap))
    }

    fn describe(self, response: Response, kind: egui::WidgetType) -> Response {
        response.widget_info(|| egui::WidgetInfo::labeled(kind, response.enabled(), self.title));
        self.hint(response)
    }

    fn hint(self, mut response: Response) -> Response {
        if !self.hover.is_empty() {
            response = response.on_hover_text(self.hover);
        }
        self.disabled_hint(response)
    }

    fn disabled_hint(self, response: Response) -> Response {
        if self.disabled_hover.is_empty() {
            response
        } else {
            response.on_disabled_hover_text(self.disabled_hover)
        }
    }

    /// A single line of free text. `hint` shows while the text is empty.
    pub fn text(self, ui: &mut Ui, value: &mut String, hint: &str) -> Response {
        self.show(ui, |ui| {
            let size = ui.spacing().interact_size;
            let response = ui.add(
                egui::TextEdit::singleline(value)
                    .hint_text(RichText::new(hint).size(CONTROL_TEXT))
                    .font(FontId::proportional(CONTROL_TEXT))
                    .margin(Margin::symmetric(CONTROL_PADDING as i8, 0))
                    .desired_width(size.x - 2.0 * CONTROL_PADDING)
                    .min_size(size)
                    .vertical_align(Align::Center),
            );
            self.describe(response, egui::WidgetType::TextEdit)
        })
    }

    /// One value out of `options`, each given with its display name. Returns
    /// whether the value changed.
    pub fn choice<T: Copy + PartialEq, S: AsRef<str>>(
        self,
        ui: &mut Ui,
        value: &mut T,
        options: impl IntoIterator<Item = (T, S)>,
    ) -> bool {
        let options: Vec<_> = options.into_iter().collect();
        let before = *value;
        let selected = options
            .iter()
            .find(|(option, _)| *option == before)
            .map_or(self.placeholder, |(_, name)| name.as_ref());
        self.enabled(self.enabled && !options.is_empty())
            .menu(ui, selected, |ui| {
                for (option, name) in &options {
                    if buttons::selectable(ui, *value == *option, name.as_ref()).clicked() {
                        *value = *option;
                    }
                }
            });
        *value != before
    }

    /// A combo box showing `selected` whose menu is built by `contents`.
    pub fn menu(self, ui: &mut Ui, selected: &str, contents: impl FnOnce(&mut Ui)) {
        self.show(ui, |ui| {
            let response = combo(ui, self.title, selected, contents);
            self.describe(response, egui::WidgetType::ComboBox);
        });
    }

    /// A switch that fills the control and names its state. Clicking the
    /// title also flips it.
    pub fn toggle(self, ui: &mut Ui, value: &mut bool) -> bool {
        self.row(ui, Align::Center, |ui, title| {
            let (id, rect) = ui.allocate_space(ui.spacing().interact_size);
            let response = ui
                .interact(rect.union(title), id, Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let changed = response.clicked();
            if changed {
                *value = !*value;
            }
            let on = *value;
            paint_toggle(ui, rect, &response, on);
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Checkbox,
                    response.enabled(),
                    on,
                    self.title,
                )
            });
            self.hint(response);
            changed
        })
    }

    /// A numeric field with caller-supplied formatting and parsing.
    /// The control receives whether its field is currently being edited.
    pub fn number(
        self,
        ui: &mut Ui,
        hint: &str,
        control: impl FnOnce(&mut Ui, bool) -> Response,
    ) -> Response {
        let name = if self.hover.is_empty() {
            self.title
        } else {
            self.hover
        };
        self.row(ui, Align::Max, |ui, _| {
            let editing = ui.memory(|memory| memory.has_focus(ui.next_auto_id()));
            let response = control(ui, editing);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::DragValue, response.enabled(), name)
            });
            self.disabled_hint(response.on_hover_text(format!("{name}\n{hint}")))
        })
    }

    /// A whole number. `unit` follows the number and includes its leading
    /// space where one is wanted.
    pub fn count<N: egui::emath::Numeric>(
        self,
        ui: &mut Ui,
        value: &mut N,
        range: std::ops::RangeInclusive<N>,
        unit: &str,
    ) -> Response {
        self.row(ui, Align::Max, |ui, _| {
            let mut field = egui::DragValue::new(value)
                .range(range)
                .speed(self.step)
                .fixed_decimals(0)
                .clamp_existing_to_range(self.clamp);
            if !unit.is_empty() {
                let unit = RichText::new(unit).text_style(ui.style().drag_value_text_style.clone());
                field = field.suffix(unit);
            }
            let response = ui.add(field);
            self.describe(response, egui::WidgetType::DragValue)
        })
    }

    /// One of a few options, all visible at once.
    pub fn segments<T: Copy + PartialEq>(
        self,
        ui: &mut Ui,
        value: &mut T,
        options: &[(T, &str, &str)],
    ) -> bool {
        self.show(ui, |ui| segments(ui, value, options))
    }

    /// A button that fills the control.
    pub fn button(self, ui: &mut Ui, text: &str) -> Response {
        self.show(ui, |ui| {
            let response = ui.add(
                egui::Button::new(text)
                    .truncate()
                    .min_size(ui.spacing().interact_size),
            );
            self.hint(response)
        })
    }

    /// A computed value that cannot be edited. It has no frame, ends where the
    /// content of a control ends, and takes the width the title leaves.
    pub fn value(self, ui: &mut Ui, value: &str, color: Color32) -> Response {
        ui.horizontal(|ui| {
            ui.set_min_height(CONTROL_HEIGHT);
            text(ui, self.title, 12.5, MUTED);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(CONTROL_PADDING);
                let response = ui.add(
                    egui::Label::new(
                        RichText::new(value)
                            .monospace()
                            .size(CONTROL_NUMBER)
                            .color(color),
                    )
                    .wrap()
                    .selectable(true),
                );
                self.hint(response)
            })
            .inner
        })
        .inner
    }
}

/// Draw a multiline editor with the same frame and horizontal inset as a property field.
pub fn multiline(ui: &mut Ui, editor: egui::TextEdit<'_>) -> Response {
    ui.scope(|ui| {
        control_style(ui, vec2(ui.available_width().max(1.0), CONTROL_HEIGHT));
        ui.add(editor.margin(Margin::symmetric(CONTROL_PADDING as i8, 4)))
    })
    .inner
}

fn combo(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    selected: &str,
    contents: impl FnOnce(&mut Ui),
) -> Response {
    egui::ComboBox::from_id_salt(id)
        .width(ui.available_width().max(1.0))
        .truncate()
        .selected_text(selected)
        .show_ui(ui, contents)
        .response
}

/// A combo box without a title that fills the available width. `contents`
/// builds its menu.
pub fn menu_field(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    selected: &str,
    contents: impl FnOnce(&mut Ui),
) -> Response {
    ui.scope(|ui| {
        control_style(ui, vec2(ui.available_width(), CONTROL_HEIGHT));
        combo(ui, id, selected, contents)
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    use egui::{Context, Pos2};

    #[test]
    fn count_suffix_shares_the_digits_baseline() {
        for scale in [1.0, 1.25, 2.0] {
            let ctx = Context::default();
            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(240.0, 80.0))),
                ..Default::default()
            };
            raw.viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let mut bits = 8;
            let mut output = ctx.run_ui(raw, |ui| {
                Property::inspector("Width").count(ui, &mut bits, 1..=64, " bits");
            });
            output.textures_delta.clear();
            assert_eq!(output.pixels_per_point, scale);
            let baseline = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|entry| {
                        let egui::Shape::Text(text) = &entry.shape else {
                            return None;
                        };
                        if text.galley.text() != label {
                            return None;
                        }
                        let row = &text.galley.rows[0];
                        let origin = (text.pos.y * scale).round() / scale;
                        Some(origin + row.pos.y + row.glyphs[0].pos.y)
                    })
                    .unwrap_or_else(|| panic!("missing {label:?} at {scale}"))
            };
            assert!(
                (baseline("8") - baseline(" bits")).abs() < 0.001,
                "at {scale}"
            );
        }
    }

    #[test]
    fn toggle_has_one_keyboard_focus_stop() {
        let ctx = Context::default();
        let mut enabled = true;
        for expected in [None, Some("Enabled"), Some("Next")] {
            let events = expected.map_or_else(Vec::new, |_| {
                [true, false]
                    .into_iter()
                    .map(|pressed| egui::Event::Key {
                        key: egui::Key::Tab,
                        physical_key: Some(egui::Key::Tab),
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    })
                    .collect()
            });
            let mut output = ctx.run_ui(
                egui::RawInput {
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ui| {
                    Property::inspector("Enabled").toggle(ui, &mut enabled);
                    let _ = ui.button("Next");
                },
            );
            output.textures_delta.clear();
            let focus = output
                .platform_output
                .events
                .iter()
                .find_map(|event| match event {
                    egui::output::OutputEvent::FocusGained(info) => info.label.as_deref(),
                    _ => None,
                });
            assert_eq!(focus, expected);
        }
    }
}
