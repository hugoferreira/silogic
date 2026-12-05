use crate::waveform::SCROLL_ZOOM_PER_POINT;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use silogic_capture::trace::{Trace, Value};
use silogic_controls::theme::{ACCENT, LINE, MUTED, SURFACE, TEXT, WARNING};

const MAX_ANALOG_PLOT_COLUMNS: f32 = 4_096.0;

pub(super) enum Action {
    Back,
    Open,
}

pub(super) struct TraceView {
    trace: Trace,
    first: f64,
    span: f64,
    filter: String,
}

impl TraceView {
    pub(super) fn new(trace: Trace) -> Self {
        Self {
            first: 0.0,
            span: trace.end as f64,
            trace,
            filter: String::new(),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, window_buttons: f32) -> Option<Action> {
        let mut action = None;
        ui.horizontal(|ui| {
            ui.add_space(window_buttons);
            if ui.button("Back to capture").clicked() {
                action = Some(Action::Back);
            }
            if ui.button("Open…").clicked() {
                action = Some(Action::Open);
            }
            ui.label(&self.trace.title);
        });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Fit").clicked() {
                self.first = 0.0;
                self.span = self.trace.end as f64;
            }
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter signals"));
            ui.label("Scroll to zoom · Drag to pan");
        });
        let filter = self.filter.to_lowercase();
        let visible: Vec<_> = self
            .trace
            .lanes
            .iter()
            .enumerate()
            .filter(|(_, lane)| filter.is_empty() || lane.name.to_lowercase().contains(&filter))
            .map(|(index, _)| index)
            .collect();
        let width = ui.available_width();
        let names_width = (width * 0.28).clamp(132.0, 320.0);
        let (ruler, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
        let plot = Rect::from_min_max(pos2(ruler.left() + names_width, ruler.top()), ruler.max);
        if plot.width() < 1.0 {
            return action;
        }
        for i in 0..=4 {
            let fraction = i as f64 / 4.0;
            let anchor = match i {
                0 => Align2::LEFT_CENTER,
                4 => Align2::RIGHT_CENTER,
                _ => Align2::CENTER_CENTER,
            };
            ui.painter().text(
                pos2(
                    plot.left() + plot.width() * fraction as f32,
                    ruler.center().y,
                ),
                anchor,
                self.trace
                    .label_at((self.first + self.span * fraction) as u64),
                FontId::monospace(11.0),
                MUTED,
            );
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, 36.0, visible.len(), |ui, rows| {
                for row in rows {
                    let lane = visible[row];
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                    let plot =
                        Rect::from_min_max(pos2(rect.left() + names_width, rect.top()), rect.max);
                    let response = ui.interact(plot, ui.id().with(lane), Sense::drag());
                    let first = self.first;
                    let span = self.span;
                    if let Some(pointer) = response.hover_pos() {
                        let fraction =
                            f64::from((pointer.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
                        let tick = (first + span * fraction) as u64;
                        let value = text(self.trace.value_at(lane, tick));
                        response
                            .clone()
                            .on_hover_text(format!("{} · {value}", self.trace.label_at(tick)));
                        let zoom = ui.input_mut(|input| {
                            let scroll = std::mem::take(&mut input.smooth_scroll_delta.y);
                            f64::from(input.zoom_delta())
                                * (f64::from(scroll) * SCROLL_ZOOM_PER_POINT).exp()
                        });
                        if zoom != 1.0 {
                            self.span = (span / zoom).clamp(1.0, self.trace.end as f64);
                            self.first = first + (span - self.span) * fraction;
                            ui.ctx().request_repaint();
                        }
                    }
                    self.first -= f64::from(response.drag_motion().x / plot.width()) * self.span;
                    self.first = self.first.clamp(0.0, self.trace.end as f64 - self.span);
                    let name = &self.trace.lanes[lane].name;
                    let painter = ui.painter();
                    painter.rect_filled(plot, 0, SURFACE);
                    painter
                        .with_clip_rect(Rect::from_min_max(
                            rect.min,
                            pos2(plot.left() - 6.0, rect.bottom()),
                        ))
                        .text(
                            pos2(rect.left() + 8.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            name,
                            FontId::monospace(11.0),
                            TEXT,
                        );
                    ui.interact(
                        Rect::from_min_max(rect.min, pos2(plot.left(), rect.bottom())),
                        ui.id().with(("trace label", lane)),
                        Sense::hover(),
                    )
                    .on_hover_text(name);
                    painter.hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, LINE));
                    let painter = painter.with_clip_rect(plot);
                    if self.trace.lanes[lane].real {
                        analog(&painter, &self.trace, lane, plot, first, span);
                    } else {
                        digital(&painter, &self.trace, lane, plot, first, span);
                    }
                }
            });
        action
    }
}

