use std::ops::Range;
use std::sync::{Arc, Weak};

use crate::{
    capture::Capture,
    decode::{Event, Protocol},
    session::{Bus, Layout},
    ui::protocol_color,
};
use eframe::egui::{
    self, Align2, Color32, FontId, Mesh, Painter, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use silogic_controls::theme::{LINE as BORDER, MUTED, PANE_RADIUS, TEXT, WARNING};

#[cfg(test)]
mod indexed_profile;
mod live;
pub use live::LiveDrawing;

const NAVIGATION_DEBOUNCE: f64 = 0.3;
const WHEEL_DELTA: f64 = 120.0;
const WHEEL_BASE: f64 = 2.0;
const PHYSICAL_WHEEL_SCALE: f64 = 0.5;
const FINE_WHEEL_SCALE: f64 = 0.1;
pub(crate) const SCROLL_ZOOM_PER_POINT: f64 = 0.003;
const VIEW_HISTORY_CAPACITY: usize = 100;
const CROWDED_EDGE_GAP: f32 = 2.0;
const CROWDED_EDGE_COUNT: usize = 4;
const MAX_OVERVIEW_BINS: usize = 300;
const GRAPH: Color32 = Color32::from_rgb(19, 19, 22);
const LABEL_BG: Color32 = Color32::from_rgb(26, 26, 30);
const CURSOR_BG: Color32 = Color32::from_rgb(37, 37, 41);
const ROW_ALT: Color32 = Color32::from_rgb(23, 23, 27);
const GRID: Color32 = Color32::from_rgb(43, 43, 48);
const TICK: Color32 = Color32::from_rgb(85, 85, 94);
const CHANNEL_LABELS: [&str; 16] = [
    "D0", "D1", "D2", "D3", "D4", "D5", "D6", "D7", "D8", "D9", "D10", "D11", "D12", "D13", "D14",
    "D15",
];
const CURSOR: Color32 = Color32::from_rgb(251, 192, 110);
const PALETTE: [Color32; 16] = [
    Color32::from_rgb(99, 224, 191),
    Color32::from_rgb(116, 203, 252),
    Color32::from_rgb(131, 175, 250),
    Color32::from_rgb(196, 174, 254),
    Color32::from_rgb(238, 167, 210),
    Color32::from_rgb(239, 192, 113),
    Color32::from_rgb(125, 218, 180),
    Color32::from_rgb(165, 188, 207),
    Color32::from_rgb(131, 226, 208),
    Color32::from_rgb(132, 167, 229),
    Color32::from_rgb(185, 210, 255),
    Color32::from_rgb(182, 150, 234),
    Color32::from_rgb(237, 144, 168),
    Color32::from_rgb(245, 162, 106),
    Color32::from_rgb(178, 217, 119),
    Color32::from_rgb(215, 204, 186),
];

pub fn channel_color(pin: usize) -> Color32 {
    PALETTE[pin % PALETTE.len()]
}

pub fn input_name<'a>(capture: &'a Capture, layout: &'a Layout, pin: usize) -> &'a str {
    let alias = &layout.aliases[pin];
    if alias.is_empty() {
        &capture.names[pin]
    } else {
        alias
    }
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct View {
    pub first: f64,
    pub span: f64,
}

impl View {
    pub fn at_rate(self, source: u64, target: u64) -> Self {
        let ratio = target as f64 / source as f64;
        Self {
            first: self.first * ratio,
            span: self.span * ratio,
        }
    }
}

pub struct Navigation {
    pub view: View,
    previous: Vec<View>,
    next: Vec<View>,
    last_gesture: Option<f64>,
    total: usize,
    drag: Option<(f32, f64, bool)>,
    pub row_offset: f32,
    drawing: TraceDrawing,
    pub measuring: bool,
    pub measurement_pin: Option<usize>,
    pub a: Option<usize>,
    pub b: Option<usize>,
    pub zero_at_trigger: bool,
    pub reveal_packet: bool,
    pub search_hit: Option<usize>,
    pub search_end: Option<usize>,
    pub layout: Layout,
}

impl Navigation {
    pub fn new(total: usize) -> Self {
        Self {
            view: View {
                first: 0.0,
                span: total as f64,
            },
            previous: Vec::new(),
            next: Vec::new(),
            last_gesture: None,
            total,
            drag: None,
            row_offset: 0.0,
            drawing: TraceDrawing::default(),
            measuring: false,
            measurement_pin: None,
            a: None,
            b: None,
            zero_at_trigger: false,
            reveal_packet: false,
            search_hit: None,
            search_end: None,
            layout: Layout::default(),
        }
    }

    fn bounded(&self, first: f64, span: f64) -> View {
        let total = self.total as f64;
        let span = span.clamp(total.min(8.0), total);
        let first = first.clamp(0.0, (total - span).max(0.0));
        View { first, span }
    }

    pub fn synchronize(&mut self, view: View) {
        self.view = self.bounded(view.first, view.span);
    }

    pub fn set_view(&mut self, view: View) {
        self.change(view.first, view.span, None);
    }

    fn change(&mut self, first: f64, span: f64, gesture_time: Option<f64>) {
        let view = self.bounded(first, span);
        if view == self.view {
            return;
        }
        if gesture_time.is_none() || self.last_gesture.is_none() {
            if self.previous.len() == VIEW_HISTORY_CAPACITY {
                self.previous.remove(0);
            }
            self.previous.push(self.view);
            self.next.clear();
        }
        self.view = view;
        self.last_gesture = gesture_time;
    }

    pub fn tick(&mut self, now: f64) {
        if self.drag.is_none()
            && self
                .last_gesture
                .is_some_and(|time| now - time > NAVIGATION_DEBOUNCE)
        {
            self.last_gesture = None;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.previous.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.next.is_empty()
    }
    pub fn undo(&mut self) {
        if let Some(view) = self.previous.pop() {
            self.next.push(self.view);
            self.view = view;
            self.last_gesture = None;
        }
    }

    pub fn redo(&mut self) {
        if let Some(view) = self.next.pop() {
            self.previous.push(self.view);
            self.view = view;
            self.last_gesture = None;
        }
    }

    pub fn fit(&mut self) {
        self.change(0.0, self.total as f64, None);
    }
    pub fn pan_key(&mut self, fraction: f64) {
        self.change(
            self.view.first + self.view.span * fraction,
            self.view.span,
            None,
        );
    }

    pub fn zoom_center(&mut self, scale: f64) {
        self.zoom(scale, 0.5, None);
    }
    fn zoom(&mut self, scale: f64, anchor: f64, time: Option<f64>) {
        let span = (self.view.span * scale).clamp((self.total as f64).min(8.0), self.total as f64);
        self.change(
            self.view.first + anchor * (self.view.span - span),
            span,
            time,
        );
    }

    pub fn focus(&mut self, start: usize, end: usize) {
        let center = (start as f64 + end as f64) * 0.5;
        if start as f64 >= self.view.first && end as f64 <= self.view.first + self.view.span {
            return;
        }
        let span = self.view.span.max((end - start) as f64 * 3.0);
        self.change(center - span * 0.5, span, None);
    }

    pub fn jump(&mut self, sample: usize, span: f64) {
        let span = span.clamp((self.total as f64).min(8.0), self.total as f64);
        self.change(sample as f64 - span * 0.5, span, None);
    }

    pub fn jump_to_trigger(&mut self, sample: usize) {
        self.jump(sample, self.view.span.min(self.total as f64 / 16.0));
    }

    pub fn marker_range(&self) -> Option<Range<usize>> {
        let (a, b) = self.a.zip(self.b)?;
        (a != b).then_some(a.min(b)..a.max(b))
    }

    pub fn time_origin(&self, capture: &Capture) -> usize {
        if self.zero_at_trigger {
            capture.trigger_sample.unwrap_or(0)
        } else {
            0
        }
    }

    pub fn time_at(&self, capture: &Capture, sample: usize) -> f64 {
        let origin = self.time_origin(capture);
        let seconds = sample.abs_diff(origin) as f64 / capture.rate as f64;
        if sample < origin { -seconds } else { seconds }
    }

    pub fn align_view(&self, capture: &Capture, other: &Self, other_capture: &Capture) -> View {
        let mut view = self.view;
        view.first -= self.time_origin(capture) as f64;
        let mut view = view.at_rate(capture.rate, other_capture.rate);
        view.first += other.time_origin(other_capture) as f64;
        view
    }

    pub fn restore(&mut self, view: View, layout: Layout, markers: [Option<usize>; 2]) {
        if view.first.is_finite() && view.span.is_finite() {
            self.change(view.first, view.span, None);
            self.previous.clear();
        }
        self.layout = layout;
        [self.a, self.b] = markers;
    }

    fn mark(&mut self, pos: usize) {
        match (self.a, self.b) {
            (Some(_), None) => self.b = Some(pos),
            _ => {
                self.a = Some(pos);
                self.b = None;
            }
        }
    }
}

pub struct Annotations<'a> {
    pub events: &'a [Event],
    pub selected: Option<usize>,
    pub longest_event: usize,
    pub visible_protocols: &'a [Protocol],
    pub alignment: Option<&'a AlignedRows>,
}

pub struct AlignedRows {
    pins: [u8; 16],
    pin_count: usize,
    protocol_count: usize,
    bus_count: usize,
    bookmarks: bool,
}

impl AlignedRows {
    pub fn new(primary: (&Capture, &Layout, usize), reference: (&Capture, &Layout, usize)) -> Self {
        let mut pins = [u8::MAX; 16];
        let mut count = 0;
        let mut included = 0_u16;
        for (capture, layout, _) in [primary, reference] {
            for pin in layout.pins(capture.enabled_channels) {
                if included & (1 << pin) == 0 {
                    included |= 1 << pin;
                    pins[count] = pin as u8;
                    count += 1;
                }
            }
        }
        Self {
            pins,
            pin_count: count,
            protocol_count: primary.2.max(reference.2),
            bus_count: primary.1.buses.len().max(reference.1.buses.len()),
            bookmarks: !primary.1.bookmarks.is_empty() || !reference.1.bookmarks.is_empty(),
        }
    }
}

pub fn draw(
    ui: &mut Ui,
    outer: Rect,
    capture: &Arc<Capture>,
    nav: &mut Navigation,
    annotations: Annotations<'_>,
) -> Option<usize> {
    let Annotations {
        events,
        selected,
        longest_event,
        visible_protocols,
        alignment,
    } = annotations;
    let painter = ui.painter();
    let pixels_per_point = ui.pixels_per_point();
    nav.drawing.bind(capture);
    let corners = egui::CornerRadius {
        nw: 0,
        ne: 0,
        sw: PANE_RADIUS - 1,
        se: PANE_RADIUS - 1,
    };
    painter.rect_filled(outer, corners, GRAPH);
    let plot = Rect::from_min_max(
        pos2(outer.left() + 133.0, outer.top() + 47.0),
        pos2(outer.right() - 13.0, outer.bottom() - 8.0),
    );
    let overview = Rect::from_min_max(
        pos2(plot.left(), outer.top() + 8.0),
        pos2(plot.right(), outer.top() + 42.0),
    );
    painter.text(
        pos2(outer.left() + 15.0, overview.center().y - 6.0),
        Align2::LEFT_CENTER,
        "Capture activity",
        FontId::proportional(11.5),
        TEXT,
    );
    painter.text(
        pos2(outer.left() + 15.0, overview.center().y + 7.0),
        Align2::LEFT_CENTER,
        "Click or drag to pan",
        FontId::proportional(10.5),
        MUTED,
    );
    let overview_response =
        ui.interact(overview, ui.id().with("overview"), Sense::click_and_drag());
    let trigger_x = capture.trigger_sample.map(|sample| {
        overview.left() + overview.width() * (sample as f64 / capture.len() as f64) as f32
    });
    let near_trigger = |pos: egui::Pos2| trigger_x.is_some_and(|x| (x - pos.x).abs() <= 5.0);
    if overview_response.hover_pos().is_some_and(near_trigger)
        && let Some(sample) = capture.trigger_sample
    {
        overview_response.clone().on_hover_text(format!(
            "Trigger at {} · click to jump",
            duration(sample as f64 / capture.rate as f64)
        ));
    } else if let Some(pos) = overview_response.hover_pos() {
        let fraction = ((pos.x - overview.left()) / overview.width()).clamp(0.0, 1.0);
        let bins = overview_bins(overview);
        let bin = ((fraction * bins as f32) as usize).min(bins - 1);
        let range = overview_samples(capture.len(), bin, bins);
        overview_response.clone().on_hover_ui(|ui| {
            let mask = capture.overview_activity(range.start, range.end);
            ui.label(duration(nav.time_at(capture, range.start)));
            if mask == 0 {
                ui.label("No transitions in this slice");
            } else {
                let pins = crate::capture::channel_indices(mask)
                    .map(|pin| CHANNEL_LABELS[pin])
                    .collect::<Vec<_>>()
                    .join(", ");
                ui.label(format!("Inputs with transitions · {pins}"));
            }
        });
    }
    let (now, mods, scroll, scale, pinch) = ui.input(|input| {
        let mut scroll = egui::Vec2::ZERO;
        let mut scale = 1.0;
        for event in &input.events {
            if let egui::Event::MouseWheel { unit, delta, .. } = event {
                let points = match unit {
                    egui::MouseWheelUnit::Point => 1.0,
                    egui::MouseWheelUnit::Line => {
                        scale = PHYSICAL_WHEEL_SCALE;
                        40.0
                    }
                    egui::MouseWheelUnit::Page => outer.height(),
                };
                scroll += *delta * points;
            }
        }
        (
            input.time,
            input.modifiers,
            scroll,
            scale,
            input.zoom_delta(),
        )
    });
    if overview_response.clicked()
        && overview_response
            .interact_pointer_pos()
            .is_some_and(near_trigger)
        && let Some(sample) = capture.trigger_sample
    {
        nav.jump_to_trigger(sample);
    } else if (overview_response.dragged() || overview_response.clicked())
        && let Some(pos) = overview_response.interact_pointer_pos()
    {
        let center = ((pos.x - overview.left()) / overview.width()).clamp(0.0, 1.0) as f64
            * nav.total as f64;
        nav.change(
            center - nav.view.span / 2.0,
            nav.view.span,
            overview_response.dragged().then_some(now),
        );
    }
    let bookmarks = alignment.map_or(!nav.layout.bookmarks.is_empty(), |rows| rows.bookmarks);
    let ruler_height = if bookmarks { 52.0 } else { 36.0 };
    let ruler = Rect::from_min_size(plot.min, vec2(plot.width(), ruler_height));
    let trace = Rect::from_min_max(pos2(plot.left(), ruler.bottom()), plot.max);
    let response = ui.interact(trace, ui.id().with("trace"), Sense::click_and_drag());
    let hover_pos = response.hover_pos();
    if response.hovered() {
        ui.ctx().set_cursor_icon(if nav.measuring || mods.shift {
            egui::CursorIcon::Crosshair
        } else {
            egui::CursorIcon::Grab
        });
    }
    if let Some(hover) = hover_pos {
        let fraction = f64::from(((hover.x - plot.left()) / plot.width()).clamp(0.0, 1.0));
        if mods.alt {
            nav.row_offset -= scroll.y;
        } else if scroll.y.abs() > scroll.x.abs() {
            let wheel_scale = if mods.shift { FINE_WHEEL_SCALE } else { 1.0 };
            let exponent =
                (f64::from(-scroll.y) * wheel_scale * scale / WHEEL_DELTA).clamp(-6.0, 6.0);
            nav.zoom(WHEEL_BASE.powf(exponent), fraction, Some(now));
        } else if scroll.x != 0.0 {
            let shift = f64::from(scroll.x / plot.width()) * nav.view.span;
            nav.change(nav.view.first - shift, nav.view.span, Some(now));
        }
        if pinch != 1.0 {
            nav.zoom(1.0 / f64::from(pinch), fraction, Some(now));
        }
    }
    if response.drag_started()
        && let Some(pos) = response.interact_pointer_pos()
    {
        nav.last_gesture = None;
        nav.drag = Some((pos.x - response.drag_delta().x, nav.view.first, mods.shift));
    }
    if let Some((start_x, first, marquee)) = nav.drag {
        if response.dragged() && !marquee && !nav.measuring {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            let offset = f64::from(response.drag_delta().x / plot.width()) * nav.view.span;
            nav.change(first - offset, nav.view.span, Some(now));
        }
        if response.drag_stopped() {
            nav.drag = None;
            if marquee
                && let Some(pos) = response.interact_pointer_pos()
                && (pos.x - start_x).abs() > 6.0
            {
                let to_sample = |x: f32| {
                    nav.view.first
                        + nav.view.span
                            * f64::from(((x - plot.left()) / plot.width()).clamp(0.0, 1.0))
                };
                let a = to_sample(start_x);
                let b = to_sample(pos.x);
                nav.change(a.min(b), (a - b).abs(), None);
            }
        }
    }
    paint_overview(
        painter,
        overview,
        capture,
        nav.view,
        pixels_per_point,
        &mut nav.drawing,
    );
    if let Some(x) = trigger_x {
        painter.vline(x, overview.y_range(), Stroke::new(1.0, WARNING));
    }

    let axis = TimeAxis {
        view: nav.view,
        plot,
        samples: capture.len(),
    };
    let to_x = |sample| axis.x(sample);
    let to_sample = |x| axis.sample(x);

    let protocol_count = if alignment.is_some() && outer.height() < 215.0 {
        0
    } else {
        alignment.map_or(visible_protocols.len(), |rows| rows.protocol_count)
    };
    let band_height = if protocol_count == 0 {
        0.0
    } else {
        19.0 * protocol_count as f32 + 4.0
    };
    let channel_top = trace.top() + band_height;
    let area_height = (trace.bottom() - channel_top).max(12.0);
    let mut pins = [u8::MAX; 16];
    let pin_count = if let Some(alignment) = alignment {
        for (row, &pin) in alignment.pins[..alignment.pin_count].iter().enumerate() {
            if crate::capture::channel_enabled(capture.enabled_channels, usize::from(pin)) {
                pins[row] = pin;
            }
        }
        alignment.pin_count
    } else {
        for (row, pin) in nav.layout.pins(capture.enabled_channels).enumerate() {
            pins[row] = pin as u8;
        }
        capture.channel_count()
    };
    let row_count = pin_count + alignment.map_or(nav.layout.buses.len(), |rows| rows.bus_count);
    let row_height = (area_height / row_count as f32).clamp(34.0, 67.0);
    let limit = (row_height * row_count as f32 - area_height).max(0.0);
    nav.row_offset = nav.row_offset.clamp(0.0, limit);
    if limit > 0.0 {
        let gutter = Rect::from_min_max(
            pos2(outer.right() - 9.0, channel_top),
            pos2(outer.right() - 2.0, trace.bottom()),
        );
        let thumb_height = (gutter.height() * area_height / (area_height + limit)).max(16.0);
        let thumb = Rect::from_min_size(
            pos2(
                gutter.left(),
                gutter.top() + (gutter.height() - thumb_height) * nav.row_offset / limit,
            ),
            vec2(gutter.width(), thumb_height),
        );
        painter.rect_filled(thumb, 3, TICK);
        let control = ui.interact(
            gutter,
            ui.id().with("channel scrollbar"),
            Sense::click_and_drag(),
        );
        if (control.dragged() || control.clicked())
            && let Some(pos) = control.interact_pointer_pos()
        {
            nav.row_offset = ((pos.y - gutter.top() - thumb_height * 0.5)
                / (gutter.height() - thumb_height))
                .clamp(0.0, 1.0)
                * limit;
        }
    }

    painter.rect_filled(
        Rect::from_min_max(
            pos2(outer.left() + 1.0, ruler.top()),
            pos2(plot.left(), trace.bottom()),
        ),
        0,
        LABEL_BG,
    );
    painter.text(
        pos2(outer.left() + 15.0, ruler.center().y - 5.0),
        Align2::LEFT_CENTER,
        "Digital inputs",
        FontId::proportional(11.5),
        TEXT,
    );
    painter.text(
        pos2(outer.left() + 15.0, ruler.center().y + 7.0),
        Align2::LEFT_CENTER,
        "Shading shows activity",
        FontId::proportional(10.5),
        MUTED,
    );
    line(painter, outer.left(), plot.right(), ruler.bottom(), BORDER);
    painter.vline(
        plot.left(),
        ruler.top()..=trace.bottom(),
        Stroke::new(1.0, BORDER),
    );

    let rows_rect = Rect::from_min_max(
        pos2(outer.left() + 1.0, channel_top),
        pos2(plot.right(), trace.bottom()),
    );
    let rows = painter.with_clip_rect(rows_rect);
    let measurement = nav.measurement_pin.and_then(|pin| {
        pins[..pin_count]
            .iter()
            .position(|&p| usize::from(p) == pin)
    });
    for row in 0..row_count {
        let y = channel_top + row as f32 * row_height - nav.row_offset;
        if y + row_height < channel_top || y > trace.bottom() {
            continue;
        }
        if row % 2 == 1 {
            rows.rect_filled(
                Rect::from_min_size(pos2(plot.left(), y), vec2(plot.width(), row_height)),
                0,
                ROW_ALT,
            );
        }
        if measurement == Some(row) {
            rows.rect_filled(
                Rect::from_min_max(pos2(rows_rect.left(), y), pos2(plot.left(), y + row_height)),
                0,
                CURSOR.gamma_multiply(0.12),
            );
            if let (Some(a), Some(b)) = (nav.a, nav.b) {
                let left = to_x(a.min(b) as f64).max(plot.left());
                let right = to_x(a.max(b) as f64).min(plot.right());
                if right > left {
                    rows.rect_filled(
                        Rect::from_min_max(pos2(left, y), pos2(right, y + row_height)),
                        0,
                        CURSOR.gamma_multiply(0.10),
                    );
                }
            }
        }
        line(
            &rows,
            outer.left() + 1.0,
            plot.right(),
            y + row_height,
            BORDER,
        );
    }
    if let Some(event) = selected.and_then(|index| events.get(index)) {
        let left = to_x(event.start as f64).max(plot.left());
        let right = to_x(event.end as f64).min(plot.right());
        if right > left {
            let color = protocol_color(event.protocol);
            rows.rect_filled(
                Rect::from_min_max(pos2(left, channel_top), pos2(right, trace.bottom())),
                0,
                color.gamma_multiply(0.13),
            );
            rows.vline(left, channel_top..=trace.bottom(), Stroke::new(1.2, color));
        }
    }
    let seconds = nav.view.span / capture.rate as f64;
    let origin = nav.time_origin(capture) as f64;
    let first_seconds = (nav.view.first - origin) / capture.rate as f64;
    let step = nice_step(seconds / (plot.width() / 95.0).max(2.0) as f64);
    let ticks = ((seconds / step).ceil() as usize + 2).min(60);
    let first_tick = (first_seconds / step).floor() * step;
    let grid = painter.with_clip_rect(plot);
    let mut next_label_x = ruler.left();
    for i in 0..ticks {
        let stamp = first_tick + step * i as f64;
        let x = to_x(stamp * capture.rate as f64 + origin);
        if x < plot.left() - 0.2 || x > plot.right() {
            continue;
        }
        grid.vline(x, ruler.bottom()..=trace.bottom(), Stroke::new(1.0, GRID));
        grid.vline(
            x,
            (ruler.bottom() - 6.0)..=ruler.bottom(),
            Stroke::new(1.0, TICK),
        );
        let label = grid.layout_no_wrap(
            timestamp(stamp, step, seconds),
            FontId::monospace(11.0),
            MUTED,
        );
        let label_x = (x + 4.0).min(ruler.right() - label.size().x - 4.0);
        if label_x >= next_label_x {
            next_label_x = label_x + label.size().x + 8.0;
            let y = ruler.top() + 3.0;
            grid.galley(pos2(label_x, y), label, MUTED);
        }
    }

    let from = to_sample(plot.left());
    let to = axis.end();
    let traces = rows.with_clip_rect(Rect::from_min_max(
        pos2(plot.left(), channel_top),
        trace.max,
    ));
    nav.drawing.paint_traces(
        &traces,
        capture,
        TraceLayout {
            axis,
            channel_top,
            row_height,
            row_offset: nav.row_offset,
            pixels_per_point,
            pins,
        },
    );
    let labels = rows.with_clip_rect(Rect::from_min_max(
        rows_rect.min,
        pos2(plot.left() - 4.0, rows_rect.bottom()),
    ));
    for (row, &pin) in pins[..pin_count].iter().enumerate() {
        let y = channel_top + row as f32 * row_height - nav.row_offset;
        if y + row_height < channel_top || y > trace.bottom() {
            continue;
        }
        let middle = y + row_height / 2.0;
        if pin == u8::MAX {
            if let Some(rows) = alignment {
                labels.text(
                    pos2(outer.left() + 25.0, middle),
                    Align2::LEFT_CENTER,
                    format!("D{} · absent", rows.pins[row]),
                    FontId::proportional(11.5),
                    MUTED,
                );
            }
            continue;
        }
        let channel = usize::from(pin);
        let name = input_name(capture, &nav.layout, channel);
        let signal = channel_color(channel);
        let label = CHANNEL_LABELS[channel];
        labels.circle_filled(pos2(outer.left() + 15.0, middle), 3.1, signal);
        labels.text(
            pos2(outer.left() + 25.0, middle),
            Align2::LEFT_CENTER,
            label,
            FontId::monospace(11.5),
            TEXT,
        );
        if name != label {
            let display = if name.chars().count() > 12 {
                std::borrow::Cow::Owned(format!("{}…", name.chars().take(11).collect::<String>()))
            } else {
                std::borrow::Cow::Borrowed(name)
            };
            labels.text(
                pos2(outer.left() + 52.0, middle),
                Align2::LEFT_CENTER,
                display,
                FontId::proportional(11.5),
                TEXT,
            );
        }
    }
    for (index, bus) in nav.layout.buses.iter().enumerate() {
        let y = channel_top + (pin_count + index) as f32 * row_height - nav.row_offset;
        if y + row_height >= channel_top && y < trace.bottom() {
            paint_bus(
                &rows,
                capture,
                bus,
                axis,
                outer.left(),
                y + row_height / 2.0,
            );
        }
    }

    let mut chosen = None;
    if band_height > 0.0 {
        line(
            painter,
            outer.left() + 1.0,
            plot.right(),
            channel_top,
            BORDER,
        );
        let start = events.partition_point(|e| e.start < from.saturating_sub(longest_event));
        let end = events.partition_point(|e| e.start < to);
        let stride = (end - start)
            .div_ceil((plot.width() as usize).max(1) * 3)
            .max(1);
        for (i, p) in visible_protocols.iter().enumerate() {
            let y = trace.top() + 3.0 + i as f32 * 19.0;
            painter.text(
                pos2(outer.left() + 15.0, y + 8.0),
                Align2::LEFT_CENTER,
                format!("{} · hex", p.name()),
                FontId::monospace(10.5),
                protocol_color(*p),
            );
        }
        let bubbles = painter.with_clip_rect(Rect::from_min_max(
            trace.min,
            pos2(trace.right(), channel_top),
        ));
        let mut hovered = None;
        for index in (start..end).step_by(stride) {
            let event = &events[index];
            if event.end < from {
                continue;
            }
            let Some(row) = visible_protocols.iter().position(|p| *p == event.protocol) else {
                continue;
            };
            let y = trace.top() + 3.0 + row as f32 * 19.0;
            let x = to_x(event.start as f64).max(plot.left());
            let x_end = to_x(event.end as f64).min(plot.right()).max(x + 2.0);
            let rect = Rect::from_min_max(pos2(x, y), pos2(x_end, y + 15.0));
            if hover_pos.is_some_and(|pos| rect.contains(pos)) {
                hovered = Some(event);
            }
            let color = if event.warning {
                CURSOR
            } else {
                protocol_color(event.protocol)
            };
            let hot = response.clicked()
                && response
                    .interact_pointer_pos()
                    .is_some_and(|pos| rect.expand(1.0).contains(pos));
            if hot && !nav.measuring {
                chosen = Some(index);
            }
            let fill = if selected == Some(index) {
                color.gamma_multiply(0.65)
            } else {
                color.gamma_multiply(0.23)
            };
            let fits = |text: &str| rect.width() > text.chars().count() as f32 * 5.5 + 3.0;
            let text = if fits(&event.value) {
                Some(event.value.as_str())
            } else {
                event.value.strip_prefix("0x").filter(|text| fits(text))
            };
            if text.is_some() || selected == Some(index) {
                bubbles.rect_filled(rect, 3, fill);
                bubbles.rect_stroke(
                    rect,
                    3,
                    Stroke::new(1.0, color.gamma_multiply(0.48)),
                    StrokeKind::Inside,
                );
                if let Some(text) = text {
                    bubbles.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        text,
                        FontId::monospace(9.0),
                        if selected == Some(index) { TEXT } else { color },
                    );
                }
            } else {
                let compact = rect.shrink2(vec2(0.0, 5.0));
                bubbles.rect_filled(compact, 1, color.gamma_multiply(0.68));
            }
        }
        if let Some(event) = hovered {
            response.clone().on_hover_ui_at_pointer(|ui| {
                ui.label(format!("{} · {}", event.protocol.name(), event.value));
                if !event.detail.is_empty() {
                    ui.label(&event.detail);
                }
            });
        }
    }
    if nav.measuring
        && response.clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let sample = to_sample(pos.x);
        let row = (pos.y - channel_top + nav.row_offset) / row_height;
        let pin = (pos.y >= channel_top)
            .then(|| pins[..pin_count].get(row as usize).copied())
            .flatten()
            .filter(|&pin| pin != u8::MAX)
            .map(usize::from);
        let radius = (6.0 * nav.view.span / f64::from(plot.width())).ceil() as usize;
        let nearest = pin.and_then(|pin| snap_edge(capture, sample, pin, radius));
        nav.mark(nearest.unwrap_or(sample));
    }
    if let Some((start, end)) = nav.search_hit.zip(nav.search_end) {
        let left = to_x(start as f64).max(plot.left());
        let right = to_x(end as f64).min(plot.right());
        if left < right {
            grid.rect_filled(
                Rect::from_min_max(pos2(left, ruler.bottom()), pos2(right, trace.bottom())),
                0,
                PALETTE[1].gamma_multiply(0.16),
            );
        }
    }
    if let Some(sample) = nav.search_hit
        && (nav.view.first..=nav.view.first + nav.view.span).contains(&(sample as f64))
    {
        let x = to_x(sample as f64);
        grid.vline(
            x,
            ruler.top()..=trace.bottom(),
            Stroke::new(1.5, PALETTE[1]),
        );
    }
    let mut last_bookmark: Option<Rect> = None;
    let ruler_response =
        bookmarks.then(|| ui.interact(ruler, ui.id().with("bookmarks"), Sense::hover()));
    for mark in &nav.layout.bookmarks {
        if (nav.view.first..=nav.view.first + nav.view.span).contains(&(mark.sample as f64)) {
            let x = to_x(mark.sample as f64);
            grid.vline(
                x,
                (ruler.top() + 44.0)..=trace.bottom(),
                Stroke::new(1.0, PALETTE[4]),
            );
            let color = PALETTE[4];
            let label = grid.layout_no_wrap(mark.name.clone(), FontId::proportional(11.0), color);
            let size = vec2(label.size().x.min(plot.width() - 14.0) + 8.0, 15.0);
            let left = (x + 3.0)
                .min(plot.right() - size.x - 3.0)
                .max(plot.left() + 3.0);
            let tag = Rect::from_min_size(pos2(left, ruler.top() + 32.0), size);
            if let Some(response) = &ruler_response
                && response
                    .hover_pos()
                    .is_some_and(|pos| tag.contains(pos) || (pos.x - x).abs() < 4.0)
            {
                response.clone().on_hover_text(&mark.name);
            }
            if last_bookmark.is_none_or(|previous| !previous.intersects(tag)) {
                grid.rect_filled(tag, 3, color.gamma_multiply(0.16));
                grid.with_clip_rect(tag.shrink2(vec2(3.0, 0.0))).galley(
                    tag.min + vec2(4.0, 0.0),
                    label,
                    color,
                );
                last_bookmark = Some(tag);
            }
        }
    }
    if let Some(sample) = capture.trigger_sample
        && (nav.view.first..=nav.view.first + nav.view.span).contains(&(sample as f64))
    {
        let x = to_x(sample as f64);
        grid.vline(x, ruler.top()..=trace.bottom(), Stroke::new(1.4, WARNING));
        let (offset, anchor) = if x + 58.0 > plot.right() {
            (-4.0, Align2::RIGHT_TOP)
        } else {
            (4.0, Align2::LEFT_TOP)
        };
        let near_timing_marker = nav
            .a
            .into_iter()
            .chain(nav.b)
            .any(|mark| (to_x(mark as f64) - x).abs() < 60.0);
        let y = ruler.bottom() + if near_timing_marker { 16.0 } else { 3.0 };
        grid.text(
            pos2(x + offset, y),
            anchor,
            "Trigger",
            FontId::proportional(11.0),
            WARNING,
        );
    }
    if let (Some(a), Some(b)) = (nav.a, nav.b) {
        let (x0, x1) = (to_x(a.min(b) as f64), to_x(a.max(b) as f64));
        grid.rect_filled(
            Rect::from_min_max(pos2(x0, ruler.bottom() - 3.0), pos2(x1, ruler.bottom())),
            0,
            CURSOR.gamma_multiply(0.72),
        );
    }
    for (value, name) in [(nav.a, "A"), (nav.b, "B")] {
        if let Some(sample) = value
            && (nav.view.first..=nav.view.first + nav.view.span).contains(&(sample as f64))
        {
            let x = to_x(sample as f64);
            let badge_x = (x + if name == "A" { -10.0 } else { 10.0 })
                .clamp(plot.left() + 8.0, plot.right() - 8.0);
            let badge = Rect::from_center_size(pos2(badge_x, ruler.top() + 23.0), vec2(15.0, 14.0));
            grid.vline(
                x,
                badge.center().y..=trace.bottom(),
                Stroke::new(1.3, CURSOR),
            );
            grid.rect_filled(badge, 3, CURSOR);
            grid.text(
                badge.center(),
                Align2::CENTER_CENTER,
                name,
                FontId::monospace(11.0),
                GRAPH,
            );
        }
    }
    if let Some((x, _, true)) = nav.drag
        && let Some(pos) = response.interact_pointer_pos()
    {
        let rect = Rect::from_two_pos(pos2(x, ruler.bottom()), pos2(pos.x, trace.bottom()));
        grid.rect_filled(rect, 0, CURSOR.gamma_multiply(0.17));
        grid.rect_stroke(
            rect,
            0,
            Stroke::new(1.0, CURSOR.gamma_multiply(0.7)),
            StrokeKind::Inside,
        );
    } else if let Some(pos) = hover_pos
        && !response.dragged()
    {
        let label = duration(nav.time_at(capture, to_sample(pos.x)));
        let x = pos.x.clamp(plot.left(), plot.right());
        grid.vline(
            x,
            ruler.bottom()..=trace.bottom(),
            Stroke::new(1.0, CURSOR.gamma_multiply(0.65)),
        );
        let box_x = (x + 5.0).min(plot.right() - 83.0);
        let info = Rect::from_min_size(pos2(box_x, trace.bottom() - 22.0), vec2(80.0, 19.0));
        grid.rect_filled(info, 3, CURSOR_BG);
        grid.text(
            info.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::monospace(10.5),
            CURSOR,
        );
    }
    chosen
}

