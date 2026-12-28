//! Folio's canvas-edge reference and section page controls.

use super::{NocturneApp, SEARCH_FIELD};
use crate::theme::Tokens;
use egui::{
    Align2, Area, Color32, Context, CornerRadius, CursorIcon, FontId, Id, Order, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui,
    WidgetInfo, WidgetType, pos2, vec2,
};

const TARGET: f32 = 44.0;
const GAP: f32 = 6.0;
const COMPACT_WIDTH: f32 = 600.0;

fn reference_visible_id() -> Id {
    Id::new("folio-reference-visible")
}

fn reference_button_id() -> Id {
    Id::new("folio-reference-button")
}

/// Dismissing a reference leaves the pinned snapshot intact, including its pan and zoom.
pub(super) fn reference_is_open(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(reference_visible_id())).unwrap_or(true)
}

pub(super) fn reveal_reference(ctx: &Context) {
    ctx.data_mut(|data| data.insert_temp(reference_visible_id(), true));
    ctx.request_repaint();
}

pub(super) fn dismiss_reference(ctx: &Context) {
    ctx.data_mut(|data| data.insert_temp(reference_visible_id(), false));
    ctx.memory_mut(|memory| memory.request_focus(reference_button_id()));
    ctx.request_repaint();
}

fn hit_regions_id() -> Id {
    Id::new("folio-navigation-hit-regions")
}