fn text(value: Value<'_>) -> String {
    match value {
        Value::Missing => "—".into(),
        Value::Bit(bit) => bit.to_ascii_uppercase().to_string(),
        Value::Vector(vector) => vector.bit_string().to_ascii_uppercase(),
        Value::Text(text) => text.to_owned(),
        Value::Real(value) => value.to_string(),
        Value::Event => "event".into(),
    }
}

fn digital(painter: &egui::Painter, trace: &Trace, lane: usize, plot: Rect, first: f64, span: f64) {
    let x = |tick: f64| plot.left() + ((tick - first) / span) as f32 * plot.width();
    let end = first + span;
    let mut start = first;
    let mut previous_y: Option<f32> = None;
    while start < end {
        let sample = start as u64;
        let value = trace.value_at(lane, sample);
        let next = trace
            .next_change(lane, sample)
            .map_or(end, |tick| tick as f64)
            .min(end);
        let left = x(start);
        let right = x(next);
        if right - left < 0.8 && next < end {
            painter.vline(
                left,
                plot.y_range(),
                Stroke::new(1.0, ACCENT.gamma_multiply(0.45)),
            );
            let advance = (start + span / f64::from(plot.width())).max(next);
            if advance <= start {
                break;
            }
            start = advance;
            previous_y = None;
            continue;
        }
        let (y, color) = match value {
            Value::Bit('1') => (plot.top() + 8.0, ACCENT),
            Value::Bit('0') => (plot.bottom() - 8.0, ACCENT),
            Value::Bit('x' | 'z') => (plot.center().y, WARNING),
            Value::Missing => (plot.center().y, MUTED),
            _ => (plot.center().y, ACCENT),
        };
        if let Some(previous) = previous_y {
            painter.vline(
                left,
                previous.min(y)..=previous.max(y),
                Stroke::new(1.0, color),
            );
        }
        painter.hline(left..=right, y, Stroke::new(1.2, color));
        if matches!(
            value,
            Value::Vector(_) | Value::Text(_) | Value::Event | Value::Bit('x' | 'z')
        ) && right - left >= 16.0
        {
            let clip = Rect::from_min_max(pos2(left, plot.top()), pos2(right, plot.bottom()));
            painter.with_clip_rect(clip).text(
                pos2(left + 4.0, plot.top() + 1.0),
                Align2::LEFT_TOP,
                text(value),
                FontId::monospace(10.0),
                color,
            );
        }
        previous_y = Some(y);
        if next <= start {
            break;
        }
        start = next;
    }
}

fn analog(painter: &egui::Painter, trace: &Trace, lane: usize, plot: Rect, first: f64, span: f64) {
    let columns = plot.width().ceil().clamp(2.0, MAX_ANALOG_PLOT_COLUMNS) as u32;
    let values: Vec<_> = (0..=columns)
        .map(|column| {
            let tick = first + span * f64::from(column) / f64::from(columns);
            if let Value::Real(value) = trace.value_at(lane, tick as u64)
                && value.is_finite()
            {
                Some(value)
            } else {
                None
            }
        })
        .collect();
    let (low, high) = values
        .iter()
        .flatten()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), &value| {
            (low.min(value), high.max(value))
        });
    if !low.is_finite() {
        return;
    }
    let mut previous: Option<Pos2> = None;
    for (column, value) in values.into_iter().enumerate() {
        let point = value.map(|value| {
            let fraction = if high > low {
                ((value - low) / (high - low)).clamp(0.0, 1.0) as f32
            } else {
                0.5
            };
            pos2(
                plot.left() + plot.width() * column as f32 / columns as f32,
                plot.bottom() - 5.0 - (plot.height() - 10.0) * fraction,
            )
        });
        if let (Some(a), Some(b)) = (previous, point) {
            painter.line_segment([a, b], Stroke::new(1.2, Color32::LIGHT_BLUE));
        }
        previous = point;
    }
}
