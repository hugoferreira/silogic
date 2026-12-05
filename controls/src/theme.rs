//! Dark surfaces, state colors, and defaults shared by the controls.

use egui::{self, Color32, Context, Stroke, vec2};
use logicraft_ui::theme as shared;

pub const BACKGROUND: Color32 = shared::BG;
pub const SURFACE: Color32 = shared::PANEL;
pub const RAISED: Color32 = shared::SURFACE;
pub const HOVER: Color32 = shared::BORDER;
pub const SELECTED: Color32 = shared::MINT_BG;
pub const LINE: Color32 = shared::BORDER;
pub const TEXT: Color32 = shared::TEXT;
pub const MUTED: Color32 = Color32::from_rgb(179, 181, 191);
pub const ACCENT: Color32 = shared::MINT;
pub const ON_ACCENT: Color32 = Color32::from_rgb(13, 36, 32);
pub const ERROR: Color32 = shared::RED;
pub const WARNING: Color32 = shared::ORANGE;
pub const TOOLBAR: Color32 = shared::TOP;
pub const CONTEXT: Color32 = Color32::from_rgb(39, 39, 44);
pub const FOOTER: Color32 = Color32::from_rgb(34, 34, 38);
pub const PANE_RADIUS: u8 = 12;
pub const PANE_GAP: i8 = 8;
pub(crate) const CONTROL_RADIUS: u8 = 6;

pub fn install_dark(ctx: &Context) {
    logicraft_ui::configure(ctx);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        let visuals = &mut style.visuals;
        visuals.weak_text_color = Some(MUTED);
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = SURFACE;
        visuals.window_stroke = Stroke::new(1.0, LINE);
        visuals.faint_bg_color = RAISED;
        visuals.extreme_bg_color = BACKGROUND;
        visuals.text_edit_bg_color = Some(BACKGROUND);
        visuals.code_bg_color = RAISED;
        visuals.hyperlink_color = ACCENT;
        visuals.error_fg_color = ERROR;
        visuals.selection.bg_fill = SELECTED;
        visuals.selection.stroke = Stroke::new(1.0, ACCENT);
        visuals.text_cursor.stroke = Stroke::new(2.0, ACCENT);

        let widgets = &mut visuals.widgets;
        widgets.noninteractive.bg_fill = SURFACE;
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        for (widget, fill, border) in [
            (&mut widgets.inactive, RAISED, LINE),
            (&mut widgets.hovered, HOVER, MUTED),
            (&mut widgets.active, SELECTED, ACCENT),
            (&mut widgets.open, HOVER, LINE),
        ] {
            widget.weak_bg_fill = fill;
            widget.bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0, border);
            widget.fg_stroke.color = TEXT;
            widget.corner_radius = egui::CornerRadius::same(CONTROL_RADIUS);
        }
        style.spacing.item_spacing = vec2(6.0, 3.0);
        style.spacing.button_padding = vec2(9.0, 4.0);
        style.spacing.scroll = egui::style::ScrollStyle {
            foreground_color: true,
            ..egui::style::ScrollStyle::solid()
        };
    });
}
