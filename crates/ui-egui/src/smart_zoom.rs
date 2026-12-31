//! Double-tap magnification for unobstructed paper, with an exact view to return to.

use super::*;

const DOUBLE_TAP_SECONDS: f64 = 0.30;
const DOUBLE_TAP_DISTANCE: f32 = 26.0;

#[derive(Default)]
pub(super) struct SmartZoom {
    pub(super) snapshot: Option<ViewSnapshot>,
    tap: Option<(f64, egui::Pos2)>,
    pub(super) down: Option<f64>,
}

pub(super) struct ViewSnapshot {
    percent: u32,
    exact: f64,
    pan: egui::Vec2,
    scroll: f32,
    fit_width: bool,
}

impl NocturneApp {
    /// Zooms around the supplied point, or around the visible page's center.
    pub(super) fn toggle_smart_zoom(&mut self, ctx: &Context, focal: Option<egui::Pos2>) -> bool {
        let changed = self.apply_smart_zoom(focal);
        if changed {
            ctx.request_repaint();
        }
        changed
    }

    pub(super) fn apply_smart_zoom(&mut self, focal: Option<egui::Pos2>) -> bool {
        if self.zoom_locked || self.has_canvas_blocking_overlay() || self.scratchpad.is_some() {
            return false;
        }
        if let Some(view) = self.smart_zoom.snapshot.take() {
            self.zoom_percent = view.percent;
            self.zoom_exact = view.exact;
            self.fit_page_width = view.fit_width;
            self.canvas_pan = view.pan;
            self.pending_scroll_offset_y = Some(view.scroll);
            self.pending_external_scroll_y = 0.0;
            return true;
        }
        let Some(view) = self.page_view_rect.or(self.page_rect) else { return false };
        let target = self.zoom_percent.saturating_mul(3).div_ceil(2).clamp(150, crate::touch_ux::MAX_ZOOM_PERCENT);
        if target <= self.zoom_percent {
            return false;
        }
        let snapshot = ViewSnapshot {
            percent: self.zoom_percent,
            exact: self.zoom_exact,
            pan: self.canvas_pan,
            scroll: self.pending_scroll_offset_y.unwrap_or(self.page_scroll_y),
            fit_width: self.fit_page_width,
        };
        #[allow(clippy::cast_precision_loss)]
        let factor = target as f32 / self.zoom_percent.max(1) as f32;
        self.apply_external_pinch_zoom(factor, Some(focal.unwrap_or_else(|| view.center())));
        self.smart_zoom.snapshot = Some(snapshot);
        true
    }

    fn blank_zoom_paper(&self, ctx: &Context, point: egui::Pos2) -> bool {
        let Some(ed) = self.editor.as_ref() else { return false };
        if !self.canvas_pointer_unoccluded(ctx, point)
            || (!self.hide_title && point.y < ed.origin.y)
            || crate::containers::active_touch_handle_at(ctx, point)
            || crate::inkpad::held_area(ctx).is_some_and(|rect| rect.contains(point))
        {
            return false;
        }
        #[allow(clippy::cast_precision_loss)]
        let scale = self.zoom_percent.max(1) as f32 / 100.0;
        let on_page = egui::Pos2::ZERO + (point - ed.origin) / scale;
        let padding = crate::touch_ux::TOUCH_CLICK_SLOP_PTS / scale;
        !ed.last_frames.iter().any(|rect| rect.expand(padding).contains(on_page))
            && self.pad.as_ref().is_none_or(|pad| {
                !pad.stroke_bounds()
                    .iter()
                    .any(|&[x0, y0, x1, y1]| egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1)).expand(padding).contains(on_page))
            })
    }

    pub(super) fn reset_smart_zoom_tap(&mut self) {
        self.smart_zoom.tap = None;
        self.smart_zoom.down = None;
    }

    /// Temporarily holds a paper tap so a double tap does not create an empty text box first.
    pub(super) fn should_hold_paper_tap(&mut self, ctx: &Context, start: egui::Pos2, end: egui::Pos2) -> bool {
        let now = ctx.input(|input| input.time);
        let quick = self.smart_zoom.down.take().is_some_and(|down| now - down <= DOUBLE_TAP_SECONDS);
        if !quick
            || self.zoom_locked
            || !super::folio::options(ctx).smart_zoom
            || !self.blank_zoom_paper(ctx, start)
            || !self.blank_zoom_paper(ctx, end)
        {
            self.smart_zoom.tap = None;
            return false;
        }
        if self.smart_zoom.tap.take().is_some_and(|(first, point)| now - first <= DOUBLE_TAP_SECONDS && point.distance(end) <= DOUBLE_TAP_DISTANCE) {
            return self.toggle_smart_zoom(ctx, Some(end));
        }
        self.smart_zoom.tap = Some((now, end));
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(DOUBLE_TAP_SECONDS));
        true
    }

    pub(super) fn expired_paper_tap(&mut self, ctx: &Context) -> Option<egui::Pos2> {
        let (first, point) = self.smart_zoom.tap?;
        let left = DOUBLE_TAP_SECONDS - (ctx.input(|input| input.time) - first);
        if left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            return None;
        }
        self.smart_zoom.tap = None;
        self.blank_zoom_paper(ctx, point).then_some(point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{Settings, ops, testing::TempDir};

    #[test]
    fn single_finger_double_tap_on_paper_restores_exact_view_and_respects_lock() {
        let temp = TempDir::new("smart-zoom-finger");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let notebook = ops::create_notebook(temp.path(), "Notes", None, &settings).expect("notebook");
        let section = ops::create_node(&notebook, "Ideas", NodeKind::Section, None, &settings).expect("section");
        let page = ops::create_blank_page(&section, None, None, &settings).expect("page");
        let mut app = NocturneApp::new(Session::new(temp.path(), settings).expect("session"));
        app.open_page(&page);
        app.set_finger_drawing(false);
        let mut h = egui_kittest::Harness::builder()
            .with_step_dt(1.0 / 60.0)
            .with_size(vec2(1024.0, 768.0))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        h.run_steps(4);
        h.state_mut().canvas_pan = vec2(11.0, -9.0);
        h.state_mut().pending_scroll_offset_y = Some(48.0);
        h.run_steps(3);
        let view = h.state().page_view_rect.expect("visible page");
        let point = egui::pos2(view.center().x, view.bottom() - view.height() * 0.30);
        let original = (h.state().zoom_percent, h.state().zoom_exact, h.state().canvas_pan, h.state().page_scroll_y);
        let tap = |h: &mut egui_kittest::Harness<'_, NocturneApp>, id| {
            for phase in [egui::TouchPhase::Start, egui::TouchPhase::End] {
                h.input_mut().events.push(egui::Event::Touch {
                    device_id: egui::TouchDeviceId(1),
                    id: egui::TouchId(id),
                    phase,
                    pos: point,
                    force: None,
                });
                h.step();
            }
        };
        tap(&mut h, 1);
        h.step();
        assert_eq!(h.state().zoom_percent, original.0);
        tap(&mut h, 2);
        assert!(h.state().zoom_percent > original.0, "second touch magnifies blank paper");
        h.state_mut().zoom_locked = true;
        assert!(!h.state_mut().apply_smart_zoom(None));
        assert!(h.state().zoom_percent > original.0);
        h.state_mut().zoom_locked = false;
        tap(&mut h, 3);
        tap(&mut h, 4);
        h.run_steps(2);
        let restored = (h.state().zoom_percent, h.state().zoom_exact, h.state().canvas_pan, h.state().page_scroll_y);
        assert_eq!(restored, original);
    }
}
