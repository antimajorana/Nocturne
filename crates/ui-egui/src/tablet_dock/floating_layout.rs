//! The floating case, rack viewport, and options placement within the page view.

use super::edge::LAUNCHER;
use crate::tablet_chrome::{DOCK_MARGIN, STUDIO_TARGET as TARGET};
use egui::{Pos2, Rect, Vec2, pos2, vec2};

pub(super) const CASE_PADDING: f32 = 8.0;
pub(super) const POPOVER_PADDING: f32 = 10.0;
const CASE_WIDTH: f32 = 2.0 * (TARGET + CASE_PADDING);
const TRAY_WIDTH: f32 = 8.0 * TARGET + 2.0 * CASE_PADDING;
const POPOVER_GAP: f32 = 10.0;
const POPOVER_WIDTH: f32 = 304.0;
const MIN_SIDEBAR: f32 = 2.0 * TARGET + 2.0 * POPOVER_PADDING + 8.0;
const MIN_ABOVE: f32 = 62.0 + 2.0 * POPOVER_PADDING;
const FIXED_HEIGHT: f32 = 4.0 * TARGET + 2.0 * CASE_PADDING;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RackLayout {
    Sleeve,
    ScrollingCase,
    Tray,
}

#[derive(Clone, Copy)]
pub(super) struct CaseLayout {
    envelope: Rect,
    corner: Pos2,
    body_size: Vec2,
    pub rack: RackLayout,
    pub rack_extent: f32,
    pub left_handed: bool,
}

impl CaseLayout {
    #[allow(clippy::cast_precision_loss)]
    pub fn new(view: Rect, right_clearance: f32, bottom_clearance: f32, pens: usize, left_handed: bool) -> Option<Self> {
        let mut envelope = view.shrink(DOCK_MARGIN);
        if envelope.width() < LAUNCHER || envelope.height() < LAUNCHER {
            return None;
        }
        envelope.max.x = (envelope.right() - right_clearance.max(0.0)).max(envelope.left() + envelope.width().min(CASE_WIDTH));
        let corner = pos2(
            if left_handed { envelope.left() } else { envelope.right() },
            (envelope.bottom() - bottom_clearance.max(0.0)).max(envelope.top() + LAUNCHER),
        );
        let height = corner.y - envelope.top();
        let pens_height = pens as f32 * TARGET;
        let tray_height = (if pens == 0 { TARGET } else { 2.0 * TARGET }) + 2.0 * CASE_PADDING;
        let room_for_tray_options = height >= tray_height + POPOVER_GAP + MIN_ABOVE || envelope.width() >= TRAY_WIDTH + POPOVER_GAP + MIN_SIDEBAR;
        let (rack, rack_extent, body_size) = if envelope.width() >= TRAY_WIDTH && height < FIXED_HEIGHT + 2.0 * TARGET && room_for_tray_options {
            (RackLayout::Tray, TRAY_WIDTH - 2.0 * CASE_PADDING, vec2(TRAY_WIDTH, tray_height))
        } else if height < FIXED_HEIGHT + TARGET.min(pens_height) {
            (RackLayout::ScrollingCase, pens_height, vec2(CASE_WIDTH, height))
        } else {
            // Keep a useful strip of paper above a full rack on phone and split layouts.
            let height_limit = (height * 0.78).max(FIXED_HEIGHT + 3.0 * TARGET).min(height);
            let visible_pens = ((height_limit - FIXED_HEIGHT) / TARGET).floor() * TARGET;
            let rack_extent = pens_height.min(visible_pens);
            (RackLayout::Sleeve, rack_extent, vec2(CASE_WIDTH, FIXED_HEIGHT + rack_extent))
        };
        Some(Self { envelope, corner, body_size, rack, rack_extent, left_handed })
    }

    pub fn can_expand(self) -> bool {
        let height = self.corner.y - self.envelope.top();
        self.envelope.width() >= self.body_size.x && height >= self.body_size.y && height >= 2.0 * TARGET + 2.0 * CASE_PADDING
    }

    fn at_corner(self, size: Vec2) -> Rect {
        let left = if self.left_handed { self.corner.x } else { self.corner.x - size.x };
        Rect::from_min_size(pos2(left, self.corner.y - size.y), size)
    }

    pub fn launcher(self) -> Rect {
        self.at_corner(Vec2::splat(LAUNCHER))
    }

    pub fn body(self) -> Rect {
        self.at_corner(self.body_size)
    }

    pub fn animated_body(self, progress: f32) -> Rect {
        self.at_corner(egui::lerp(Vec2::splat(LAUNCHER)..=self.body_size, progress))
    }

    pub fn popover(self, preferred_height: f32) -> Rect {
        let body = self.body();
        let side =
            if self.left_handed { self.envelope.with_min_x(body.right() + POPOVER_GAP) } else { self.envelope.with_max_x(body.left() - POPOVER_GAP) };
        let above = self.envelope.with_max_y(body.top() - POPOVER_GAP);
        let (room, bottom) = if self.rack == RackLayout::Tray && above.height() >= MIN_ABOVE {
            (above, above.bottom())
        } else if side.width() >= MIN_SIDEBAR {
            (side, body.bottom())
        } else if above.height() >= MIN_ABOVE {
            (above, above.bottom())
        } else {
            // On the tightest panes the options can overlap the rack. Leave the grip and
            // fold button available beneath them.
            (self.envelope, (body.bottom() - TARGET - CASE_PADDING - POPOVER_GAP).max(self.envelope.top() + TARGET + 2.0 * POPOVER_PADDING))
        };
        let width = room.width().min(POPOVER_WIDTH);
        let left = if self.left_handed { room.left() } else { room.right() - width };
        let height = preferred_height.min((bottom - room.top()).max(0.0));
        Rect::from_min_size(pos2(left, bottom - height), vec2(width, height))
    }
}