/// Canvas gestures read these same bounds before the controls are drawn in the next pass.
pub(super) fn covers(ctx: &Context, at: Pos2) -> bool {
    ctx.data(|data| data.get_temp::<[Option<Rect>; 2]>(hit_regions_id()))
        .is_some_and(|rects| rects.into_iter().flatten().any(|rect| rect.contains(at)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReferenceAction {
    None,
    Toggle,
    Replace,
    Remove,
}

#[derive(Clone, Copy)]
enum PageAction {
    Step(bool),
    Library,
}

impl NocturneApp {
    pub(super) fn folio_navigation(&mut self, ctx: &Context) {
        ctx.data_mut(|data| data.remove::<[Option<Rect>; 2]>(hit_regions_id()));
        // Keep the margins free until there is a pinned reference to manage.
        if !self.workspace.has_pin()
            || self.commands_open
            || self.workspace.focused()
            || self.scratchpad.is_some()
            || self.has_canvas_blocking_overlay()
            || self.focus_search
            || !self.search.trim().is_empty()
            || ctx.memory(|memory| memory.has_focus(Id::unique(SEARCH_FIELD)) || memory.top_modal_layer().is_some())
            || ctx.data(|data| data.get_temp::<bool>(Id::unique("studio-search-open")).unwrap_or_default())
        {
            return;
        }

        let (Some(ed), Some(view)) = (&self.editor, self.page_view_rect) else { return };
        let mut view = view.intersect(ctx.content_rect());
        if let Some(strip) = self.page_scroll_strip
            && strip.intersects(view)
        {
            view.max.x = view.max.x.min(strip.left());
        }
        if !view.is_finite() || view.width() < 150.0 || view.height() < 100.0 {
            return;
        }
        let compact = view.width() < COMPACT_WIDTH || view.height() < 250.0;
        let mut avoid = Vec::new();
        avoid.extend(
            [self.header_pill_rect, self.pencil_pill_rect, self.workspace.pin_rect, self.page_hbar.map(|(track, _)| track)].into_iter().flatten(),
        );
        if self.minimap_visible_now()
            && let Some(map) = ctx.memory(|memory| memory.area_rect(Id::new("infinite-canvas-minimap")))
        {
            avoid.push(map);
        }
        if compact {
            // Box frames are in page points. On small screens the controls use blank
            // portions of the canvas so even wide paragraphs remain legible.
            let zoom = self.zoom_percent as f32 / 100.0;
            avoid.extend(ed.last_frames.iter().map(|rect| Rect::from_min_size(ed.origin + rect.min.to_vec2() * zoom, rect.size() * zoom)));
        }
        avoid.retain(|rect| rect.is_positive() && rect.is_finite() && rect.intersects(view));
        let pages = self.listed_pages();
        let position = pages.iter().position(|path| *path == ed.dir).map(|index| (index + 1, pages.len()));
        let have_pin = self.workspace.has_pin();
        let pin_open = have_pin && reference_is_open(ctx);
        let tokens = self.tokens;

        let label = crate::tl_id!("ui.folio_reference");
        let text = ctx.fonts_mut(|fonts| fonts.layout_no_wrap(label.to_string(), FontId::proportional(14.0), tokens.btn_primary_text));
        let tall = (text.size().x + 54.0).max(136.0);
        let tab = reference_rect(view, tall, compact, &avoid);
        let mut regions = [None, None];
        let reference_action = if let Some((rect, show_label)) = tab {
            let response = reference_tab(ctx, rect, show_label.then_some(text), have_pin, pin_open, &tokens);
            regions[0] = Some(rect);
            avoid.push(rect);
            response
        } else {
            ReferenceAction::None
        };

        let page_action = if let Some((at, total)) = position
            && !self.formatting_bar_visible()
        {
            let caption = format!("{at:02} / {total:02}");
            let font = FontId::new(if compact { 15.0 } else { 17.0 }, crate::fonts::folio_title_family(ctx));
            let galley = ctx.fonts_mut(|fonts| fonts.layout_no_wrap(caption, font, tokens.text));
            let size =
                vec2(2.0 * TARGET + (galley.size().x + if compact { 14.0 } else { 26.0 }).max(TARGET), TARGET + if compact { 0.0 } else { 2.0 });
            let screen = view.shrink2(vec2(if compact { 8.0 } else { 10.0 }, 8.0)).with_min_y(view.center().y);
            let ideal = Rect::from_min_size(
                screen.right_bottom() - vec2(size.x + if compact { 0.0 } else { 12.0 }, size.y + if compact { 0.0 } else { 6.0 }),
                size,
            );
            if let Some(rect) = find_space(screen, ideal, &avoid, true) {
                regions[1] = Some(rect);
                page_turn(ctx, rect, at, total, galley, &tokens)
            } else {
                None
            }
        } else {
            None
        };
        ctx.data_mut(|data| data.insert_temp(hit_regions_id(), regions));

        match reference_action {
            ReferenceAction::Toggle if pin_open => dismiss_reference(ctx),
            ReferenceAction::Toggle if have_pin => reveal_reference(ctx),
            ReferenceAction::Replace | ReferenceAction::Toggle => self.workspace_action(ctx, "pin", None, None),
            ReferenceAction::Remove => {
                self.workspace_action(ctx, "unpin", None, None);
                dismiss_reference(ctx);
            }
            ReferenceAction::None => {}
        }
        match page_action {
            Some(PageAction::Step(forward)) => self.step_page(forward),
            Some(PageAction::Library) => self.close_to_library(),
            None => {}
        }
    }
}

fn reference_rect(view: Rect, tall: f32, compact: bool, avoid: &[Rect]) -> Option<(Rect, bool)> {
    let desired_y = view.top() + view.height() * if compact { 0.36 } else { 0.24 };
    let ideal = |height| Rect::from_min_size(pos2(view.right() - TARGET, desired_y), vec2(TARGET, height));
    if !compact && let Some(rect) = find_space(view, ideal(tall), avoid, false) {
        return Some((rect, true));
    }
    find_space(view, ideal(54.0), avoid, false).map(|rect| (rect, false))
}

/// Prefer the Folio anchor, then the narrow gaps immediately beside blocking surfaces.
fn find_space(view: Rect, ideal: Rect, avoid: &[Rect], slide_x: bool) -> Option<Rect> {
    let size = ideal.size();
    let max_start = view.max - size;
    if max_start.x < view.min.x || max_start.y < view.min.y {
        return None;
    }
    let base = ideal.min.clamp(view.min, max_start);
    let mut xs = vec![base.x];
    let mut ys = vec![base.y, view.top(), max_start.y];
    for blocker in avoid.iter().filter(|rect| rect.is_positive() && rect.is_finite() && rect.intersects(view)) {
        if slide_x {
            xs.extend([blocker.left() - GAP - size.x, blocker.right() + GAP]);
        }
        ys.extend([blocker.top() - GAP - size.y, blocker.bottom() + GAP]);
    }
    // A page may contain a very deep stack of boxes. Keep the search close to the anchor.
    let nearest = |values: &mut Vec<f32>, origin: f32, min: f32, max: f32| {
        values.retain(|value| *value >= min && *value <= max);
        values.sort_by(|a, b| (a - origin).abs().total_cmp(&(b - origin).abs()));
        values.dedup();
        values.truncate(18);
    };
    nearest(&mut xs, base.x, view.left(), max_start.x);
    nearest(&mut ys, base.y, view.top(), max_start.y);
    xs.into_iter()
        .flat_map(|x| ys.iter().map(move |&y| Rect::from_min_size(pos2(x, y), size)))
        .filter(|candidate| avoid.iter().all(|blocker| !candidate.intersects(*blocker)))
        .min_by(|a, b| a.min.distance_sq(base).total_cmp(&b.min.distance_sq(base)))
}

fn reference_tab(
    ctx: &Context,
    rect: Rect,
    text: Option<std::sync::Arc<egui::Galley>>,
    have_pin: bool,
    pin_open: bool,
    t: &Tokens,
) -> ReferenceAction {
    let label = if pin_open {
        crate::tl_id!("ui.pin_close")
    } else if have_pin {
        crate::tl_id!("ui.folio_show_reference")
    } else {
        crate::tl_id!("ui.reference_pin")
    };
    Area::new(Id::new("folio-reference"))
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .movable(false)
        .show(ctx, |ui| {
            let (_, rect) = ui.allocate_space(rect.size());
            let response = ui.interact(rect, reference_button_id(), Sense::click());
            response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, pin_open, label));
            let painter = ui.painter_at(rect);
            let surface = if response.hovered() || response.is_pointer_button_down_on() || pin_open { t.btn_primary_hover } else { t.btn_primary_bg };
            let rounding = CornerRadius { nw: 12, ne: 0, sw: 12, se: 0 };
            painter.rect_filled(rect, rounding, surface);
            if response.has_focus() {
                painter.rect_stroke(rect.shrink(2.0), rounding, Stroke::new(2.0, t.btn_primary_text), StrokeKind::Inside);
            }
            let pin_y = if text.is_some() { rect.top() + 26.0 } else { rect.center().y };
            paint_pin(&painter, pos2(rect.center().x, pin_y), t.btn_primary_text);
            if let Some(galley) = text {
                let top = pin_y + 15.0;
                let origin = pos2(rect.center().x + galley.size().y * 0.5, top + (rect.bottom() - top - galley.size().x - 6.0).max(0.0) * 0.5);
                painter.add(egui::epaint::TextShape::new(origin, galley, t.btn_primary_text).with_angle(std::f32::consts::FRAC_PI_2));
            }
            let response = response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label);
            let mut action = if response.clicked() { ReferenceAction::Toggle } else { ReferenceAction::None };
            if have_pin {
                response.context_menu(|ui| {
                    crate::ribbon::mark_popup_open(ui.ctx());
                    ui.spacing_mut().interact_size.y = TARGET;
                    if ui.button(crate::tl_id!("ui.reference_pin")).clicked() {
                        action = ReferenceAction::Replace;
                        ui.close();
                    }
                    if ui.button(crate::tl_id!("ui.folio_remove_reference")).clicked() {
                        action = ReferenceAction::Remove;
                        ui.close();
                    }
                });
            }
            action
        })
        .inner
}