fn paint_bus(painter: &Painter, capture: &Capture, bus: &Bus, axis: TimeAxis, labels: f32, y: f32) {
    let color = PALETTE[5];
    let label_painter = painter.with_clip_rect(Rect::from_min_max(
        pos2(labels, painter.clip_rect().top()),
        pos2(axis.plot.left() - 6.0, painter.clip_rect().bottom()),
    ));
    label_painter.text(
        pos2(labels + 15.0, y),
        Align2::LEFT_CENTER,
        &bus.name,
        FontId::proportional(11.5),
        color,
    );
    let mask = bus.mask();
    let mut at = axis.sample(axis.plot.left());
    let stop = axis.end();
    let painter = painter.with_clip_rect(axis.plot);
    let draw = |range: Range<usize>, value: Option<u16>| {
        let left = axis.x(range.start as f64).max(axis.plot.left());
        let right = axis.x(range.end as f64).min(axis.plot.right());
        let bounds = Rect::from_min_max(pos2(left, y - 9.0), pos2(right, y + 9.0));
        if let Some(value) = value
            && bounds.width() >= 7.0
        {
            painter.rect_stroke(bounds, 2, Stroke::new(1.0, color), StrokeKind::Inside);
            if bounds.width() >= 24.0 {
                let label = bus.value(value);
                if bounds.width() >= 6.5 * label.len() as f32 + 4.0 {
                    painter.text(
                        bounds.center(),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::monospace(10.0),
                        color,
                    );
                }
            }
        } else {
            painter.rect_filled(bounds, 2, color.gamma_multiply(0.18));
        }
    };
    let samples_per_point = axis.view.span / f64::from(axis.plot.width().max(1.0));
    let budget = if samples_per_point > 3.0 {
        0
    } else {
        (axis.plot.width() as usize / 3).clamp(8, 256)
    };
    for _ in 0..budget {
        let next = capture.next_change_before(at, mask, stop).unwrap_or(stop);
        draw(at..next, Some(capture.mask(at) & mask));
        at = next;
        if at >= stop {
            return;
        }
    }
    let stride = (samples_per_point * 3.0).ceil() as usize;
    for (span, level) in bus_columns(capture, at..stop, mask, stride.max(1)) {
        draw(span, level);
    }
}

