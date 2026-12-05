use super::{
    BORDER, CHANNEL_LABELS, GRAPH, MUTED, SCROLL_ZOOM_PER_POINT, StrokeBatch, channel_color,
    duration, input_name,
};
use crate::{
    capture::{Capture, channel_enabled, channel_indices},
    device::continuous::Preview,
    session::Layout,
};
use eframe::egui::{self, Align2, FontId, Mesh, Rect, Stroke, Ui, pos2};
use std::sync::{Arc, Weak};

const LATEST_SAMPLE_SPAN: f64 = 1_024.0;
const MAX_EXACT_SAMPLE_SPAN: usize = 2_048;

#[derive(Default)]
pub struct LiveDrawing {
    source: Weak<Preview>,
    layout: Option<(Rect, f32, usize, usize)>,
    mesh: Arc<Mesh>,
    view: Option<(f64, f64)>,
}

impl LiveDrawing {
    pub fn fit(&mut self) {
        self.view = None;
    }

    pub fn latest(&mut self) {
        self.view = Some((0.0, LATEST_SAMPLE_SPAN));
    }

    pub fn draw(
        &mut self,
        ui: &Ui,
        bounds: Rect,
        preview: Option<&Arc<Preview>>,
        labels: Option<(&Capture, &Layout)>,
    ) {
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
            pos2(
                bounds.left() + if labels.is_some() { 133.0 } else { 78.0 },
                bounds.top() + 39.0,
            ),
            pos2(bounds.right() - 16.0, bounds.bottom() - 14.0),
        );
        let total = preview.end - preview.first;
        if plot.width() <= 1.0 || total == 0 {
            return;
        }
        let (distance, span) = self.view.unwrap_or((0.0, total as f64));
        let span = span.clamp(1.0, total as f64);
        let mut start = (total as f64 - distance - span).clamp(0.0, total as f64 - span);
        let response = ui.interact(
            plot,
            ui.id().with("live preview scale"),
            egui::Sense::drag(),
        );
        let mut span = span;
        if let Some(position) = response.hover_pos() {
            let anchor = f64::from((position.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
            let zoom = ui.input(|input| {
                f64::from(input.zoom_delta())
                    * (f64::from(input.smooth_scroll_delta.y) * SCROLL_ZOOM_PER_POINT).exp()
            });
            if zoom != 1.0 {
                let next_span = (span / zoom).clamp(1.0, total as f64);
                start += (span - next_span) * anchor;
                span = next_span;
                start = start.clamp(0.0, total as f64 - span);
                self.view = Some((total as f64 - start - span, span));
            }
        }
        let drag = response.drag_motion().x;
        if drag != 0.0 {
            start = (start - f64::from(drag / plot.width()) * span).clamp(0.0, total as f64 - span);
            self.view = Some((total as f64 - start - span, span));
        }
        let first = start as usize;
        let end = ((start + span).ceil() as usize).clamp(first + 1, total);
        painter.text(
            pos2(plot.left(), bounds.top() + 5.0),
            Align2::LEFT_TOP,
            if preview
                .tail
                .as_ref()
                .is_some_and(|tail| exact_samples(tail.len(), total, first, end))
            {
                "Time since recording started · exact samples"
            } else {
                "Time since recording started · summary"
            },
            FontId::proportional(11.0),
            MUTED,
        );
        let divisions = if plot.width() >= 460.0 { 4 } else { 2 };
        let span = end - first;
        for tick in 0..=divisions {
            let sample = preview.first
                + first
                + (span / divisions) * tick
                + (span % divisions) * tick / divisions;
            let x = plot.left() + plot.width() * tick as f32 / divisions as f32;
            let anchor = match tick {
                0 => Align2::LEFT_BOTTOM,
                tick if tick == divisions => Align2::RIGHT_BOTTOM,
                _ => Align2::CENTER_BOTTOM,
            };
            painter.text(
                pos2(x, plot.top() - 7.0),
                anchor,
                duration(sample as f64 / preview.rate as f64),
                FontId::monospace(11.0),
                MUTED,
            );
            painter.vline(x, plot.y_range(), Stroke::new(1.0, BORDER));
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
            if let Some((capture, layout)) = labels
                && channel_enabled(capture.enabled_channels, pin)
            {
                let name = input_name(capture, layout, pin);
                if name != CHANNEL_LABELS[pin] {
                    let left = bounds.left() + 49.0;
                    painter
                        .with_clip_rect(Rect::from_min_max(
                            pos2(left, plot.top()),
                            pos2(plot.left() - 5.0, plot.bottom()),
                        ))
                        .text(
                            pos2(left, y),
                            Align2::LEFT_CENTER,
                            name,
                            FontId::proportional(11.0),
                            MUTED,
                        );
                }
            }
            painter.hline(
                plot.x_range(),
                y + row_height * 0.5,
                Stroke::new(1.0, BORDER),
            );
        }

        let layout = (plot, ui.pixels_per_point(), first, end);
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
                trace(&mut batch, bounds, preview, pin, first, end);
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

fn trace(
    batch: &mut StrokeBatch<'_>,
    bounds: Rect,
    preview: &Preview,
    pin: usize,
    first: usize,
    end: usize,
) {
    let mask = 1 << pin;
    let total = preview.end - preview.first;
    let color = channel_color(pin);
    if let Some(tail) = &preview.tail
        && exact_samples(tail.len(), total, first, end)
    {
        let offset = total - tail.len();
        let levels = tail
            .slice(first - offset..end - offset)
            .iter()
            .map(|sample| {
                (
                    Some(if sample & mask == 0 {
                        Level::Low
                    } else {
                        Level::High
                    }),
                    1,
                )
            });
        trace_levels(batch, bounds, color, end - first, levels);
    } else {
        let mut at = 0;
        let levels = preview.bins.iter().filter_map(|bin| {
            let start = at;
            at += bin.count;
            let count = at.min(end).saturating_sub(start.max(first));
            let level = if bin.always_high & mask != 0 {
                Level::High
            } else if bin.ever_high & mask != 0 {
                Level::Activity
            } else {
                Level::Low
            };
            (count != 0).then_some((Some(level), count))
        });
        trace_levels(batch, bounds, color, end - first, levels);
    }
}

fn exact_samples(tail: usize, total: usize, first: usize, end: usize) -> bool {
    total - first <= tail && end - first <= MAX_EXACT_SAMPLE_SPAN
}

fn trace_levels(
    batch: &mut StrokeBatch<'_>,
    bounds: Rect,
    color: egui::Color32,
    samples: usize,
    levels: impl Iterator<Item = (Option<Level>, usize)>,
) {
    let x = |sample| bounds.left() + (sample as f64 / samples as f64) as f32 * bounds.width();
    let (mut start, mut end, mut previous) = (0, 0, None);
    for (level, count) in levels.chain([(None, 0)]) {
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
