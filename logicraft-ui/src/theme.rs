//! Shared palette and text drawing.
use egui::{Align2, Color32, FontId, Painter, Pos2};

macro_rules! palette {
    ($($token:ident, $name:literal, [$red:literal, $green:literal, $blue:literal];)+) => {
        $(pub const $token: Color32 = Color32::from_rgb($red, $green, $blue);)+

        pub const PALETTE: &[(&str, Color32)] = &[$(($name, $token)),+];
    };
}

palette! {
    BG, "Background", [18, 18, 20];
    PANEL, "Panel", [24, 24, 27];
    TOP, "Toolbar", [22, 22, 25];
    SURFACE, "Surface", [32, 32, 36];
    BORDER, "Border", [53, 53, 58];
    TEXT, "Text", [235, 235, 238];
    MUTED, "Muted", [164, 164, 173];
    DIM, "Dim", [117, 117, 128];
    MINT, "Mint", [93, 229, 190];
    MINT_BG, "Selection fill", [29, 52, 48];
    BLUE, "Blue", [107, 153, 221];
    ORANGE, "Warning", [244, 186, 107];
    RED, "Error", [243, 125, 140];
}

pub fn label(p: &Painter, pos: Pos2, align: Align2, text: &str, size: f32, color: Color32) {
    p.text(pos, align, text, FontId::proportional(size), color);
}

pub fn one_line(
    painter: &Painter,
    value: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(value.to_owned(), font, color);
    job.wrap.max_width = width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    painter.layout_job(job)
}
