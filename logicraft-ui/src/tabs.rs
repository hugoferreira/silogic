//! Tab faces and overflow layout.
use super::{CONTROL_RADIUS, focus_outline};
use crate::icons::{Icon, icon};
use crate::theme::{BG, BORDER, MINT, MINT_BG, MUTED, SURFACE, TEXT, one_line};
use egui::{Align2, FontId, Id, Rect, Response, Sense, Stroke, Ui, pos2, vec2};

pub const TAB_HEIGHT: f32 = 30.0;

pub struct TabFace<'a> {
    pub title: &'a str,
    pub active: bool,
    pub accented: bool,
    pub symbol: Option<Icon>,
}

pub struct TabResponse {
    pub body: Response,
    pub close_clicked: bool,
    pub hot: bool,
}

impl TabFace<'_> {
    // O(L) time and space for a title with L characters.
    pub fn show(self, ui: &Ui, rect: Rect, id: Id, closable: bool) -> TabResponse {
        let close_rect =
            Rect::from_center_size(rect.right_center() - vec2(14.0, 0.0), vec2(22.0, 24.0));
        let main = if closable {
            Rect::from_min_max(rect.min, pos2(close_rect.left(), rect.bottom()))
        } else {
            rect
        };
        let body = ui
            .interact(main, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let close = closable.then(|| {
            ui.interact(close_rect, id.with("close"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
        });
        let active = self.active;
        let hot = self.paint(ui, rect, &body, close.as_ref());
        let close_clicked = close.is_some_and(|response| {
            let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
            if active || hot {
                if response.hovered() {
                    painter.rect_filled(
                        close_rect.shrink(2.0),
                        CONTROL_RADIUS.saturating_sub(2),
                        BORDER,
                    );
                }
                let center = close_rect.center();
                for diagonal in [vec2(3.0, 3.0), vec2(3.0, -3.0)] {
                    painter.line_segment(
                        [center - diagonal, center + diagonal],
                        Stroke::new(1.3, MUTED),
                    );
                }
            }
            focus_outline(&painter, close_rect, &response);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    response.enabled(),
                    "Close view",
                )
            });
            response.on_hover_text("Close view").clicked() || body.middle_clicked()
        });
        TabResponse {
            body,
            close_clicked,
            hot,
        }
    }

    // O(L) time and space for the layout of a title with L characters.
    fn paint(self, ui: &Ui, rect: Rect, body: &Response, close: Option<&Response>) -> bool {
        let hot = body.hovered()
            || body.has_focus()
            || close.is_some_and(|close| close.hovered() || close.has_focus());
        let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
        let surface = rect.shrink2(vec2(1.5, 1.0));
        if surface.is_positive() && (self.active || hot) {
            let fill = match (self.active, self.accented) {
                (true, true) => MINT_BG,
                (true, false) => SURFACE,
                _ => BG,
            };
            painter.rect_filled(surface, CONTROL_RADIUS, fill);
        }
        if self.active && surface.width() > 14.0 {
            painter.hline(
                (surface.left() + 7.0)..=(surface.right() - 7.0),
                surface.bottom() - 1.0,
                Stroke::new(2.0, MINT),
            );
        }
        let mut start = rect.left_center() + vec2(10.0, 0.0);
        let tint = if self.active { TEXT } else { MUTED };
        if let Some(symbol) = self.symbol
            && body.rect.width() >= 32.0
        {
            let icon_tint = if self.accented { MINT } else { tint };
            icon(&painter, start + vec2(7.0, 0.0), 14.0, icon_tint, symbol);
            start.x += 20.0;
        }
        let width = body.rect.right() - start.x - 7.0;
        if width > 0.0 {
            let layout = one_line(
                &painter,
                self.title,
                FontId::proportional(12.5),
                tint,
                width,
            );
            let position = Align2::LEFT_CENTER.anchor_size(start, layout.size()).min;
            painter.galley(position, layout, tint);
        }
        body.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                body.enabled(),
                self.active,
                self.title,
            )
        });
        focus_outline(&painter, surface.intersect(body.rect), body);
        hot
    }
}

/// Fit equally sized tabs before moving the excess into the menu.
/// Inspired by Craft UI's tab fitting policy for keeping the selected tab visible.
pub struct TabStrip {
    width: f32,
    visible: usize,
    pub hidden: usize,
    promoted: Option<usize>,
}

impl TabStrip {
    pub fn fit(count: usize, active: usize, available: f32, overflow_space: f32) -> Self {
        const PREFERRED_WIDTH: f32 = 126.0;
        const MIN_WIDTH: f32 = 92.0;
        let available = available.max(0.0);
        if count == 0 {
            return Self {
                width: 0.0,
                visible: 0,
                hidden: 0,
                promoted: None,
            };
        }
        let overflow = count > 1 && available < count as f32 * MIN_WIDTH;
        let budget = if overflow {
            (available - overflow_space).max(0.0)
        } else {
            available
        };
        let visible = if overflow {
            ((budget / MIN_WIDTH) as usize).clamp(1, count)
        } else {
            count
        };
        Self {
            width: (budget / visible as f32).min(PREFERRED_WIDTH),
            visible,
            hidden: count - visible,
            promoted: (active >= visible && active < count).then_some(active),
        }
    }

    fn visible_index(&self, slot: usize) -> usize {
        if slot + 1 == self.visible {
            self.promoted.unwrap_or(slot)
        } else {
            slot
        }
    }

    /// Allocate and visit V visible slots in O(V) time and O(1) extra space.
    pub fn show(&self, ui: &mut Ui, mut tab: impl FnMut(&mut Ui, usize, Rect)) {
        let (strip, _) = ui.allocate_exact_size(
            vec2(self.width * self.visible as f32, TAB_HEIGHT),
            Sense::hover(),
        );
        for slot in 0..self.visible {
            let rect = Rect::from_min_size(
                strip.min + vec2(slot as f32 * self.width, 0.0),
                vec2(self.width, TAB_HEIGHT),
            );
            tab(ui, self.visible_index(slot), rect);
        }
    }

    pub fn hidden_index(&self, row: usize) -> usize {
        if let Some(active) = self.promoted {
            let index = self.visible - 1 + row;
            index + usize::from(index >= active)
        } else {
            self.visible + row
        }
    }
}

pub fn sidebar_tab(ui: &mut Ui, title: &str, active: bool) -> Response {
    const SIDEBAR_TAB_WIDTH: f32 = 88.0;
    let (id, rect) = ui.allocate_space(vec2(SIDEBAR_TAB_WIDTH, TAB_HEIGHT));
    TabFace {
        title,
        active,
        accented: false,
        symbol: None,
    }
    .show(ui, rect, id, false)
    .body
}
