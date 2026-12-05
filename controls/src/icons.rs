use egui::{Color32, Painter, Rect, Shape, Stroke, vec2};
use logicraft_ui::icons::{Icon as SharedIcon, icon};

/// Small line icons that scale with the widget and work without an icon font.
#[derive(Clone, Copy)]
pub enum Icon {
    Pulse,
    Folder,
    Save,
    Back,
    Forward,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    Device,
    Record,
    Stop,
    ZoomOut,
    ZoomIn,
    Fit,
    Ruler,
    Search,
    Packets,
    Download,
    Add,
    More,
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl Icon {
    pub fn paint(self, painter: &Painter, bounds: Rect, color: Color32) {
        let scale = bounds.width().min(bounds.height()) / 16.0;
        let origin = bounds.center() - vec2(8.0, 8.0) * scale;
        let point = |(x, y): (f32, f32)| origin + vec2(x, y) * scale;
        let stroke = Stroke::new(1.35 * scale, color);
        let path = |points: &[(f32, f32)]| {
            painter.add(Shape::line(
                points.iter().copied().map(point).collect(),
                stroke,
            ));
        };
        let rect = |a, b| Rect::from_min_max(point(a), point(b));
        let line = |a, b| {
            painter.line_segment([point(a), point(b)], stroke);
        };

        let shared = |symbol| icon(painter, bounds.center(), 16.0 * scale, color, symbol);
        match self {
            Self::Search => {
                painter.circle_stroke(point((6.5, 6.5)), 4.25 * scale, stroke);
                line((9.5, 9.5), (14.0, 14.0));
            }
            Self::Pulse => path(&[
                (1.0, 10.5),
                (4.5, 10.5),
                (4.5, 5.5),
                (10.5, 5.5),
                (10.5, 10.5),
                (15.0, 10.5),
            ]),
            Self::Folder => shared(SharedIcon::Open),
            Self::Save => shared(SharedIcon::Save),
            Self::Back => shared(SharedIcon::Undo),
            Self::Forward => shared(SharedIcon::Redo),
            Self::ChevronLeft => path(&[(9.5, 3.5), (5.0, 8.0), (9.5, 12.5)]),
            Self::ChevronRight => shared(SharedIcon::Next),
            Self::ChevronDown => path(&[(4.5, 6.0), (8.0, 9.5), (11.5, 6.0)]),
            Self::Device => shared(SharedIcon::Chip),
            Self::Record => {
                painter.circle_filled(point((8.0, 8.0)), 3.6 * scale, color);
            }
            Self::Stop => {
                painter.rect_filled(rect((4.5, 4.5), (11.5, 11.5)), 1, color);
            }
            Self::ZoomOut | Self::ZoomIn => {
                painter.circle_stroke(point((6.8, 6.8)), 4.15 * scale, stroke);
                line((9.9, 9.9), (13.5, 13.5));
                line((4.9, 6.8), (8.7, 6.8));
                if matches!(self, Self::ZoomIn) {
                    line((6.8, 4.9), (6.8, 8.7));
                }
            }
            Self::Fit => shared(SharedIcon::Fit),
            Self::Ruler => shared(SharedIcon::Ruler),
            Self::Packets => shared(SharedIcon::Table),
            Self::Download => {
                line((8.0, 2.0), (8.0, 10.0));
                path(&[(4.8, 7.0), (8.0, 10.2), (11.2, 7.0)]);
                path(&[(2.5, 10.5), (2.5, 13.5), (13.5, 13.5), (13.5, 10.5)]);
            }
            Self::Add => shared(SharedIcon::Plus),
            Self::More => shared(SharedIcon::More),
            Self::Minimize => shared(SharedIcon::Minus),
            Self::Maximize => {
                painter.rect_stroke(
                    rect((3.5, 3.5), (12.5, 12.5)),
                    1,
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
            Self::Restore => {
                painter.rect_stroke(
                    rect((3.0, 5.0), (11.0, 13.0)),
                    1,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                path(&[(5.5, 3.0), (13.0, 3.0), (13.0, 10.5)]);
            }
            Self::Close => shared(SharedIcon::Close),
        }
    }
}
