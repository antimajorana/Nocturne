//! The floating case, rack viewport, and options placement within the page view.

use super::edge::LAUNCHER;
use crate::tablet_chrome::{DOCK_MARGIN, STUDIO_TARGET as TARGET};
use egui::{Rect, Vec2, pos2, vec2};
use nocturne_engine::ToolbarDock;

pub(super) const CASE_PADDING: f32 = 8.0;
pub(super) const POPOVER_PADDING: f32 = 10.0;
const CASE_WIDTH: f32 = 2.0 * (TARGET + CASE_PADDING);
const SLIM_WIDTH: f32 = TARGET + 2. * CASE_PADDING;
const SLIM_BREAKPOINT: f32 = 515.;

fn slim_case(width: f32, height: f32) -> bool {
    width < SLIM_BREAKPOINT && height >= 3. * TARGET + 2. * CASE_PADDING
}

/// Keep the line breaks of a responsive sheet stable when the case moves or folds.
/// The writing column and the ink origin move together. Fixed sheets and manually
/// placed containers keep their own geometry.
pub(crate) fn writing_column(view: Rect, page_width: f32, edge: ToolbarDock, folded: bool) -> (f32, f32) {
    let width = view.width();
    let inset = 8.;
    // Budget one header row and a horizontal scroll track, even while hidden.
    let vertical_chrome = 2. * DOCK_MARGIN + TARGET + 4. + DOCK_MARGIN + 22.;
    let slim = slim_case(width - 2. * DOCK_MARGIN, view.height() - vertical_chrome);
    let side = if slim { SLIM_WIDTH } else { CASE_WIDTH };
    // Allow room for the scrollbar on the right, with at least one usable line.
    let reserve = (DOCK_MARGIN + 10. + side + inset).min((width - 180.).max(inset));
    let column = (width - reserve - inset).max(1.).min(page_width);
    let centre = ((width - column) / 2.).clamp(inset, 127.);
    let left = if edge.is_vertical() && !folded {
        if edge == ToolbarDock::Left { centre.max(reserve.min(127.)) } else { centre.min((width - column - reserve).max(inset)) }
    } else {
        centre
    };
    (left, column)
}

const POPOVER_GAP: f32 = 10.0;
const POPOVER_WIDTH: f32 = 304.0;
const MIN_SIDEBAR: f32 = 2.0 * TARGET + 2.0 * POPOVER_PADDING + 8.0;
const MIN_ABOVE: f32 = 62.0 + 2.0 * POPOVER_PADDING;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RackLayout {
    Sleeve,
    ScrollingCase,
    Tray,
}

#[derive(Clone, Copy)]
pub(super) struct CaseLayout {
    envelope: Rect,
    body_size: Vec2,
    pub rack: RackLayout,
    pub rack_extent: f32,
    pub edge: ToolbarDock,
    pub slim: bool,
    pub history: bool,
}

impl CaseLayout {
    #[allow(clippy::cast_precision_loss)]
    pub fn new(view: Rect, right_clearance: f32, bottom_clearance: f32, pens: usize, edge: ToolbarDock, history: bool) -> Option<Self> {
        let mut envelope = view.shrink(DOCK_MARGIN);
        if envelope.width() < LAUNCHER || envelope.height() < LAUNCHER {
            return None;
        }
        envelope.max.x = (envelope.right() - right_clearance.max(0.0)).max(envelope.left() + LAUNCHER);
        envelope.max.y = (envelope.bottom() - bottom_clearance.max(0.0)).max(envelope.top() + LAUNCHER);
        let height = envelope.height();
        let width = envelope.width();
        let padding = 2.0 * CASE_PADDING;
        let pens_length = pens as f32 * TARGET;
        // A single column leaves a narrow writing pane usable. In a short window
        // scroll the contents instead, keeping the drag grip and fold control fixed.
        let slim = edge.is_vertical() && slim_case(width, height);
        let fixed = (if history { 4.0 } else { 3.0 }) * TARGET * if slim { 2.0 } else { 1.0 } + padding;
        let case_width = if slim { SLIM_WIDTH } else { CASE_WIDTH };
        let (rack, rack_extent, body_size) = if !edge.is_vertical() {
            let length = width.min(pens_length.clamp(8.0 * TARGET, 12.0 * TARGET) + padding);
            let tray_height = (if pens == 0 { TARGET } else { 2.0 * TARGET }) + padding;
            (RackLayout::Tray, length - padding, vec2(length, tray_height))
        } else if height < fixed + TARGET.min(pens_length) {
            (RackLayout::ScrollingCase, pens_length, vec2(case_width, height))
        } else {
            let height_limit = (height * 0.81).max(fixed + 3.0 * TARGET).min(height);
            let visible = ((height_limit - fixed) / TARGET).floor() * TARGET;
            let extent = pens_length.min(visible);
            (RackLayout::Sleeve, extent, vec2(case_width, fixed + extent))
        };
        Some(Self { envelope, body_size, rack, rack_extent, edge, slim, history })
    }

    pub fn can_expand(self) -> bool {
        self.envelope.width() >= self.body_size.x
            && self.envelope.height() >= self.body_size.y
            && self.envelope.height() >= CASE_WIDTH
            && (self.edge.is_vertical() || self.rack_extent >= TARGET * 4.0)
    }

    fn at_edge(self, size: Vec2) -> Rect {
        use egui::Align2;
        let anchor = match self.edge {
            ToolbarDock::Top => Align2::CENTER_TOP,
            ToolbarDock::Bottom => Align2::CENTER_BOTTOM,
            ToolbarDock::Left => Align2::LEFT_BOTTOM,
            ToolbarDock::Right => Align2::RIGHT_BOTTOM,
        };
        anchor.anchor_size(anchor.pos_in_rect(&self.envelope), size)
    }

    pub fn launcher(self) -> Rect {
        self.at_edge(Vec2::splat(LAUNCHER))
    }

    pub fn body(self) -> Rect {
        self.at_edge(self.body_size)
    }

    pub fn animated_body(self, progress: f32) -> Rect {
        self.at_edge(egui::lerp(Vec2::splat(LAUNCHER)..=self.body_size, progress))
    }

    pub fn popover(self, preferred_height: f32) -> Rect {
        let body = self.body();
        let left = self.envelope.with_max_x(body.left() - POPOVER_GAP);
        let right = self.envelope.with_min_x(body.right() + POPOVER_GAP);
        let above = self.envelope.with_max_y(body.top() - POPOVER_GAP);
        let below = self.envelope.with_min_y(body.bottom() + POPOVER_GAP);
        let room = if self.edge == ToolbarDock::Top && below.height() >= MIN_ABOVE {
            below
        } else if self.edge == ToolbarDock::Bottom && above.height() >= MIN_ABOVE {
            above
        } else if right.width() >= MIN_SIDEBAR {
            right
        } else if left.width() >= MIN_SIDEBAR {
            left
        } else if above.height() >= MIN_ABOVE {
            above
        } else {
            // On the tightest panes keep the footer accessible below the options.
            self.envelope.with_max_y((body.bottom() - TARGET - CASE_PADDING - POPOVER_GAP).max(self.envelope.top() + TARGET + 2.0 * POPOVER_PADDING))
        };
        let width = room.width().min(POPOVER_WIDTH);
        let height = preferred_height.min(room.height().max(0.0));
        let x = body.center().x - width * 0.5;
        let y = if self.edge == ToolbarDock::Top { room.top() } else { room.bottom() - height };
        Rect::from_min_size(pos2(x.clamp(room.left(), (room.right() - width).max(room.left())), y), vec2(width, height))
    }
}