fn paint_pin(painter: &Painter, center: Pos2, color: Color32) {
    let outline = [(1.0, -8.0), (7.5, -1.5), (5.0, 0.5), (3.0, -0.5), (0.0, 3.0), (0.5, 6.0), (-6.5, -1.0), (-3.5, -0.5), (0.0, -4.0), (-1.0, -6.0)];
    let stroke = Stroke::new(1.45, color);
    painter.add(Shape::closed_line(outline.into_iter().map(|(x, y)| center + vec2(x, y)).collect(), stroke));
    painter.line_segment([center + vec2(-3.0, 2.5), center + vec2(-8.0, 7.5)], stroke);
}

fn page_turn(ctx: &Context, rect: Rect, now: usize, total: usize, count: std::sync::Arc<egui::Galley>, t: &Tokens) -> Option<PageAction> {
    Area::new(Id::new("folio-page-turn"))
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .movable(false)
        .show(ctx, |ui| {
            let (_, rect) = ui.allocate_space(rect.size());
            let painter = ui.painter_at(rect);
            painter.rect(rect, rect.height() / 2.0, t.surface_elevated, Stroke::new(1.0, t.border_subtle), StrokeKind::Inside);
            let previous_label = crate::tl_id!("ui.folio_previous_page");
            let next_label = crate::tl_id!("ui.folio_next_page");
            let prev = nav_button(ui, rect.with_max_x(rect.min.x + TARGET), "previous", previous_label, now > 1, t).on_hover_text(previous_label);
            let next = nav_button(ui, rect.with_min_x(rect.max.x - TARGET), "next", next_label, now < total, t).on_hover_text(next_label);
            let middle = rect.with_min_x(prev.rect.right()).with_max_x(next.rect.left());
            let position = crate::i18n::format_message_id("ui.folio_page_position", &[("current", &now.to_string()), ("total", &total.to_string())]);
            let library = nav_button(ui, middle, "index", &position, true, t).on_hover_text(crate::tl_id!("ui.back_to_library"));
            painter.galley(Align2::CENTER_CENTER.anchor_size(middle.center(), count.size()).min, count, t.text);
            for (response, direction, enabled) in [(&prev, -1.0, now > 1), (&next, 1.0, now < total)] {
                let c = response.rect.center();
                let color = if enabled { t.text } else { t.disabled };
                let head = [c + vec2(-2.0 * direction, -5.0), c + vec2(3.0 * direction, 0.0), c + vec2(-2.0 * direction, 5.0)];
                painter.add(Shape::line(head.to_vec(), Stroke::new(1.55, color)));
            }
            if prev.clicked() {
                Some(PageAction::Step(false))
            } else if next.clicked() {
                Some(PageAction::Step(true))
            } else if library.clicked() {
                Some(PageAction::Library)
            } else {
                None
            }
        })
        .inner
}

