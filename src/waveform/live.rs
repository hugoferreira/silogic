use super::{BORDER, CHANNEL_LABELS, GRAPH, MUTED, StrokeBatch, channel_color, duration};
use crate::{capture::channel_indices, device::continuous::Preview};
use eframe::egui::{self, Align2, FontId, Mesh, Rect, Stroke, Ui, pos2};
use std::sync::{Arc, Weak};

#[derive(Default)]
pub struct LiveDrawing {
    source: Weak<Preview>,
    layout: Option<(Rect, f32)>,
    mesh: Arc<Mesh>,
}

impl LiveDrawing {
    pub fn draw(&mut self, ui: &Ui, bounds: Rect, preview: Option<&Arc<Preview>>) {
        let painter = ui.painter();
        painter.rect_filled(bounds, 0, GRAPH);
        let Some(preview) = preview else {
            painter.text(
                bounds.center(),
                Align2::CENTER_CENTER,
                "Waiting for waveform data…",
                FontId::proportional(13.0),
                MUTED,
            );
            return;
        };

        let plot = Rect::from_min_max(
            pos2(bounds.left() + 74.0, bounds.top() + 35.0),
            pos2(bounds.right() - 16.0, bounds.bottom() - 14.0),
        );
        for (sample, x, anchor) in [
            (preview.first, plot.left(), Align2::LEFT_BOTTOM),
            (preview.end, plot.right(), Align2::RIGHT_BOTTOM),
        ] {
            painter.text(
                pos2(x, plot.top() - 7.0),
                anchor,
                duration(sample as f64 / preview.rate as f64),
                FontId::monospace(11.0),
                MUTED,
            );
        }
        painter.hline(plot.x_range(), plot.top(), Stroke::new(1.0, BORDER));
        let row_height = (plot.height() / preview.inputs.count_ones() as f32).clamp(8.0, 45.0);
        for (row, pin) in channel_indices(preview.inputs).enumerate() {
            let y = plot.top() + (row as f32 + 0.5) * row_height;
            painter.text(
                pos2(bounds.left() + 16.0, y),
                Align2::LEFT_CENTER,
                CHANNEL_LABELS[pin],
                FontId::monospace(11.0),
                channel_color(pin),
            );
            painter.hline(
                plot.x_range(),
                y + row_height * 0.5,
                Stroke::new(1.0, BORDER),
            );
        }

        let layout = (plot, ui.pixels_per_point());
        if !std::ptr::eq(self.source.as_ptr(), Arc::as_ptr(preview)) || self.layout != Some(layout)
        {
            self.source = Arc::downgrade(preview);
            self.layout = Some(layout);
            let mut batch = StrokeBatch::new(&mut self.mesh, layout.1);
            for (row, pin) in channel_indices(preview.inputs).enumerate() {
                let y = plot.top() + (row as f32 + 0.5) * row_height;
                let bounds = Rect::from_x_y_ranges(
                    plot.x_range(),
                    (y - row_height * 0.23)..=(y + row_height * 0.23),
                );
                trace(&mut batch, bounds, preview, pin);
            }
        }
        painter
            .with_clip_rect(plot)
            .add(egui::Shape::Mesh(self.mesh.clone()));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Low,
    High,
    Activity,
}

fn trace(batch: &mut StrokeBatch<'_>, bounds: Rect, preview: &Preview, pin: usize) {
    let mask = 1 << pin;
    let color = channel_color(pin);
    let samples = (preview.end - preview.first) as f64;
    let x = |sample| bounds.left() + (sample as f64 / samples) as f32 * bounds.width();
    let levels = preview
        .bins
        .iter()
        .map(|bin| {
            let level = if bin.always_high & mask != 0 {
                Level::High
            } else if bin.ever_high & mask != 0 {
                Level::Activity
            } else {
                Level::Low
            };
            (Some(level), bin.count)
        })
        .chain([(None, 0)]);
    let (mut start, mut end, mut previous) = (0, 0, None);
    for (level, count) in levels {
        if level != previous {
            match previous {
                Some(Level::Low) => batch.horizontal(x(start), x(end), bounds.bottom(), 1.2, color),
                Some(Level::High) => batch.horizontal(x(start), x(end), bounds.top(), 1.2, color),
                Some(Level::Activity) => batch.subpixel_rect(
                    Rect::from_min_max(pos2(x(start), bounds.top()), pos2(x(end), bounds.bottom())),
                    color.gamma_multiply(0.34),
                ),
                None => {}
            }
            if matches!(
                (previous, level),
                (Some(Level::High), Some(Level::Low)) | (Some(Level::Low), Some(Level::High))
            ) {
                batch.vertical(x(end), bounds.top(), bounds.bottom(), 1.2, color);
            }
            previous = level;
            start = end;
        }
        end += count;
    }
}
