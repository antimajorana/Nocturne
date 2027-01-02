//! Collapsible infinite-canvas minimap and 1-tap Fit All Content math.

use crate::icons::{self, Icon};
use crate::theme::{RADIUS_PILL, RADIUS_POPUP, Tokens};
use crate::touch_ux::{MAX_ZOOM_PERCENT, MIN_ZOOM_PERCENT};
use egui::{Context, CursorIcon, Galley, Id, Order, Pos2, Rect, Sense, Stroke, StrokeKind, TextStyle, Ui, Vec2, pos2, vec2};
use std::sync::Arc;

const MAP_W: f32 = 168.0;
const TOGGLE_SIZE: f32 = 44.0;
const CHIP_PADDING: f32 = 12.0;
const CHIP_GAP: f32 = 7.0;
const GLYPH_SIZE: f32 = 18.0;
const DEFAULT_SHEET_W: f32 = 780.0;
const DEFAULT_SHEET_H: f32 = 520.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MinimapOut {
    pub last_stroke: bool,
    pub bookmarks: bool,
    pub pan_to_page_center: Option<Pos2>,
    pub fit_all: bool,
    pub toggle_collapsed: bool,
    pub occupied_rect: Option<Rect>,
}

/// Computes the union bounding box in unzoomed page coordinates across all text/media containers
/// and all ink strokes (including negative coordinates when strokes reach left of or above `origin`).
#[must_use]
pub fn content_bounds_page(container_frames: &[Rect], stroke_bounds: &[[f32; 4]]) -> Rect {
    combined_bounds(container_frames, extend_extent(None, stroke_bounds))
}

fn extend_extent(mut bounds: Option<Rect>, stroke_bounds: &[[f32; 4]]) -> Option<Rect> {
    for &[x0, y0, x1, y1] in stroke_bounds {
        let sr = Rect::from_min_max(pos2(x0, y0), pos2(x1.max(x0 + 1.0), y1.max(y0 + 1.0)));
        if sr.is_finite() {
            bounds = Some(bounds.map_or(sr, |acc| acc.union(sr)));
        }
    }
    bounds
}

fn combined_bounds(container_frames: &[Rect], mut bounds: Option<Rect>) -> Rect {
    for r in container_frames {
        if r.is_finite() && r.width() > 0.5 && r.height() > 0.5 {
            bounds = Some(bounds.map_or(*r, |acc| acc.union(*r)));
        }
    }
    bounds.unwrap_or_else(|| Rect::from_min_size(Pos2::ZERO, vec2(DEFAULT_SHEET_W, DEFAULT_SHEET_H)))
}