fn nav_button(ui: &mut Ui, rect: Rect, id: &str, label: &str, enabled: bool, t: &Tokens) -> Response {
    let response = ui.interact(rect, ui.id().with(id), if enabled { Sense::click() } else { Sense::hover() });
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    let painter = ui.painter_at(rect);
    let rounding = (rect.height() - 6.0) * 0.5;
    let rect = rect.shrink(3.0);
    if enabled && (response.hovered() || response.is_pointer_button_down_on()) {
        painter.rect_filled(rect, rounding, t.row_hover);
    }
    if response.has_focus() {
        painter.rect_stroke(rect, rounding, Stroke::new(2.0, t.accent_text), StrokeKind::Inside);
    }
    if enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_folio_uses_its_right_edge_without_occluding_the_text_or_dock() {
        let view = Rect::from_min_size(Pos2::ZERO, vec2(360.0, 620.0));
        let text = Rect::from_min_size(pos2(20.0, 180.0), vec2(333.0, 230.0));
        let dock = Rect::from_min_size(pos2(16.0, 548.0), vec2(328.0, 62.0));
        let (tab, text_label) = reference_rect(view, 136.0, true, &[text, dock]).expect("compact reference fits");
        assert!(!text_label);
        assert_eq!(tab.right(), view.right());
        assert!(!tab.intersects(text) && !tab.intersects(dock));

        let ideal = Rect::from_min_size(pos2(220.0, 564.0), vec2(130.0, TARGET));
        let turn = find_space(view, ideal, &[dock, text, tab], true).expect("page turn fits beside writing");
        assert!(turn.bottom() < dock.top());
        assert!(!turn.intersects(text) && !turn.intersects(tab));
    }

    #[test]
    fn hiding_a_reference_can_be_reversed_in_the_same_window() {
        let ctx = Context::default();
        assert!(reference_is_open(&ctx));
        dismiss_reference(&ctx);
        assert!(!reference_is_open(&ctx));
        reveal_reference(&ctx);
        assert!(reference_is_open(&ctx));
    }
}