fn bus_columns(
    capture: &Capture,
    range: Range<usize>,
    mask: u16,
    stride: usize,
) -> impl Iterator<Item = (Range<usize>, Option<u16>)> + '_ {
    let end = range.end;
    let mut columns = range
        .step_by(stride)
        .map(move |start| {
            let stop = start.saturating_add(stride).min(end);
            let (high, activity) = capture.bucket(start, stop);
            (start..stop, (activity & mask == 0).then_some(high & mask))
        })
        .peekable();
    std::iter::from_fn(move || {
        let (mut range, level) = columns.next()?;
        while let Some((next, _)) = columns.next_if(|(_, state)| *state == level) {
            range.end = next.end;
        }
        Some((range, level))
    })
}
fn snap_edge(capture: &Capture, sample: usize, pin: usize, radius: usize) -> Option<usize> {
    let mask = 1 << pin;
    let previous = capture.previous_edge(sample, mask, sample.saturating_sub(radius + 1));
    let next = capture.next_change_before(
        sample,
        mask,
        sample
            .saturating_add(radius)
            .saturating_add(1)
            .min(capture.len()),
    );
    previous
        .into_iter()
        .chain(next)
        .min_by_key(|edge| sample.abs_diff(*edge))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Transition {
    start: f32,
    end: f32,
    high: bool,
}

fn column_transitions(
    buckets: &[(u16, u16)],
    mask: u16,
    bounds: Rect,
    origin: f32,
    column_width: f32,
) -> impl Iterator<Item = Transition> + '_ {
    let mut column = 0;
    let mut high = buckets.first().is_some_and(|&(level, _)| level & mask != 0);
    std::iter::from_fn(move || {
        while let Some(&(level, activity)) = buckets.get(column) {
            let start =
                (origin + column as f32 * column_width).clamp(bounds.left(), bounds.right());
            column += 1;
            if activity & mask != 0 {
                // A changing column has no reliable step position or duty cycle.
                while buckets
                    .get(column)
                    .is_some_and(|&(_, activity)| activity & mask != 0)
                {
                    column += 1;
                }
                if let Some(&(level, _)) = buckets.get(column) {
                    high = level & mask != 0;
                }
                let end = (origin + column as f32 * column_width).min(bounds.right());
                return Some(Transition { start, end, high });
            }
            let next = level & mask != 0;
            if next != high {
                high = next;
                return Some(Transition {
                    start,
                    end: start,
                    high,
                });
            }
        }
        None
    })
}