/// Computes the zoom percentage (`MIN_ZOOM_PERCENT..=100`) that frames `bounds_page` inside `view_size`.
#[must_use]
pub fn compute_fit_zoom_percent(bounds_page: Rect, view_size: Vec2) -> u32 {
    let avail_w = (view_size.x - 56.0).max(64.0);
    let avail_h = (view_size.y - 56.0).max(64.0);
    let bw = bounds_page.width().max(64.0);
    let bh = bounds_page.height().max(64.0);
    let scale = (avail_w / bw).min(avail_h / bh);
    if !scale.is_finite() || scale <= 0.0 {
        return 100;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let raw = (scale * 100.0).floor().clamp(f32::from(MIN_ZOOM_PERCENT as u16), 100.0) as u32;
    raw.clamp(MIN_ZOOM_PERCENT, MAX_ZOOM_PERCENT.min(100))
}

/// Computes the visible `view_rect` mapped into unzoomed page coordinates relative to `origin`.
#[must_use]
pub fn viewport_in_page(view_rect: Rect, origin: Pos2, zoom_scale: f32) -> Rect {
    let z = zoom_scale.max(0.05);
    Rect::from_min_max(
        pos2((view_rect.min.x - origin.x) / z, (view_rect.min.y - origin.y) / z),
        pos2((view_rect.max.x - origin.x) / z, (view_rect.max.y - origin.y) / z),
    )
}

/// Computes the updated `(canvas_pan, new_scroll_offset_y)` that centers `target_page` inside
/// `view_rect` across both `Pointer::Write` (`ScrollArea`) and ink modes (`canvas_pan.y`),
/// handling negative ink coordinates (`y < 0`) seamlessly.
#[must_use]
pub fn compute_pan_and_scroll_for_page_center(
    target_page: Pos2,
    view_rect: Rect,
    origin: Pos2,
    zoom_scale: f32,
    current_scroll_y: f32,
    content_height_y: f32,
    current_canvas_pan: Vec2,
) -> (Vec2, f32) {
    let z = zoom_scale.max(0.05);
    let cur_screen_x = origin.x + target_page.x * z;
    let new_pan_x = (current_canvas_pan.x + (view_rect.center().x - cur_screen_x)).clamp(-1.0e6, 1.0e6);

    // `origin.y` already includes `current_canvas_pan.y` and `-current_scroll_y`.
    // Recover where `target_page.y` sits when `canvas_pan.y == 0` at `current_scroll_y`, clamp
    // `ScrollArea` to `[0.0, max_scroll_y]`, and carry any residual (< 0 or > max_scroll_y) in `canvas_pan.y`:
    let unpanned_screen_y = (origin.y - current_canvas_pan.y) + target_page.y * z;
    let needed_shift_y = view_rect.center().y - unpanned_screen_y;
    let raw_scroll_y = current_scroll_y - needed_shift_y;
    let max_scroll_y = (content_height_y - view_rect.height()).clamp(0.0, 1.0e7);
    let clamped_scroll_y = raw_scroll_y.clamp(0.0, max_scroll_y);
    let new_pan_y = (clamped_scroll_y - raw_scroll_y).clamp(-1.0e6, 1.0e6);
    (vec2(new_pan_x, new_pan_y), clamped_scroll_y)
}

/// Renders the collapsible infinite-canvas minimap at `Order::Foreground` in the top-right
/// corner of `view_rect` when no modal/overlay is open.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ctx: &Context,
    view_rect: Rect,
    origin: Pos2,
    zoom_percent: u32,
    collapsed: bool,
    top_clearance: f32,
    right_clearance: f32,
    container_frames: &[Rect],
    stroke_bounds: &[[f32; 4]],
    tokens: &Tokens,
) -> MinimapOut {
    let free_rect = Rect::from_min_max(view_rect.min + vec2(0.0, top_clearance.max(0.0)), view_rect.max - vec2(right_clearance.max(0.0), 0.0));
    show_in(ctx, Id::NULL, view_rect, free_rect, origin, zoom_percent, collapsed, container_frames, stroke_bounds, None, tokens)
}

