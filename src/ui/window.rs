use eframe::egui::{PointerButton, Rect, Sense, Ui, ViewportCommand, pos2};

pub(super) fn native_button_width(_context: &eframe::CreationContext<'_>) -> f32 {
    #[cfg(target_os = "macos")]
    {
        use winit::raw_window_handle::HasWindowHandle;
        _context
            .window_handle()
            .ok()
            .and_then(|handle| eframe::WindowChromeMetrics::from_window_handle(&handle.as_raw()))
            .map_or(70.0, |metrics| metrics.traffic_lights_size.x)
    }
    #[cfg(not(target_os = "macos"))]
    {
        0.0
    }
}

pub(super) fn drag_region(ui: &Ui, left: f32, right: f32, toolbar: Rect) {
    if right <= left {
        return;
    }
    let rect = Rect::from_min_max(pos2(left, toolbar.top()), pos2(right, toolbar.bottom()));
    let response = ui.interact(rect, ui.id().with("move window"), Sense::click_and_drag());
    if response.double_clicked_by(PointerButton::Primary) {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized(ui)));
    } else if response.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

fn maximized(ui: &Ui) -> bool {
    ui.input(|input| input.viewport().maximized.unwrap_or(false))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn actions(ui: &mut Ui) {
    use silogic_controls::{Command, Icon};

    if ui
        .add(Command::icon_only("Close window", Icon::Close))
        .clicked()
    {
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
    let maximized = maximized(ui);
    let (label, icon) = if maximized {
        ("Restore window", Icon::Restore)
    } else {
        ("Maximize window", Icon::Maximize)
    };
    if ui.add(Command::icon_only(label, icon)).clicked() {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
    if ui
        .add(Command::icon_only("Minimize window", Icon::Minimize))
        .clicked()
    {
        ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn resize_edges(ui: &Ui) {
    use eframe::egui::{CursorIcon, viewport::ResizeDirection};

    if maximized(ui) || ui.input(|input| input.viewport().fullscreen.unwrap_or(false)) {
        return;
    }
    let bounds = ui.ctx().viewport_rect();
    let hit_band = 5.0;
    let axis = |side, min, max| match side {
        -1 => min..=min + hit_band,
        1 => max - hit_band..=max,
        _ => min + hit_band..=max - hit_band,
    };
    for (x, y, direction, cursor) in [
        (0, -1, ResizeDirection::North, CursorIcon::ResizeVertical),
        (0, 1, ResizeDirection::South, CursorIcon::ResizeVertical),
        (-1, 0, ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (1, 0, ResizeDirection::East, CursorIcon::ResizeHorizontal),
        (-1, -1, ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (1, 1, ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
        (1, -1, ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
        (-1, 1, ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
    ] {
        let xs = axis(x, bounds.left(), bounds.right());
        let ys = axis(y, bounds.top(), bounds.bottom());
        let rect = Rect::from_min_max(pos2(*xs.start(), *ys.start()), pos2(*xs.end(), *ys.end()));
        let response = ui
            .interact(rect, ui.id().with(("window edge", x, y)), Sense::drag())
            .on_hover_cursor(cursor);
        if response.drag_started_by(PointerButton::Primary) {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}