fn group_transitions(
    edges: impl Iterator<Item = Transition>,
    column_width: f32,
    mut draw: impl FnMut(Transition, bool),
) {
    let mut edges = edges.peekable();
    let band_threshold = column_width * 1.05;
    // A fractional column grid can put equally spaced edges into bins two
    // columns apart. Give those edges a small tolerance at the density cutoff.
    let max_gap = (2.0 * column_width).clamp(CROWDED_EDGE_GAP, CROWDED_EDGE_GAP + 0.25);
    while let Some(first) = edges.next() {
        let mut short_run = [first; CROWDED_EDGE_COUNT];
        let mut last = first;
        let mut count = 1;
        let mut has_band = first.end - first.start > band_threshold;
        while let Some(next) = edges.next_if(|next| {
            // Compare the nearest edge positions, using column centers for unresolved edges.
            let last_mark = last.end - ((last.end - last.start) * 0.5).min(0.5);
            let next_mark = next.start + ((next.end - next.start) * 0.5).min(0.5);
            next_mark - last_mark <= max_gap
        }) {
            last = next;
            has_band |= next.end - next.start > band_threshold;
            if count < short_run.len() {
                short_run[count] = next;
            }
            count += 1;
        }
        if count >= CROWDED_EDGE_COUNT || (count > 1 && has_band) {
            draw(
                Transition {
                    start: first.start,
                    ..last
                },
                true,
            );
        } else {
            for &edge in &short_run[..count] {
                draw(edge, false);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct TimeAxis {
    view: View,
    plot: Rect,
    samples: usize,
}

impl TimeAxis {
    fn x(self, sample: f64) -> f32 {
        self.plot.left() + self.plot.width() * ((sample - self.view.first) / self.view.span) as f32
    }

    fn sample(self, x: f32) -> usize {
        (self.view.first
            + self.view.span
                * f64::from(((x - self.plot.left()) / self.plot.width()).clamp(0.0, 1.0)))
        .round()
        .clamp(0.0, (self.samples - 1) as f64) as usize
    }

    fn end(self) -> usize {
        self.sample(self.plot.right()) + 1
    }

    fn column_grid(self) -> Option<(usize, usize)> {
        let samples_per_point = self.view.span / f64::from(self.plot.width());
        if samples_per_point <= 5.0 {
            return None;
        }
        // Keep bins in capture time so the same edges move with the trace during a pan.
        let lower = 1usize << (samples_per_point as usize).ilog2();
        let stride = if samples_per_point > lower as f64 * std::f64::consts::SQRT_2 {
            lower.saturating_mul(2)
        } else {
            lower
        };
        let first = (self.view.first as usize / stride) * stride;
        Some((first, stride))
    }
}

#[derive(Clone, Copy, PartialEq)]
struct TraceLayout {
    axis: TimeAxis,
    channel_top: f32,
    row_height: f32,
    row_offset: f32,
    pixels_per_point: f32,
    pins: [u8; 16],
}

#[derive(Default)]
struct TraceDrawing {
    capture: Weak<Capture>,
    layout: Option<TraceLayout>,
    overview_layout: Option<(Rect, f32)>,
    traces: Arc<Mesh>,
    overview: Arc<Mesh>,
    columns: Vec<(u16, u16)>,
}

impl TraceDrawing {
    fn bind(&mut self, capture: &Arc<Capture>) {
        if !std::ptr::eq(self.capture.as_ptr(), Arc::as_ptr(capture)) {
            self.capture = Arc::downgrade(capture);
            self.layout = None;
            self.overview_layout = None;
        }
    }

    fn paint_traces(&mut self, painter: &Painter, capture: &Capture, layout: TraceLayout) {
        if self.layout != Some(layout) {
            self.layout = Some(layout);
            let TraceLayout {
                axis,
                channel_top,
                row_height,
                row_offset,
                pixels_per_point,
                pins,
            } = layout;
            let mut batch = StrokeBatch::new(&mut self.traces, pixels_per_point);
            self.columns.clear();
            let first = axis.sample(axis.plot.left());
            let end = axis.end();
            let columns = axis.column_grid().map(|(start, stride)| {
                self.columns.reserve((end - start).div_ceil(stride));
                for sample in (start..end).step_by(stride) {
                    self.columns.push(
                        capture.bucket(sample.max(first), sample.saturating_add(stride).min(end)),
                    );
                }
                let width = (stride as f64 * f64::from(axis.plot.width()) / axis.view.span) as f32;
                (axis.x(start as f64), width)
            });

            for (row, &pin) in pins.iter().enumerate() {
                if pin == u8::MAX {
                    continue;
                }
                let channel = usize::from(pin);
                let y = channel_top + row as f32 * row_height - row_offset;
                if y + row_height < channel_top || y > axis.plot.bottom() {
                    continue;
                }
                let height = (row_height * 0.42).clamp(13.0, 22.0);
                let high = y + (row_height - height) * 0.5;
                let bounds = Rect::from_min_max(
                    pos2(axis.plot.left(), high),
                    pos2(axis.plot.right(), high + height),
                );
                let color = channel_color(channel);
                let mask = 1 << channel;
                if let Some((origin, column_width)) = columns {
                    let initial = self
                        .columns
                        .first()
                        .is_some_and(|&(level, _)| level & mask != 0);
                    batch.trace(
                        bounds,
                        color,
                        1.15,
                        initial,
                        column_width,
                        column_transitions(&self.columns, mask, bounds, origin, column_width),
                    );
                } else {
                    let mut at = first;
                    let initial = capture.bit(at, channel);
                    let mut high = initial;
                    let edges = std::iter::from_fn(|| {
                        at = capture.next_change_before(at, mask, end)?;
                        high = !high;
                        let x = axis.x(at as f64).min(axis.plot.right());
                        Some(Transition {
                            start: x,
                            end: x,
                            high,
                        })
                    });
                    batch.trace(bounds, color, 1.45, initial, 1.0, edges);
                }
            }
        }
        painter.add(egui::Shape::Mesh(self.traces.clone()));
    }

    fn paint_overview_marks(
        &mut self,
        painter: &Painter,
        rect: Rect,
        capture: &Capture,
        pixels_per_point: f32,
    ) {
        if self.overview_layout != Some((rect, pixels_per_point)) {
            self.overview_layout = Some((rect, pixels_per_point));
            let mut batch = StrokeBatch::new(&mut self.overview, pixels_per_point);
            let blocks = overview_bins(rect);
            let step = rect.width() / blocks as f32;
            let row_height = (rect.height() - 6.0) / capture.channel_count().max(1) as f32;
            let width = batch.painted_width((row_height * 0.64).min(4.0));
            let mut activity = [0; MAX_OVERVIEW_BINS];
            for (block, mask) in activity[..blocks].iter_mut().enumerate() {
                let samples = overview_samples(capture.len(), block, blocks);
                *mask = capture.overview_activity(samples.start, samples.end);
            }
            for (row, pin) in crate::capture::channel_indices(capture.enabled_channels).enumerate()
            {
                let y = rect.top() + 3.0 + (row as f32 + 0.5) * row_height;
                let color = channel_color(pin).gamma_multiply(0.72);
                let mut start = None;
                for (block, mask) in activity[..blocks].iter().copied().chain([0]).enumerate() {
                    if mask & (1 << pin) != 0 {
                        start.get_or_insert(block);
                    } else if let Some(first) = start.take() {
                        batch.horizontal(
                            rect.left() + first as f32 * step,
                            rect.left() + block as f32 * step,
                            y,
                            width,
                            color,
                        );
                    }
                }
            }
        }
        painter.add(egui::Shape::Mesh(self.overview.clone()));
    }
}

/// Batch the waveform into quads, with horizontal edge coverage where it moves.
struct StrokeBatch<'a> {
    mesh: &'a mut Mesh,
    pixels_per_point: f32,
}

impl<'a> StrokeBatch<'a> {
    fn new(mesh: &'a mut Arc<Mesh>, pixels_per_point: f32) -> Self {
        let mesh = Arc::make_mut(mesh);
        mesh.vertices.clear();
        mesh.indices.clear();
        Self {
            mesh,
            pixels_per_point,
        }
    }

    fn snap(&self, position: f32) -> f32 {
        (position * self.pixels_per_point).round() / self.pixels_per_point
    }

    fn painted_width(&self, width: f32) -> f32 {
        (width * self.pixels_per_point).round().max(1.0) / self.pixels_per_point
    }

    fn horizontal(&mut self, start: f32, end: f32, y: f32, width: f32, color: Color32) {
        let (start, end) = (self.snap(start), self.snap(end));
        if start < end {
            let top = self.snap(y - width * 0.5);
            self.mesh.add_colored_rect(
                Rect::from_min_max(pos2(start, top), pos2(end, top + width)),
                color,
            );
        }
    }

    fn vertical(&mut self, x: f32, top: f32, bottom: f32, width: f32, color: Color32) {
        let width = self.painted_width(width);
        let left = self.snap(x - width * 0.5);
        self.mesh.add_colored_rect(
            Rect::from_min_max(
                pos2(left, self.snap(top)),
                pos2(left + width, self.snap(bottom)),
            ),
            color,
        );
    }

    fn subpixel_rect(&mut self, rect: Rect, color: Color32) {
        let fringe = 0.5 / self.pixels_per_point;
        let right = rect.right().max(rect.left() + 2.0 * fringe);
        let first = self.mesh.vertices.len() as u32;
        for (x, tint) in [
            (rect.left() - fringe, Color32::TRANSPARENT),
            (rect.left() + fringe, color),
            (right - fringe, color),
            (right + fringe, Color32::TRANSPARENT),
        ] {
            self.mesh.colored_vertex(pos2(x, rect.top()), tint);
            self.mesh.colored_vertex(pos2(x, rect.bottom()), tint);
        }
        for start in (first..first + 6).step_by(2) {
            self.mesh.add_triangle(start, start + 1, start + 2);
            self.mesh.add_triangle(start + 1, start + 2, start + 3);
        }
    }

    fn trace(
        &mut self,
        bounds: Rect,
        color: Color32,
        width: f32,
        initial_high: bool,
        column_width: f32,
        edges: impl Iterator<Item = Transition>,
    ) {
        let width = self.painted_width(width);
        let y_for = |high| if high { bounds.top() } else { bounds.bottom() };
        let mut y = y_for(initial_high);
        let mut left = bounds.left();
        group_transitions(edges, column_width, |edge, crowded| {
            let next = y_for(edge.high);
            if crowded || edge.end - edge.start > column_width * 1.05 {
                self.horizontal(left, edge.start, y, width, color);
                self.subpixel_rect(
                    Rect::from_min_max(
                        pos2(edge.start, self.snap(bounds.top())),
                        pos2(edge.end, self.snap(bounds.bottom())),
                    ),
                    color.gamma_multiply(0.24),
                );
                left = edge.end;
            } else {
                let x = (edge.start + edge.end) * 0.5;
                if next != y {
                    self.horizontal(left, x, y, width, color);
                    self.subpixel_rect(
                        Rect::from_min_max(
                            pos2(x - width * 0.5, self.snap(bounds.top() - width * 0.5)),
                            pos2(x + width * 0.5, self.snap(bounds.bottom() + width * 0.5)),
                        ),
                        color,
                    );
                    left = x;
                } else if edge.end > edge.start {
                    // Keep isolated pulses that are narrower than one column visible.
                    let half = self.painted_width(1.0) * 0.5;
                    self.subpixel_rect(
                        Rect::from_min_max(
                            pos2(x - half, self.snap(bounds.top())),
                            pos2(x + half, self.snap(bounds.bottom())),
                        ),
                        color.gamma_multiply(0.63),
                    );
                }
            }
            y = next;
        });
        self.horizontal(left, bounds.right(), y, width, color);
    }
}

fn overview_bins(rect: Rect) -> usize {
    (rect.width() / 3.0).clamp(10.0, MAX_OVERVIEW_BINS as f32) as usize
}

fn overview_samples(total: usize, bin: usize, bins: usize) -> Range<usize> {
    let sample = |index| (total as u128 * index as u128 / bins as u128) as usize;
    sample(bin)..sample(bin + 1).saturating_add(1).min(total)
}

fn paint_overview(
    painter: &Painter,
    rect: Rect,
    capture: &Capture,
    view: View,
    pixels_per_point: f32,
    drawing: &mut TraceDrawing,
) {
    painter.rect_filled(rect, 4, LABEL_BG);
    drawing.paint_overview_marks(painter, rect, capture, pixels_per_point);
    let total = capture.len();
    let start = rect.left() + rect.width() * (view.first / total as f64) as f32;
    let end = rect.left() + rect.width() * ((view.first + view.span) / total as f64) as f32;
    let lens = Rect::from_min_max(
        pos2(start, rect.top()),
        pos2(end.max(start + 3.0).min(rect.right()), rect.bottom()),
    );
    painter.rect_filled(lens, 3, PALETTE[0].gamma_multiply(0.09));
    painter.rect_stroke(
        lens,
        3,
        Stroke::new(1.0, PALETTE[0].gamma_multiply(0.66)),
        StrokeKind::Inside,
    );
    for x in [lens.left() + 2.0, lens.right() - 2.0] {
        painter.vline(
            x,
            (lens.center().y - 5.0)..=(lens.center().y + 5.0),
            Stroke::new(1.0, PALETTE[0]),
        );
    }
}

fn line(painter: &Painter, min: f32, max: f32, y: f32, color: Color32) {
    painter.hline(min..=max, y, Stroke::new(1.0, color));
}
fn nice_step(value: f64) -> f64 {
    let exp = 10_f64.powf(value.log10().floor());
    let n = value / exp;
    exp * if n <= 1.0 {
        1.0
    } else if n <= 2.0 {
        2.0
    } else if n <= 5.0 {
        5.0
    } else {
        10.0
    }
}
fn timestamp(value: f64, step: f64, span: f64) -> String {
    let (scale, unit) = time_unit(span);
    let digits = (-(step * scale).log10().floor()).clamp(0.0, 4.0) as usize;
    format!("{:.*} {unit}", digits, value * scale)
}
fn time_unit(seconds: f64) -> (f64, &'static str) {
    let seconds = seconds.abs();
    if seconds >= 1.0 {
        (1.0, "s")
    } else if seconds >= 0.001 {
        (1000.0, "ms")
    } else if seconds >= 0.000001 {
        (1_000_000.0, "µs")
    } else {
        (1_000_000_000.0, "ns")
    }
}
pub fn duration(seconds: f64) -> String {
    if seconds == 0.0 {
        return "0.000 ms".into();
    }
    let (scale, unit) = time_unit(seconds);
    format!("{:.3} {unit}", seconds * scale)
}
pub fn rate(hz: u64) -> String {
    if hz >= 1_000_000 {
        format!("{} MHz", hz as f64 / 1e6)
    } else if hz >= 1000 {
        format!("{} kHz", hz as f64 / 1000.0)
    } else {
        format!("{hz} Hz")
    }
}

pub fn sample_rate(samples_per_second: u64) -> String {
    if samples_per_second >= 1_000_000 {
        format!("{} MS/s", samples_per_second as f64 / 1e6)
    } else if samples_per_second >= 1_000 {
        format!("{} kS/s", samples_per_second as f64 / 1e3)
    } else {
        format!("{samples_per_second} S/s")
    }
}
pub fn grouped(value: impl std::fmt::Display) -> String {
    let text = value.to_string();
    let mut out = String::new();
    for (i, digit) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_edges_move_with_fractional_pans() {
        let bounds = Rect::from_min_size(pos2(0.0, 0.0), vec2(32.0, 15.0));
        let trace = |first| {
            let axis = TimeAxis {
                view: View { first, span: 256.0 },
                plot: bounds,
                samples: 1024,
            };
            let (start, stride) = axis.column_grid().unwrap();
            assert_eq!((start, stride), (0, 8));
            let width = axis.x(stride as f64) - axis.x(0.0);
            let buckets = [(0, 0), (0, 0), (1, 0), (1, 0)];
            let mut mesh = Arc::new(Mesh::default());
            StrokeBatch::new(&mut mesh, 2.0).trace(
                bounds,
                Color32::WHITE,
                1.0,
                false,
                width,
                column_transitions(&buckets, 1, bounds, axis.x(start as f64), width),
            );
            // The first four vertices belong to the low plateau. The next one
            // is the leading edge of the transition's antialiasing fringe.
            mesh.vertices[4].pos.x
        };
        assert!((trace(0.0) - trace(0.8) - 0.10).abs() < 0.001);
    }

    #[test]
    fn cached_strokes_follow_pan_and_changes_of_capture() {
        let make_capture = |samples: Vec<u16>| {
            Arc::new(Capture::new(
                "Input".into(),
                1_000_000,
                vec!["D0".into()],
                samples,
            ))
        };
        let capture = make_capture((0..256).map(|index| u16::from(index >= 64)).collect());
        let low = make_capture(vec![0; capture.len()]);
        let ctx = egui::Context::default();
        let plot = Rect::from_min_max(pos2(10.0, 10.0), pos2(170.0, 90.0));
        let input = egui::RawInput {
            screen_rect: Some(plot.expand(10.0)),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let mut drawing = TraceDrawing::default();
            let mut pins = [u8::MAX; 16];
            pins[0] = 0;
            let mut layout = TraceLayout {
                axis: TimeAxis {
                    view: View {
                        first: 0.0,
                        span: 128.0,
                    },
                    plot,
                    samples: capture.len(),
                },
                channel_top: plot.top(),
                row_height: 40.0,
                row_offset: 0.0,
                pixels_per_point: 2.0,
                pins,
            };
            drawing.bind(&capture);
            drawing.paint_traces(ui.painter(), &capture, layout);
            let crosses_edge = drawing.traces.clone();
            drawing.paint_traces(ui.painter(), &capture, layout);
            assert!(Arc::ptr_eq(&crosses_edge, &drawing.traces));

            layout.axis.view.first = 128.0;
            drawing.paint_traces(ui.painter(), &capture, layout);
            let high_bounds = drawing.traces.calc_bounds();
            assert_eq!(drawing.traces.vertices.len(), 4);

            drawing.bind(&low);
            drawing.paint_traces(ui.painter(), &low, layout);
            assert_ne!(drawing.traces.calc_bounds(), high_bounds);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn comparison_rows_preserve_primary_order_and_add_reference_only_pins() {
        let mut primary = Capture::new(
            "Primary".into(),
            12_000_000,
            (0..8).map(|pin| format!("D{pin}")).collect(),
            vec![0; 100],
        );
        let mut reference = Capture::new(
            "Reference".into(),
            6_000_000,
            (0..8).map(|pin| format!("D{pin}")).collect(),
            vec![0; 50],
        );
        primary.retain_channels(0b1101).unwrap();
        reference.retain_channels(0b1100_1000).unwrap();
        let primary_layout = Layout {
            order: vec![3, 2, 0],
            ..Default::default()
        };
        let reference_layout = Layout::default();
        let rows = AlignedRows::new(
            (&primary, &primary_layout, 2),
            (&reference, &reference_layout, 1),
        );
        assert_eq!(&rows.pins[..rows.pin_count], &[3, 2, 0, 6, 7]);
        assert_eq!(rows.protocol_count, 2);
    }

    #[test]
    fn crowded_clock_columns_group_without_hiding_nearby_data_pulses() {
        let samples = (0..256)
            .map(|index| {
                let clock = (16..112).contains(&index) && (index - 16) / 12 % 2 == 0;
                let data = (37..39).contains(&index) || (108..144).contains(&index);
                u16::from(clock) | (u16::from(data) << 1)
            })
            .collect::<Vec<_>>();
        let capture = Capture::new(
            "Clock and data".into(),
            1_000_000,
            vec!["Clock".into(), "Data".into()],
            samples,
        );
        let bounds = Rect::from_min_max(pos2(0.0, 0.0), pos2(32.0, 15.0));
        let buckets = (0..32)
            .map(|column| capture.bucket(column * 8, (column + 1) * 8))
            .collect::<Vec<_>>();
        let group = |mask| {
            let mut visible = Vec::new();
            group_transitions(
                column_transitions(&buckets, mask, bounds, bounds.left(), 1.0),
                1.0,
                |edge, crowded| visible.push((edge, crowded)),
            );
            visible
        };
        let clock = group(1);
        assert_eq!(
            clock,
            vec![(
                Transition {
                    start: 2.0,
                    end: 13.0,
                    high: false
                },
                true
            )]
        );
        let data = group(2);
        assert_eq!(
            data,
            vec![
                (
                    Transition {
                        start: 4.0,
                        end: 5.0,
                        high: false
                    },
                    false
                ),
                (
                    Transition {
                        start: 13.0,
                        end: 14.0,
                        high: true
                    },
                    false
                ),
                (
                    Transition {
                        start: 18.0,
                        end: 18.0,
                        high: false
                    },
                    false
                ),
            ]
        );
    }

    #[test]
    fn zooming_in_reveals_individual_edges_inside_a_crowded_run() {
        let groups = |scale| {
            let mut visible = Vec::new();
            let edges = (0..6).map(|index| {
                let x = index as f32 * scale;
                Transition {
                    start: x,
                    end: x,
                    high: index % 2 == 0,
                }
            });
            group_transitions(edges, 1.0, |edge, crowded| visible.push((edge, crowded)));
            visible
        };
        assert_eq!(
            groups(1.5),
            vec![(
                Transition {
                    start: 0.0,
                    end: 7.5,
                    high: false
                },
                true
            )]
        );
        let spread_out = groups(3.0);
        assert_eq!(spread_out.len(), 6);
        assert!(spread_out.iter().all(|&(_, crowded)| !crowded));
    }

    #[test]
    fn wheel_zoom_keeps_anchor_and_coalesces_history() {
        let mut n = Navigation::new(48000);
        n.zoom(0.5, 0.75, Some(1.0));
        n.zoom(0.5, 0.75, Some(1.1));
        assert_eq!(n.view.first + 0.75 * n.view.span, 36000.0);
        n.undo();
        assert_eq!(n.view.span, 48000.0);
        n.redo();
        assert_eq!(n.view.span, 12000.0);
        n.tick(2.0);
        n.pan_key(-0.15);
        n.undo();
        assert_eq!(n.view.first, 27000.0);
    }

    #[test]
    fn trigger_jump_zooms_and_keeps_start_and_exclusive_end_visible() {
        let mut nav = Navigation::new(1600);
        nav.jump_to_trigger(700);
        assert_eq!((nav.view.first, nav.view.span), (650.0, 100.0));
        nav.jump_to_trigger(0);
        assert_eq!((nav.view.first, nav.view.span), (0.0, 100.0));
        nav.jump_to_trigger(1600);
        assert_eq!((nav.view.first, nav.view.span), (1500.0, 100.0));
        nav.undo();
        assert_eq!(nav.view.first, 0.0);
    }

    #[test]
    fn trigger_relative_time_uses_signed_distances_including_the_exclusive_end() {
        let mut capture = Capture::new(
            "Trigger".into(),
            1_000_000,
            vec!["D0".into()],
            vec![0; 2000],
        );
        capture.trigger_sample = Some(1000);
        let mut nav = Navigation::new(capture.len());
        assert_eq!(duration(nav.time_at(&capture, 1000)), "1.000 ms");
        nav.zero_at_trigger = true;
        assert_eq!(duration(nav.time_at(&capture, 0)), "-1.000 ms");
        assert_eq!(nav.time_at(&capture, 1000), 0.0);
        assert_eq!(duration(nav.time_at(&capture, capture.len())), "1.000 ms");
        capture.trigger_sample = Some(capture.len());
        assert_eq!(nav.time_at(&capture, 1999), -0.000001);
        assert_eq!(nav.time_at(&capture, capture.len()), 0.0);
    }

    #[test]
    fn narrow_waveform_keeps_endpoint_ticks_inside_the_ruler() {
        let ctx = egui::Context::default();
        let bounds = Rect::from_min_size(egui::Pos2::ZERO, vec2(545.0, 390.0));
        let capture = crate::capture::demo();
        let mut nav = Navigation::new(capture.len());
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ui| {
                draw(
                    ui,
                    bounds,
                    &capture,
                    &mut nav,
                    Annotations {
                        events: &[],
                        selected: None,
                        longest_event: 0,
                        visible_protocols: &[],
                        alignment: None,
                    },
                );
            },
        );
        output.textures_delta.clear();
        for label in ["0 ms", "4 ms"] {
            assert!(
                output.shapes.iter().any(|item| {
                    matches!(&item.shape, egui::Shape::Text(text)
                    if text.galley.text() == label
                    && item.clip_rect.contains(text.pos)
                    && item.clip_rect.contains(text.pos + text.galley.size()))
                }),
                "missing intact {label} ruler label"
            );
        }
    }

    #[test]
    fn clicking_the_overview_trigger_jumps_from_fit_view() {
        let mut capture = Capture::new(
            "Trigger".into(),
            10_000_000,
            vec!["D0".into()],
            vec![0; 1600],
        );
        capture.trigger_sample = Some(800);
        let capture = Arc::new(capture);
        let mut nav = Navigation::new(capture.len());
        let ctx = egui::Context::default();
        let bounds = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 400.0));
        let cursor = pos2((133.0 + 787.0) * 0.5, 25.0);
        for events in [
            vec![egui::Event::PointerMoved(cursor)],
            vec![egui::Event::PointerButton {
                pos: cursor,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerButton {
                pos: cursor,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(bounds),
                    events,
                    ..Default::default()
                },
                |ui| {
                    draw(
                        ui,
                        bounds,
                        &capture,
                        &mut nav,
                        Annotations {
                            events: &[],
                            selected: None,
                            longest_event: 0,
                            visible_protocols: &[],
                            alignment: None,
                        },
                    );
                },
            );
            output.textures_delta.clear();
        }
        assert_eq!((nav.view.first, nav.view.span), (750.0, 100.0));
    }

    #[test]
    fn dense_bus_columns_preserve_quiet_values_after_a_burst() {
        let values = (0..256)
            .map(|sample| {
                if sample < 64 {
                    (sample & 3) as u16
                } else if sample < 192 {
                    2
                } else {
                    1
                }
            })
            .collect::<Vec<_>>();
        let capture = Capture::new(
            "Bus".into(),
            10_000_000,
            vec!["D0".into(), "D1".into()],
            values,
        );
        assert_eq!(
            bus_columns(&capture, 0..256, 3, 32).collect::<Vec<_>>(),
            [(0..64, None), (64..192, Some(2)), (192..256, Some(1))]
        );
    }

    #[test]
    fn linked_views_match_elapsed_time_at_different_sample_rates() {
        let mut main = Navigation::new(1600);
        main.set_view(View {
            first: 550.0,
            span: 500.0,
        });
        let mut reference = Navigation::new(3200);
        reference.synchronize(main.view.at_rate(50_000_000, 100_000_000));
        assert_eq!(
            (reference.view.first, reference.view.span),
            (1100.0, 1000.0)
        );
        assert!(!reference.can_undo());
        reference.pan_key(0.1);
        main.set_view(reference.view.at_rate(100_000_000, 50_000_000));
        assert_eq!((main.view.first, main.view.span), (600.0, 500.0));
        main.undo();
        assert_eq!(main.view.first, 550.0);
    }
}