/// Keep the full viewport for coordinate conversion while making space for floating controls.
pub(crate) fn clear_controls(room: Rect, header: Option<Rect>, pen: Option<Rect>, corner: nocturne_engine::folio::Corner, folded: bool) -> Rect {
    let anchor = crate::app::folio::anchor(corner);
    let at = anchor.pos_in_rect(&room);
    let top = at.y <= room.center().y;
    let left = at.x <= room.center().x;
    let narrow = room.width() < 600. || room.height() < 400.;
    // Allocate an exact square for the icon on narrow sheets. Try the requested
    // corner first, then slide along either axis just enough to clear the controls.
    let panel = if folded {
        vec2(if narrow { TOGGLE_SIZE } else { MAP_W }, TOGGLE_SIZE)
    } else {
        let w = (room.width() * 0.15).clamp(110., MAP_W);
        vec2(w, w * 0.75)
    };
    let size = (panel + Vec2::splat(24.)).min(room.size());
    let initial = anchor.anchor_size(at, size);
    let mut xs = vec![initial.left()];
    let mut ys = vec![initial.top()];
    for block in [header, pen].into_iter().flatten() {
        xs.extend([block.left() - size.x, block.right()]);
        ys.extend([block.top() - size.y, block.bottom()]);
    }
    xs.push(if left { room.right() - size.x } else { room.left() });
    ys.push(if top { room.bottom() - size.y } else { room.top() });
    let header_bottom = header.filter(|r| r.center().y < room.center().y).map_or(room.top(), |h| h.bottom());
    // A horizontal tray on the top edge moves the title down with it.
    let title_start =
        pen.filter(|p| p.width() > p.height() && p.center().y < room.center().y).map_or(header_bottom, |p| p.bottom().max(header_bottom));
    if narrow && !folded {
        ys.push(title_start + 52.);
    }
    let mut best = None;
    for y in ys {
        for &x in &xs {
            let frame = Rect::from_min_size(pos2(x, y), size);
            let hit = frame.shrink(8.);
            if !room.expand(0.5).contains_rect(frame) || [header, pen].into_iter().flatten().any(|r| r.intersects(hit)) {
                continue;
            }
            let covers_title = narrow && hit.bottom() > title_start + 5. && hit.top() < title_start + 55.;
            let distance = frame.min.distance(initial.min) + if covers_title { room.size().length() * 2. } else { 0. };
            if best.is_none_or(|(score, _)| distance < score) {
                best = Some((distance, frame));
            }
        }
    }
    best.map_or(initial, |(_, r)| r)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show_in(
    ctx: &Context,
    page: Id,
    view_rect: Rect,
    free_rect: Rect,
    origin: Pos2,
    zoom_percent: u32,
    collapsed: bool,
    container_frames: &[Rect],
    stroke_bounds: &[[f32; 4]],
    mut cache: Option<&mut Overview>,
    tokens: &Tokens,
) -> MinimapOut {
    let mut out = MinimapOut::default();
    if free_rect.width().min(free_rect.height()) < TOGGLE_SIZE {
        return out;
    }
    // Reduce the outer margins in a narrow pane while keeping the full touch target.
    let inset = ((free_rect.size() - Vec2::splat(TOGGLE_SIZE)) * 0.5).clamp(Vec2::ZERO, Vec2::splat(12.0));
    let available = free_rect.shrink2(inset);
    let chip_label = collapsed
        .then(|| {
            let font = TextStyle::Button.resolve(&ctx.style_of(ctx.theme()));
            ctx.fonts_mut(|f| f.layout_no_wrap(crate::tl_id!("ui.minimap").to_owned(), font, tokens.text))
        })
        .filter(|label| chip_width(label) <= available.width());
    let panel_w = if collapsed {
        chip_label.as_deref().map_or(TOGGLE_SIZE, chip_width)
    } else {
        (view_rect.width() * 0.15).clamp(110.0, MAP_W).min(available.width())
    };
    let panel_h = if collapsed { TOGGLE_SIZE } else { (panel_w * 0.75).max(64.0).min(available.height()) };
    let pivot = crate::app::folio::anchor(crate::app::folio::options(ctx).map);
    let min_pos = pivot.anchor_size(pivot.pos_in_rect(&available), vec2(panel_w, panel_h)).min;
    let drag_world_id = Id::new("infinite-canvas-minimap-drag-world");

    let area_resp =
        egui::Area::new(Id::new("infinite-canvas-minimap")).order(Order::Foreground).fixed_pos(min_pos).constrain(false).movable(false).show(
            ctx,
            |ui| {
                ui.set_width(panel_w);
                if collapsed {
                    let (chip_rect, _) = ui.allocate_exact_size(vec2(panel_w, panel_h), Sense::hover());
                    out.toggle_collapsed = toggle_button(ui, chip_rect, collapsed, chip_label, tokens);
                    ctx.data_mut(|d| d.remove::<(Id, Rect)>(drag_world_id));
                } else {
                    #[allow(clippy::cast_precision_loss)]
                    let zoom_scale = (zoom_percent as f32 / 100.0).max(0.05);
                    let content_page = if let Some(map) = cache.as_deref_mut() {
                        combined_bounds(container_frames, map.extent(stroke_bounds))
                    } else {
                        content_bounds_page(container_frames, stroke_bounds)
                    };
                    let view_page = viewport_in_page(view_rect, origin, zoom_scale);
                    // A small pan should move the viewport outline without recentering the map.
                    let workspace = Rect::from_center_size(content_page.center(), view_page.size() * 2.5);
                    let live_world = content_page.union(workspace).union(view_page).expand(24.0);
                    // Keep the layer stable for layout, but never let a held pointer
                    // carry a viewport or pan operation into the next page.
                    let (id, map_rect) = ui.allocate_space(vec2(panel_w, panel_h));
                    let resp = ui.interact(map_rect, id.with(page), Sense::click_and_drag());
                    let held = resp.dragged() || resp.is_pointer_button_down_on();
                    let previous = ctx.data(|d| d.get_temp::<(Id, Rect)>(drag_world_id));
                    if let Some((owner, _)) = previous
                        && owner != resp.id
                        && ctx.dragged_id() == Some(owner)
                    {
                        ctx.stop_dragging();
                    }
                    let world = previous.filter(|(owner, _)| *owner == resp.id).map_or(live_world, |(_, rect)| rect);
                    if held {
                        ctx.data_mut(|d| d.insert_temp(drag_world_id, (resp.id, world)));
                    } else if previous.is_some() {
                        ctx.data_mut(|d| d.remove::<(Id, Rect)>(drag_world_id));
                    }
                    let action = if stroke_bounds.is_empty() { crate::tl_id!("ui.fit_all_content") } else { crate::tl_id!("ui.last_stroke") };
                    let label = format!("{} · {action}", crate::tl_id!("ui.minimap"));
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
                    ctx.accesskit_node_builder(resp.id, |node| node.set_description(crate::tl_id!("ui.minimap_canvas_tip")));
                    let painter = ui.painter_at(map_rect);
                    painter.rect_filled(map_rect, 12, tokens.editor.gamma_multiply(0.94));
                    let outline = if resp.has_focus() {
                        Stroke::new(2., tokens.accent_text)
                    } else {
                        Stroke::new(1.0, crate::theme::mix(tokens.editor, tokens.border_subtle, 0.78))
                    };
                    painter.rect_stroke(map_rect, 12, outline, StrokeKind::Inside);

                    let pad_map = map_rect.shrink(4.0);
                    let sx = pad_map.width() / world.width().max(1.0);
                    let sy = pad_map.height() / world.height().max(1.0);
                    let s = sx.min(sy);
                    let drawn_size = vec2(world.width() * s, world.height() * s);
                    let map_origin = pad_map.center() - drawn_size * 0.5;

                    let to_map = |p: Pos2| pos2(map_origin.x + (p.x - world.min.x) * s, map_origin.y + (p.y - world.min.y) * s);
                    let rect_to_map = |r: Rect| Rect::from_min_max(to_map(r.min), to_map(r.max));

                    for cr in container_frames {
                        if cr.is_finite() {
                            let mr = rect_to_map(*cr).intersect(map_rect);
                            if mr.width() > 0.5 && mr.height() > 0.5 {
                                painter.rect_filled(mr, 1.0, tokens.border_subtle);
                            }
                        }
                    }
                    let ink_fill = tokens.text.gamma_multiply(0.45);
                    let overview = match cache {
                        Some(map) => map.marks(stroke_bounds, s),
                        None => overview_ink(ctx, stroke_bounds, s),
                    };
                    for &[x0, y0, x1, y1] in overview.as_deref().map_or(stroke_bounds, Vec::as_slice) {
                        let sr = Rect::from_min_max(pos2(x0, y0), pos2(x1.max(x0 + 2.0), y1.max(y0 + 2.0)));
                        if sr.is_finite() {
                            let mut mr = rect_to_map(sr);
                            if mr.width() < 1.5 {
                                mr.max.x = mr.min.x + 1.5;
                            }
                            if mr.height() < 1.5 {
                                mr.max.y = mr.min.y + 1.5;
                            }
                            let clipped = mr.intersect(map_rect);
                            if clipped.is_positive() {
                                painter.rect_filled(clipped, 0.5, ink_fill);
                            }
                        }
                    }

                    let vr = rect_to_map(view_page).intersect(map_rect);
                    if vr.is_positive() {
                        painter.rect_filled(vr, 2.0, tokens.accent.gamma_multiply(0.14));
                        painter.rect_stroke(vr, 2.0, Stroke::new(1.5, tokens.accent), StrokeKind::Inside);
                    } else {
                        let c = to_map(view_page.center()).clamp(map_rect.min, map_rect.max);
                        icons::paint(&painter, Rect::from_center_size(c, vec2(8.0, 8.0)), Icon::Pointer, tokens.accent);
                    }

                    let fold_rect = Rect::from_min_size(map_rect.right_top() - vec2(TOGGLE_SIZE, 0.0), Vec2::splat(TOGGLE_SIZE));
                    out.toggle_collapsed = toggle_button(ui, fold_rect, collapsed, None, tokens);
                    resp.context_menu(|ui| {
                        crate::ribbon::mark_popup_open(ui.ctx());
                        ui.set_min_width(170.0);
                        ui.spacing_mut().interact_size.y = 44.0;
                        out.fit_all = ui.button(crate::tl_id!("ui.fit_all_content")).clicked();
                        out.last_stroke = ui.add_enabled(!stroke_bounds.is_empty(), egui::Button::new(crate::tl_id!("ui.last_stroke"))).clicked();
                        out.bookmarks = ui.button(crate::tl_id!("ui.canvas_bookmarks")).clicked();
                        out.toggle_collapsed |= ui.button(crate::tl_id!("ui.collapse_minimap")).clicked();
                        if out.fit_all || out.last_stroke || out.bookmarks || out.toggle_collapsed {
                            ui.close();
                        }
                    });
                    // Keyboard and accessibility activations have no pointer position.
                    // Offer the same shortcut as a double tap, or frame an uninked page.
                    let jump = resp.double_clicked() || (resp.clicked() && resp.interact_pointer_pos().is_none());
                    if jump {
                        out.last_stroke = !stroke_bounds.is_empty();
                        out.fit_all = stroke_bounds.is_empty();
                    }
                    if !jump
                        && (resp.clicked() || resp.dragged())
                        && let Some(ptr) = resp.interact_pointer_pos()
                        && s > 0.0
                    {
                        let px = world.min.x + (ptr.x - map_origin.x) / s;
                        let py = world.min.y + (ptr.y - map_origin.y) / s;
                        if px.is_finite() && py.is_finite() {
                            out.pan_to_page_center = Some(pos2(px, py));
                        }
                    }
                }
            },
        );
    out.occupied_rect = Some(area_resp.response.rect);
    out
}

/// Lives with the page's stroke geometry. Appends update just the new tail.
/// Any change to earlier geometry invalidates both this extent and its marks.
#[derive(Clone, Debug, Default)]
pub(crate) struct Overview {
    extent: Option<Rect>,
    measured: usize,
    scale: f32,
    grouped: usize,
    cells: std::collections::BTreeMap<(i32, i32), [f32; 4]>,
    large: usize,
    marks: Arc<Vec<[f32; 4]>>,
}

impl Overview {
    pub(crate) fn extent(&mut self, bounds: &[[f32; 4]]) -> Option<Rect> {
        if self.measured > bounds.len() {
            *self = Self::default();
        }
        self.extent = extend_extent(self.extent, &bounds[self.measured..]);
        self.measured = bounds.len();
        self.extent
    }

    pub(crate) fn marks(&mut self, bounds: &[[f32; 4]], scale: f32) -> Option<Arc<Vec<[f32; 4]>>> {
        if bounds.len() < 80 || !scale.is_finite() || scale <= 0. {
            return None;
        }
        // Keep the projection exact, but group tiny marks at stable scale steps.
        // Panning just past the last stroke used to rebuild every cell each frame.
        let scale = ((scale.log2() * 8.).ceil() / 8.).exp2();
        if self.scale != scale || self.grouped > bounds.len() {
            self.scale = scale;
            self.grouped = 0;
            self.large = 0;
            self.cells.clear();
        }
        let added = &bounds[self.grouped..];
        if !added.is_empty() {
            let marks = Arc::make_mut(&mut self.marks);
            marks.truncate(self.large);
            group_ink(added, scale, marks, &mut self.cells);
            self.large = marks.len();
            marks.extend(self.cells.values().copied());
            self.grouped = bounds.len();
        }
        Some(self.marks.clone())
    }
}

/// Callers of the public slice-based API have no invalidation signal. Only
/// that path needs to check previous bounds for replacements and edits.
fn overview_ink(ctx: &Context, bounds: &[[f32; 4]], scale: f32) -> Option<Arc<Vec<[f32; 4]>>> {
    #[derive(Clone, Default)]
    struct Snapshot {
        bounds: Vec<[f32; 4]>,
        overview: Overview,
    }
    let id = egui::Id::unique("minimap-overview");
    if bounds.len() < 80 {
        ctx.data_mut(|d| d.remove::<Snapshot>(id));
        return None;
    }
    ctx.data_mut(|d| {
        let last = d.get_temp_mut_or_default::<Snapshot>(id);
        if !bounds.starts_with(&last.bounds) {
            *last = Snapshot::default();
        }
        last.bounds.extend_from_slice(&bounds[last.bounds.len()..]);
        last.overview.marks(bounds, scale)
    })
}

/// The grid is anchored in page coordinates, so it remains stable while panning.
fn group_ink(bounds: &[[f32; 4]], scale: f32, visible: &mut Vec<[f32; 4]>, cells: &mut std::collections::BTreeMap<(i32, i32), [f32; 4]>) {
    let cell = (3.0 / scale).clamp(1.0, 10000.0);
    for &b in bounds {
        if !b.iter().all(|v| v.is_finite()) {
            continue;
        }
        if (b[2] - b[0]).abs() * scale > 3.0 || (b[3] - b[1]).abs() * scale > 3.0 {
            visible.push(b);
            continue;
        }
        #[allow(clippy::cast_possible_truncation)]
        let key = (((b[0] + b[2]) * 0.5 / cell).floor() as i32, ((b[1] + b[3]) * 0.5 / cell).floor() as i32);
        cells
            .entry(key)
            .and_modify(|r| {
                r[0] = r[0].min(b[0]);
                r[1] = r[1].min(b[1]);
                r[2] = r[2].max(b[2]);
                r[3] = r[3].max(b[3]);
            })
            .or_insert(b);
    }
}

fn chip_width(label: &Galley) -> f32 {
    (label.size().x + CHIP_PADDING * 2.0 + GLYPH_SIZE + CHIP_GAP).ceil()
}

fn toggle_button(ui: &Ui, rect: Rect, collapsed: bool, label: Option<Arc<Galley>>, tokens: &Tokens) -> bool {
    let action = if collapsed { crate::tl_id!("ui.expand_minimap") } else { crate::tl_id!("ui.collapse_minimap") };
    // Register the corner control above the map with drag sense so a gesture that starts on
    // the control can't become a pan when the pointer leaves it. Keep the ID across states.
    let response = ui.interact(rect, ui.make_persistent_id("minimap-toggle"), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, action));
    let pressed = response.is_pointer_button_down_on();
    let focused = response.has_focus();
    let (fill, border) = if pressed {
        (tokens.row_selected, tokens.accent)
    } else if response.hovered() {
        (tokens.row_hover, tokens.border)
    } else {
        (tokens.surface_elevated, tokens.border)
    };
    let stroke = if focused { Stroke::new(2.0, tokens.accent) } else { Stroke::new(1.0, border) };
    let face = if collapsed { rect } else { rect.shrink(5.0) };
    let radius = if collapsed { RADIUS_PILL } else { RADIUS_POPUP };
    ui.painter().rect(face, radius, fill, stroke, StrokeKind::Inside);

    let mut icon_center = face.center();
    if let Some(label) = label {
        let label_pos = pos2(face.left() + CHIP_PADDING, face.center().y - label.size().y * 0.5);
        icon_center.x = label_pos.x + label.size().x + CHIP_GAP + GLYPH_SIZE * 0.5;
        ui.painter().galley(label_pos, label, tokens.text);
    }
    let icon = if collapsed { Icon::FullPage } else { Icon::ExitFullPage };
    icons::paint(ui.painter(), Rect::from_center_size(icon_center, Vec2::splat(GLYPH_SIZE)), icon, tokens.text);
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(action).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_pages_cancels_the_held_minimap_pan_until_a_new_press() {
        use egui::{Event, Modifiers, PointerButton};
        use egui_kittest::{Harness, kittest::Queryable as _};

        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let mut h = Harness::builder().with_size(vec2(960., 720.)).build_ui_state(
            move |ui, (page, out): &mut (u8, MinimapOut)| {
                let view = ui.ctx().content_rect();
                *out = show_in(ui.ctx(), Id::new(*page), view, view, view.min, 100, false, &[], &[], None, &tokens);
            },
            (0, MinimapOut::default()),
        );
        h.run_steps(3);
        let map = h.get_by_label("Map · Fit All Content").rect();
        let from = map.left_bottom() + vec2(16., -16.);
        let button = |pressed, pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.input_mut().events.extend([Event::PointerMoved(from), button(true, from)]);
        h.step();
        h.input_mut().events.push(Event::PointerMoved(map.center()));
        h.step();
        assert!(h.state().1.pan_to_page_center.is_some());
        h.state_mut().0 = 1;
        h.input_mut().events.push(Event::PointerMoved(from));
        h.step();
        assert_eq!(h.state().1.pan_to_page_center, None);
        h.input_mut().events.push(button(false, from));
        h.step();
        assert_eq!(h.state().1.pan_to_page_center, None);
        h.input_mut().events.push(button(true, from));
        h.step();
        h.input_mut().events.push(Event::PointerMoved(map.center()));
        h.step();
        assert!(h.state().1.pan_to_page_center.is_some());
    }

    #[test]
    fn incremental_overview_agrees_with_a_fresh_map_after_append_undo_edit_and_zoom() {
        let ctx = Context::default();
        let check = |ink: &[[f32; 4]], scale| {
            let fresh = overview_ink(&Context::default(), ink, scale).expect("fresh");
            let cached = overview_ink(&ctx, ink, scale).expect("cached");
            assert_eq!(cached, fresh);
        };
        let mut ink = vec![[0.0, 0.0, 1.0, 1.0]; 100];
        check(&ink, 0.1);
        for b in [[60., 2., 62., 5.], [1., 1., 6., 4.], [1., 1., 100., 90.], [-3., -1., -1., -1.]] {
            ink.push(b);
            check(&ink, 0.1);
        }
        check(&ink, 1.0);
        ink.truncate(102);
        check(&ink, 1.0);
        ink[7] = [200., 2., 210., 20.];
        check(&ink, 1.0);
    }

    #[test]
    fn dense_tiny_ink_is_grouped_without_losing_large_strokes() {
        let mut ink = vec![[0.0, 0.0, 1.0, 1.0]; 100];
        ink.push([10.0, 10.0, 100.0, 100.0]);
        let ctx = Context::default();
        let initial = overview_ink(&ctx, &ink, 0.1).expect("dense");
        assert_eq!(initial.len(), 2);
        assert!(initial.contains(&[10.0, 10.0, 100.0, 100.0]));
        let again = overview_ink(&ctx, &ink, 0.1).expect("same");
        assert!(std::sync::Arc::ptr_eq(&initial, &again));
        ink[0] = [120., 150., 200., 200.];
        assert_eq!(overview_ink(&ctx, &ink, 0.1).expect("changed").len(), 3);
        assert!(overview_ink(&ctx, &ink[..10], 0.1).is_none());
    }

    #[test]
    fn fit_zoom_clamps_to_15_floor_and_100_ceiling() {
        let huge = Rect::from_min_max(pos2(-1200.0, -800.0), pos2(6800.0, 5200.0));
        assert_eq!(compute_fit_zoom_percent(huge, vec2(1024.0, 768.0)), MIN_ZOOM_PERCENT);

        let medium = Rect::from_min_max(pos2(0.0, 0.0), pos2(2000.0, 1400.0));
        let z = compute_fit_zoom_percent(medium, vec2(1060.0, 800.0));
        assert!((45..=55).contains(&z), "expected ~50%, got {z}");

        let tiny = Rect::from_min_max(pos2(0.0, 0.0), pos2(120.0, 80.0));
        assert_eq!(compute_fit_zoom_percent(tiny, vec2(1024.0, 768.0)), 100);
    }

    #[test]
    fn pan_and_scroll_for_page_center_handles_positive_and_negative_ink_bounds() {
        let view = Rect::from_min_size(pos2(200.0, 50.0), vec2(800.0, 600.0));
        // Positive target below top: absorbed by ScrollArea offset_y with canvas_pan.y == 0.
        let origin = pos2(300.0, 60.0);
        let (pan, scroll_y) = compute_pan_and_scroll_for_page_center(pos2(1000.0, 2000.0), view, origin, 0.5, 0.0, 2400.0, Vec2::ZERO);
        assert_eq!(pan.y, 0.0);
        assert!((scroll_y - 710.0).abs() < 0.5, "got scroll_y={scroll_y}");
        let landed_x = origin.x + pan.x + 1000.0 * 0.5;
        assert!((landed_x - view.center().x).abs() < 0.5);

        // Negative Y target above top of sheet: scroll clamps at 0.0 and canvas_pan.y carries downward shift!
        let (pan_neg, scroll_neg) = compute_pan_and_scroll_for_page_center(pos2(-400.0, -800.0), view, origin, 0.5, 0.0, 2400.0, Vec2::ZERO);
        assert_eq!(scroll_neg, 0.0);
        assert!(pan_neg.y > 600.0, "expected downward canvas_pan.y for negative ink, got {pan_neg:?}");
        let landed_y = origin.y + pan_neg.y + (-800.0) * 0.5;
        assert!((landed_y - view.center().y).abs() < 0.5);

        // Overview zoom where content_height_y <= view.height(): max_scroll_y == 0 and canvas_pan.y carries upward shift!
        let (pan_ov, scroll_ov) = compute_pan_and_scroll_for_page_center(pos2(1000.0, 2000.0), view, origin, 0.25, 0.0, 580.0, Vec2::ZERO);
        assert_eq!(scroll_ov, 0.0);
        let landed_ov_y = origin.y + pan_ov.y + 2000.0 * 0.25;
        assert!((landed_ov_y - view.center().y).abs() < 0.5);
    }
}
