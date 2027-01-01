//! The compact pencil case for the borderless canvas.

use super::floating_layout::{CASE_PADDING, CaseLayout, POPOVER_PADDING, RackLayout};
use super::{draw_tool_popovers, edge};
use crate::icons::{self, Icon};
use crate::ribbon::{Act, Pointer, View};
use crate::tablet_chrome::{STUDIO_TARGET as TARGET, paint_studio_btn_chrome, studio_icon_btn};
use crate::tablet_nibs::{case_nib_pose, paint_case_nib};
use crate::theme::{RADIUS_POPUP, Tokens};
use egui::{Context, CornerRadius, Id, Order, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};
use nocturne_engine::{DockRoster, DockTool, StudioOptions, ToolbarDock};
use nocturne_ink::shapes::Shape;

const CASE: &str = "studio-apple-pencil-pill";
const POPOVER: &str = "studio-floating-pencils-popover";
const MORPH: &str = "studio-pencil-case-morph";
const TOGGLE: &str = "studio-floating-pencils-toggle";
const PAGE: &str = "studio-floating-pencils-page";

/// The two independently occupied places in the canvas. Ink between them remains reachable.
#[derive(Clone, Copy, Debug, Default)]
pub struct PencilOverlay {
    pub case: Option<Rect>,
    pub popover: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Page {
    More,
    Insert,
    Nib(usize),
    Eraser,
    Shapes,
}

/// Draws the launcher, case, and its transient page on the chosen edge of the page view.
#[allow(clippy::too_many_arguments)]
pub fn show_floating_pencils(
    ctx: &Context,
    view_rect: Rect,
    right_clearance: f32,
    bottom_clearance: f32,
    studio: StudioOptions,
    settings_open: bool,
    view: &View<'_>,
    t: &Tokens,
) -> (Vec<Act>, PencilOverlay) {
    let mut acts = Vec::new();
    let mut overlays = PencilOverlay::default();
    let roster = studio.roster;
    let pens = if has_tool(roster, DockTool::Pens) { view.rack.len() } else { 0 };
    let Some(layout) = CaseLayout::new(view_rect, right_clearance, bottom_clearance, pens, studio.toolbar_dock, has_tool(roster, DockTool::History))
    else {
        return (acts, overlays);
    };
    let options = crate::app::folio::options(ctx);
    let motion = !options.reduce_motion && !options.low_power && ctx.global_style().animation_time > 0.0;
    let was_expanded = !view.tablet_tools_minimized && layout.can_expand();
    let mut expanded = was_expanded;
    // Use one foreground area for the current case or launcher. The changing surface is also
    // its ink shield, and a closing case never leaves behind its old buttons or focus stops.
    let progress = case_progress(ctx, expanded, motion && layout.can_expand());
    let face = layout.animated_body(progress);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let radius = egui::lerp(32.0..=if layout.rack == RackLayout::Tray { 23.0 } else { 33.0 }, progress).round() as u8;
    let mut page = ctx.data(|d| d.get_temp::<Page>(Id::unique(PAGE))).filter(|page| match *page {
        Page::Nib(i) => view.pointer == Pointer::Draw && view.nib == i && i < pens,
        Page::Eraser => view.pointer == Pointer::Erase && has_tool(roster, DockTool::Eraser),
        Page::Shapes => matches!(view.pointer, Pointer::Shape(_)) && has_tool(roster, DockTool::Shapes),
        _ => true,
    });
    let initial_page = page;
    overlays.case = Some(face);
    if expanded {
        let body = layout.body();
        let before = page;
        surface(ctx, CASE, face, radius, false, t, |ui| {
            let inner = body.shrink(CASE_PADDING);
            let mut controls = ui.new_child(UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Center)));
            controls.set_clip_rect(face.intersect(inner));
            controls.multiply_opacity(0.5 + 0.5 * progress);
            if !motion {
                controls.style_mut().scroll_animation = egui::style::ScrollAnimation::none();
            }
            expanded = !draw_case(&mut controls, layout, view_rect, roster, view, t, motion, &mut page, &mut acts);
        });
        // A newly requested options page may require the selected tool's action to have run first.
        if expanded
            && before == page
            && let Some(open) = page
        {
            let grid = TileGrid::new(ctx, open, layout, roster, view, t);
            let height = match open {
                Page::Insert | Page::More => grid.height(),
                Page::Shapes => 152.0,
                Page::Nib(_) => 370.0,
                Page::Eraser => 250.0,
            };
            let rect = layout.popover(height);
            overlays.popover = Some(rect);
            crate::ribbon::mark_popup_open(ctx);
            surface(ctx, POPOVER, rect, RADIUS_POPUP + 4, true, t, |ui| {
                let inner = rect.shrink(POPOVER_PADDING);
                let mut content = ui.new_child(UiBuilder::new().id_salt(open).max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
                content.set_clip_rect(inner);
                if !motion {
                    content.style_mut().scroll_animation = egui::style::ScrollAnimation::none();
                }
                draw_page(&mut content, open, &grid, view, settings_open, motion, t, &mut page, &mut acts);
            });
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if page.is_some() {
                page = None;
            } else {
                expanded = false;
            }
        }
        if overlays.popover.is_some_and(|popover| {
            ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !popover.contains(p) && !face.contains(p)))
        }) {
            page = None;
        }
    } else {
        page = None;
        surface(ctx, edge::LAUNCHER_ID, face, radius, false, t, |ui| {
            acts.extend(edge::launcher_control(ui, Id::unique(TOGGLE), view_rect, layout.launcher(), layout.edge, layout.can_expand(), view, t));
        });
    }
    if was_expanded && !expanded {
        acts.push(Act::ToggleTabletTools);
    }
    let next_page = if expanded { page } else { None };
    if expanded != was_expanded || initial_page != next_page {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| {
        d.remove::<Page>(Id::unique(PAGE));
        if let Some(page) = next_page {
            d.insert_temp(Id::unique(PAGE), page);
        }
        if !matches!(next_page, Some(Page::Nib(_))) {
            d.remove::<Option<usize>>(Id::unique("studio-rgb-picker-open"));
        }
    });
    (acts, overlays)
}

pub(super) fn surface(ctx: &Context, id: &str, rect: Rect, radius: u8, popup: bool, t: &Tokens, show: impl FnOnce(&mut Ui)) {
    let options = crate::app::folio::options(ctx);
    egui::Area::new(Id::unique(id))
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .default_size(rect.size())
        .movable(false)
        .constrain(false)
        .fade_in(popup && !options.reduce_motion && !options.low_power && ctx.global_style().animation_time > 0.)
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            let radius = CornerRadius::same(if popup { t.radius(radius) } else { radius });
            let shadow = if popup { t.shadow_popup() } else { t.shadow_floating() };
            ui.painter().add(shadow.as_shape(rect, radius));
            ui.painter().rect(rect, radius, crate::app::folio::surface(ui.ctx(), t), Stroke::new(1.0, t.border_subtle), StrokeKind::Inside);
            show(ui);
        });
}

fn has_tool(roster: DockRoster, tool: DockTool) -> bool {
    roster.shown().any(|entry| entry == tool)
}

fn toggle_page(page: &mut Option<Page>, next: Page) {
    *page = if *page == Some(next) { None } else { Some(next) };
}

#[derive(Clone, Copy)]
struct CaseTransition {
    expanded: bool,
    from: f32,
    shown: f32,
    started: f64,
}

fn case_progress(ctx: &Context, expanded: bool, motion: bool) -> f32 {
    let id = Id::unique(MORPH);
    let target = f32::from(expanded);
    if !motion {
        ctx.data_mut(|d| d.remove::<CaseTransition>(id));
        return target;
    }
    let (now, dt) = ctx.input(|i| (i.time, i.predicted_dt));
    let mut previous =
        ctx.data(|d| d.get_temp::<CaseTransition>(id)).unwrap_or(CaseTransition { expanded, from: target, shown: target, started: now });
    if expanded != previous.expanded {
        previous = CaseTransition { expanded, from: previous.shown, shown: previous.shown, started: now };
    }
    let duration = if expanded { 0.13 } else { 0.15 };
    #[allow(clippy::cast_possible_truncation)]
    let elapsed = ((now - previous.started) as f32 + dt * 0.5).clamp(0.0, duration);
    let progress = elapsed / duration;
    let eased = if expanded { 1.0 - (1.0 - progress).powi(6) } else { egui::emath::easing::quadratic_in_out(progress) };
    previous.shown = egui::lerp(previous.from..=target, eased);
    ctx.data_mut(|d| d.insert_temp(id, previous));
    if previous.from != target && elapsed < duration {
        ctx.request_repaint();
    }
    previous.shown
}

fn animate(ctx: &Context, id: Id, on: bool, motion: bool, seconds: f32) -> f32 {
    ctx.animate_value_with_time(id, f32::from(on), if motion { seconds } else { 0.0 })
}

#[allow(clippy::too_many_arguments)]
fn draw_case(
    ui: &mut Ui,
    layout: CaseLayout,
    view_rect: Rect,
    roster: DockRoster,
    view: &View<'_>,
    t: &Tokens,
    motion: bool,
    page: &mut Option<Page>,
    acts: &mut Vec<Act>,
) -> bool {
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    if layout.rack == RackLayout::Tray {
        if layout.edge == ToolbarDock::Bottom {
            show_pen_rack(ui, layout, roster, view, t, motion, page, acts);
        }
        let close = ui
            .horizontal(|ui| {
                if layout.history && layout.rack_extent >= TARGET * 8.0 {
                    draw_history(ui, view, t, acts);
                }
                draw_quick_tools(ui, layout, roster, view, t, page, acts);
                draw_page_buttons(ui, t, page);
                ui.add_space((ui.available_width() - 2. * TARGET).max(0.));
                draw_footer(ui, layout.edge, view_rect, t, page, acts)
            })
            .inner;
        if layout.edge == ToolbarDock::Top {
            show_pen_rack(ui, layout, roster, view, t, motion, page, acts);
        }
        return close;
    }
    let mut draw = |ui: &mut Ui| {
        if layout.history {
            if layout.slim {
                draw_history(ui, view, t, acts);
            } else {
                ui.horizontal(|ui| draw_history(ui, view, t, acts));
            }
        }
        show_pen_rack(ui, layout, roster, view, t, motion, page, acts);
        if layout.slim {
            draw_quick_tools(ui, layout, roster, view, t, page, acts);
            draw_page_buttons(ui, t, page);
        } else {
            ui.horizontal(|ui| draw_quick_tools(ui, layout, roster, view, t, page, acts));
            ui.horizontal(|ui| draw_page_buttons(ui, t, page));
        }
    };
    if layout.rack == RackLayout::ScrollingCase {
        let room = ui.available_height() - if layout.slim { 2. * TARGET } else { TARGET };
        egui::ScrollArea::vertical().id_salt("short-pencil-case").animated(motion).max_height(room).min_scrolled_height(TARGET).show(ui, draw);
    } else {
        draw(ui);
    }
    if layout.slim {
        draw_footer(ui, layout.edge, view_rect, t, page, acts)
    } else {
        let footer = if layout.edge == ToolbarDock::Left {
            egui::Layout::right_to_left(egui::Align::Center)
        } else {
            egui::Layout::left_to_right(egui::Align::Center)
        };
        ui.with_layout(footer, |ui| draw_footer(ui, layout.edge, view_rect, t, page, acts)).inner
    }
}

fn draw_history(ui: &mut Ui, view: &View<'_>, t: &Tokens, acts: &mut Vec<Act>) {
    if studio_icon_btn(ui, Icon::Undo, false, view.can_undo, crate::tl_id!("ui.undo"), t).clicked() {
        acts.push(Act::Undo);
    }
    if studio_icon_btn(ui, Icon::Redo, false, view.can_redo || view.can_ink_redo, crate::tl_id!("ui.redo"), t).clicked() {
        acts.push(Act::Redo);
    }
}

// Two configurable shortcuts live on the case. In the narrowest horizontal
// layouts, move any that do not fit to More without changing the saved order.
fn shortcuts(layout: CaseLayout, roster: DockRoster) -> impl Iterator<Item = DockTool> {
    let count = if layout.rack != RackLayout::Tray || layout.rack_extent >= 6. * TARGET {
        2
    } else if layout.rack_extent >= 5. * TARGET {
        1
    } else {
        0
    };
    roster
        .all()
        .into_iter()
        .filter_map(|(tool, shown)| shown.then_some(tool))
        .filter(|tool| !matches!(tool, DockTool::History | DockTool::Pens | DockTool::Write))
        .take(count)
}

fn draw_quick_tools(ui: &mut Ui, layout: CaseLayout, roster: DockRoster, view: &View<'_>, t: &Tokens, page: &mut Option<Page>, acts: &mut Vec<Act>) {
    for tool in shortcuts(layout, roster) {
        let (icon, label, active, action) = match tool {
            DockTool::Eraser => (Icon::Eraser, crate::tl_id!("ui.eraser"), view.pointer == Pointer::Erase, Act::InkPointer(Pointer::Erase)),
            DockTool::Lasso => (Icon::Lasso, crate::tl_id!("ui.lasso_select"), view.pointer == Pointer::Lasso, Act::InkPointer(Pointer::Lasso)),
            DockTool::Select => (Icon::Pointer, crate::tl_id!("ui.select"), view.pointer == Pointer::Pick, Act::InkPointer(Pointer::Pick)),
            DockTool::Shapes => (
                Icon::Shapes,
                crate::tl_id!("ui.shapes"),
                matches!(view.pointer, Pointer::Shape(_)),
                Act::InkPointer(Pointer::Shape(Shape::Rectangle)),
            ),
            DockTool::Picture => (Icon::Picture, crate::tl_id!("ui.dock_insert_picture"), false, Act::AddPicture),
            DockTool::MathOcr => (Icon::Equation, crate::tl_id!("ui.dock_math_ocr"), false, Act::DockMathOcr),
            _ => continue,
        };
        if studio_icon_btn(ui, icon, active, true, label, t).clicked() {
            if tool == DockTool::Eraser && active {
                toggle_page(page, Page::Eraser);
            } else if tool == DockTool::Shapes {
                if !active {
                    acts.push(action);
                }
                toggle_page(page, Page::Shapes);
            } else {
                *page = None;
                acts.push(action);
            }
        }
    }
}

fn draw_page_buttons(ui: &mut Ui, t: &Tokens, page: &mut Option<Page>) {
    if studio_icon_btn(ui, Icon::Plus, *page == Some(Page::Insert), true, crate::tl_id!("ui.pencils.insert"), t).clicked() {
        toggle_page(page, Page::Insert);
    }
    if studio_icon_btn(ui, Icon::ToolGrid, *page == Some(Page::More), true, crate::tl_id!("ui.pencils.more"), t).clicked() {
        toggle_page(page, Page::More);
    }
}

fn draw_footer(ui: &mut Ui, dock: ToolbarDock, view_rect: Rect, t: &Tokens, page: &mut Option<Page>, acts: &mut Vec<Act>) -> bool {
    let (destination, tapped) = edge::dock_grip(ui, view_rect, dock.is_vertical(), t);
    if let Some(destination) = destination {
        *page = None;
        acts.push(Act::ToolbarDock(destination));
    } else if tapped {
        *page = None;
        acts.push(Act::PencilPlacement);
    }
    let (_, rect) = ui.allocate_space(egui::Vec2::splat(TARGET));
    edge::close_at(ui, Id::unique(TOGGLE), rect, dock, t)
}

#[allow(clippy::too_many_arguments)]
fn show_pen_rack(
    ui: &mut Ui,
    layout: CaseLayout,
    roster: DockRoster,
    view: &View<'_>,
    t: &Tokens,
    motion: bool,
    page: &mut Option<Page>,
    acts: &mut Vec<Act>,
) {
    if !has_tool(roster, DockTool::Pens) || view.rack.is_empty() {
        return;
    }
    ui.spacing_mut().scroll = egui::style::ScrollStyle { bar_width: 4.0, floating_allocated_width: 0.0, ..egui::style::ScrollStyle::floating() };
    match layout.rack {
        RackLayout::Tray => {
            ui.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal()
                .id_salt("floating-pen-tray")
                .animated(motion)
                .max_width(layout.rack_extent)
                .min_scrolled_width(layout.rack_extent)
                .show(ui, |ui| {
                    ui.horizontal(|ui| draw_pens(ui, layout, view, t, motion, page, acts));
                });
        }
        RackLayout::Sleeve => {
            egui::ScrollArea::vertical()
                .id_salt("floating-pen-rack")
                .animated(motion)
                .max_height(layout.rack_extent)
                .min_scrolled_height(layout.rack_extent)
                .show(ui, |ui| draw_pens(ui, layout, view, t, motion, page, acts));
        }
        RackLayout::ScrollingCase => draw_pens(ui, layout, view, t, motion, page, acts),
    }
}

fn draw_pens(ui: &mut Ui, layout: CaseLayout, view: &View<'_>, t: &Tokens, motion: bool, page: &mut Option<Page>, acts: &mut Vec<Act>) {
    let tray = layout.rack == RackLayout::Tray;
    let slot = vec2(if tray || layout.slim { TARGET } else { 2.0 * TARGET }, TARGET);
    for (i, &nib) in view.rack.iter().enumerate() {
        let selected = view.pointer == Pointer::Draw && view.nib == i;
        let (rect, response) = ui.allocate_exact_size(slot, Sense::click());
        let label = super::pen_slot_label(i, nib);
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, &label));
        if response.gained_focus() {
            response.scroll_to_me_animation(None, if motion { ui.style().scroll_animation } else { egui::style::ScrollAnimation::none() });
        }
        paint_studio_btn_chrome(ui, rect.shrink2(vec2(1.0, 3.0)), &response, selected, true, t);
        // Move only the nib artwork as it is picked up and put down. The hit target, focus
        // ring and neighboring tools stay put even while switching between pens quickly.
        let picked = animate(ui.ctx(), response.id.with("case-picked"), selected, motion, 0.14);
        let hover = animate(ui.ctx(), response.id.with("case-hover"), response.hovered(), motion, 0.09);
        let lift = picked + 0.4 * hover * (1.0 - picked);
        let nib_rect = case_nib_pose(rect, layout.edge, lift);
        paint_case_nib(&ui.painter().with_clip_rect(rect), nib_rect, layout.edge, nib, t);
        if response.long_touched() {
            *page = None;
            acts.push(Act::PencilWheel);
        } else if response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label).clicked() {
            if selected {
                toggle_page(page, Page::Nib(i));
            } else {
                *page = None;
                acts.push(Act::InkPen(i));
            }
        }
    }
}

#[derive(Clone)]
enum TileAction {
    Command(Act),
    Eraser,
    Shapes,
}

struct Tile {
    icon: Icon,
    label: &'static str,
    active: bool,
    action: TileAction,
}

impl Tile {
    fn command(icon: Icon, label: &'static str, action: Act) -> Self {
        Self { icon, label, active: false, action: TileAction::Command(action) }
    }

    fn pointer(icon: Icon, label: &'static str, pointer: Pointer, current: Pointer) -> Self {
        Self { icon, label, active: pointer == current, action: TileAction::Command(Act::InkPointer(pointer)) }
    }
}

const TILE_GAP: f32 = 6.0;
const LABEL_TOP: f32 = 36.0;

struct TileGrid {
    tiles: Vec<Tile>,
    columns: usize,
    size: egui::Vec2,
    history: bool,
    settings_height: f32,
}

impl TileGrid {
    /// Measure translated labels before positioning the popover. Adding or removing a
    /// shortcut should neither crop the last row nor leave an empty row behind it.
    #[allow(clippy::cast_precision_loss)]
    fn new(ctx: &Context, open: Page, layout: CaseLayout, roster: DockRoster, view: &View<'_>, t: &Tokens) -> Self {
        let tiles = page_tiles(open, layout, roster, view);
        let width = layout.popover(0.).width() - 2. * POPOVER_PADDING;
        let columns = if width >= 240. {
            3
        } else if width >= 152. {
            2
        } else {
            1
        };
        let w = ((width + TILE_GAP) / columns as f32 - TILE_GAP).max(TARGET);
        let h = ctx.fonts_mut(|f| {
            tiles
                .iter()
                .map(|tile| {
                    let label = f.layout(tile.label.to_owned(), egui::FontId::proportional(13.), t.text, w - 8.);
                    LABEL_TOP + label.size().y + 8.
                })
                .fold(64., f32::max)
        });
        let history = open == Page::More && layout.history && layout.rack == RackLayout::Tray && layout.rack_extent < TARGET * 8.;
        let settings_height = if open == Page::More {
            let text =
                ctx.fonts_mut(|f| f.layout(crate::tl_id!("ui.tool_settings").to_owned(), egui::FontId::proportional(16.), t.text, width - 69.));
            (text.size().y + 10.).max(TARGET)
        } else {
            0.
        };
        Self { tiles, columns, size: vec2(w, h.ceil()), history, settings_height }
    }

    #[allow(clippy::cast_precision_loss)]
    fn height(&self) -> f32 {
        let rows = self.tiles.len().div_ceil(self.columns) as f32;
        let history = if self.history { TARGET + TILE_GAP } else { 0. };
        let settings = if self.settings_height > 0. { self.settings_height + TILE_GAP } else { 0. };
        2. * POPOVER_PADDING + rows * (self.size.y + TILE_GAP) - TILE_GAP + history + settings
    }
}

fn page_tiles(open: Page, layout: CaseLayout, roster: DockRoster, view: &View<'_>) -> Vec<Tile> {
    let on_case = |tool| shortcuts(layout, roster).any(|s| s == tool);
    let mut tiles = Vec::new();
    match open {
        Page::More => {
            for tool in roster.shown().filter(|&tool| !on_case(tool)) {
                match tool {
                    DockTool::Eraser => tiles.push(Tile {
                        icon: Icon::Eraser,
                        label: crate::tl_id!("ui.eraser"),
                        active: view.pointer == Pointer::Erase,
                        action: TileAction::Eraser,
                    }),
                    DockTool::Lasso => tiles.push(Tile::pointer(Icon::Lasso, crate::tl_id!("ui.lasso_select"), Pointer::Lasso, view.pointer)),
                    DockTool::Write => tiles.push(Tile::pointer(Icon::CaretLtr, crate::tl_id!("ui.text"), Pointer::Write, view.pointer)),
                    DockTool::Select => tiles.push(Tile::pointer(Icon::Pointer, crate::tl_id!("ui.select"), Pointer::Pick, view.pointer)),
                    DockTool::Shapes => tiles.push(Tile {
                        icon: Icon::Shapes,
                        label: crate::tl_id!("ui.shapes"),
                        active: matches!(view.pointer, Pointer::Shape(_)),
                        action: TileAction::Shapes,
                    }),
                    DockTool::MathOcr => tiles.push(Tile::command(Icon::Equation, crate::tl_id!("ui.pencils.math"), Act::DockMathOcr)),
                    _ => {}
                }
            }
            tiles.insert(
                3.min(tiles.len()),
                Tile { active: view.space_tool, ..Tile::command(Icon::InsertSpace, crate::tl_id!("ui.pencils.space"), Act::InsertSpaceTool) },
            );
            tiles.push(Tile::command(Icon::Pen, crate::tl_id!("ui.pencil_wheel.title"), Act::PencilWheel));
        }
        Page::Insert => {
            if has_tool(roster, DockTool::Picture) && !on_case(DockTool::Picture) {
                tiles.push(Tile::command(Icon::Picture, crate::tl_id!("ui.pictures"), Act::AddPicture));
            }
            tiles.extend([
                Tile::command(Icon::Attach, crate::tl_id!("ui.file"), Act::AddFile),
                Tile::command(Icon::Table, crate::tl_id!("ui.table_3"), Act::InsertTableDialog),
                Tile::command(Icon::PageStack, crate::tl_id!("ui.pencils.printout"), Act::AddPrintout),
                Tile::command(Icon::Link, crate::tl_id!("ui.link"), Act::Insert("link")),
                Tile::command(Icon::Calendar, crate::tl_id!("ui.date"), Act::Insert("date")),
            ]);
        }
        Page::Nib(_) | Page::Eraser | Page::Shapes => {}
    }
    tiles
}

#[allow(clippy::too_many_arguments)]
fn draw_page(
    ui: &mut Ui,
    open: Page,
    grid: &TileGrid,
    view: &View<'_>,
    settings_open: bool,
    motion: bool,
    t: &Tokens,
    page: &mut Option<Page>,
    acts: &mut Vec<Act>,
) {
    match open {
        Page::More | Page::Insert => {}
        Page::Nib(i) => {
            draw_tool_popovers(ui, view, t, ui.available_size(), &mut Some(i), false, false, acts);
            return;
        }
        Page::Eraser | Page::Shapes => {
            draw_tool_popovers(ui, view, t, ui.available_size(), &mut None, open == Page::Eraser, open == Page::Shapes, acts);
            return;
        }
    }
    ui.spacing_mut().item_spacing = vec2(TILE_GAP, TILE_GAP);
    let settings = |ui: &mut Ui| {
        ui.add_enabled_ui(!settings_open, |ui| crate::tablet_chrome::button_row(ui, Icon::Settings, crate::tl_id!("ui.tool_settings"), t, true)).inner
    };
    let has_settings = open == Page::More;
    let pin_settings = has_settings && ui.available_height() >= grid.settings_height + grid.size.y + TILE_GAP;
    let room = if pin_settings { ui.available_height() - grid.settings_height - TILE_GAP } else { ui.available_height() };
    let selected_settings = egui::ScrollArea::vertical()
        .id_salt("grid")
        .animated(motion)
        .max_height(room)
        .show(ui, |ui| {
            if grid.history {
                ui.horizontal(|ui| draw_history(ui, view, t, acts));
            }
            for row in grid.tiles.chunks(grid.columns) {
                ui.horizontal(|ui| {
                    for tile in row {
                        if tile_button(ui, tile, grid.size, t) {
                            *page = match &tile.action {
                                TileAction::Command(act) => {
                                    acts.push(act.clone());
                                    None
                                }
                                TileAction::Eraser => {
                                    if view.pointer != Pointer::Erase {
                                        acts.push(Act::InkPointer(Pointer::Erase));
                                    }
                                    Some(Page::Eraser)
                                }
                                TileAction::Shapes => {
                                    if !matches!(view.pointer, Pointer::Shape(_)) {
                                        acts.push(Act::InkPointer(Pointer::Shape(Shape::Rectangle)));
                                    }
                                    Some(Page::Shapes)
                                }
                            };
                        }
                    }
                });
            }
            has_settings && !pin_settings && settings(ui)
        })
        .inner;
    if selected_settings || (pin_settings && settings(ui)) {
        acts.push(Act::ToggleToolSettings);
        *page = None;
    }
}

fn tile_button(ui: &mut Ui, tile: &Tile, size: egui::Vec2, t: &Tokens) -> bool {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, tile.active, tile.label));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    ui.painter().rect_filled(rect, t.radius(crate::theme::RADIUS_CARD), t.panel);
    paint_studio_btn_chrome(ui, rect, &response, tile.active, true, t);
    let center = rect.center_top() + vec2(0.0, 19.0);
    icons::paint(ui.painter(), Rect::from_center_size(center, vec2(22.0, 22.0)), tile.icon, if tile.active { t.accent_text } else { t.text });
    let label = ui.painter().layout(tile.label.to_owned(), egui::FontId::proportional(13.0), t.text, size.x - 8.0);
    let label_top = rect.top() + LABEL_TOP;
    ui.painter().with_clip_rect(rect.shrink(2.0)).galley(pos2(rect.center().x - label.size().x * 0.5, label_top), label, t.text);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tile.label).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Pos2;
    use nocturne_ink::rack;

    const SCREEN: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(820.0, 640.0));

    fn prefs(ctx: &Context, options: nocturne_engine::folio::FolioOptions) {
        ctx.data_mut(|d| d.insert_temp(Id::new("folio-options"), options));
    }

    fn frame(ctx: &Context, minimized: bool, events: Vec<egui::Event>) -> (Vec<Act>, PencilOverlay) {
        draw_frame(ctx, SCREEN, history_view(minimized), events)
    }

    fn history_view(minimized: bool) -> View<'static> {
        View { tablet_tools_minimized: minimized, can_undo: true, can_redo: true, ..Default::default() }
    }

    fn draw_frame(ctx: &Context, screen: Rect, view: View<'_>, events: Vec<egui::Event>) -> (Vec<Act>, PencilOverlay) {
        let mut result = None;
        let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
            let rack = rack::fresh();
            let view = View { rack: &rack, ..view };
            result = Some(show_floating_pencils(
                ui.ctx(),
                screen,
                0.0,
                0.0,
                StudioOptions { toolbar_dock: ToolbarDock::Right, ..Default::default() },
                false,
                &view,
                &crate::theme::Theme::DEFAULT.tokens(),
            ));
        });
        output.textures_delta.clear();
        result.expect("pencil case rendered")
    }

    fn click(ctx: &Context, minimized: bool, pos: Pos2) -> Vec<Act> {
        for pressed in [true, false] {
            let (actions, _) = frame(
                ctx,
                minimized,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE },
                ],
            );
            if !actions.is_empty() {
                return actions;
            }
        }
        Vec::new()
    }

    #[test]
    fn launcher_case_history_and_more_grid_are_reachable_in_the_canvas() {
        let ctx = Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let (_, overlay) = frame(&ctx, true, vec![]);
        let launcher = overlay.case.unwrap();
        assert_eq!(launcher.size(), vec2(64.0, 64.0));
        assert!(launcher.center().x > SCREEN.center().x && launcher.center().y > SCREEN.center().y);
        frame(&ctx, true, vec![]);
        assert_eq!(click(&ctx, true, launcher.center()), vec![Act::ToggleTabletTools]);
        let (_, overlay) = frame(&ctx, false, vec![]);
        let case = overlay.case.unwrap();
        frame(&ctx, false, vec![]);
        let inside = case.min + vec2(CASE_PADDING, CASE_PADDING);
        assert_eq!(click(&ctx, false, inside + vec2(TARGET / 2.0, TARGET / 2.0)), vec![Act::Undo]);
        assert_eq!(click(&ctx, false, inside + vec2(TARGET * 1.5, TARGET / 2.0)), vec![Act::Redo]);
        assert_eq!(click(&ctx, false, inside + vec2(TARGET, TARGET * 1.5)), vec![Act::InkPen(0)]);
        let more = pos2(inside.x + TARGET * 1.5, case.bottom() - CASE_PADDING - TARGET * 1.5);
        assert!(click(&ctx, false, more).is_empty());
        let (_, overlay) = frame(&ctx, false, vec![]);
        let popup = overlay.popover.unwrap();
        assert!(popup.right() < case.left());
        frame(&ctx, false, vec![]);
        assert_eq!(click(&ctx, false, popup.min + vec2(50.0, 40.0)), vec![Act::InkPointer(Pointer::Write)]);
        frame(&ctx, false, vec![]);
        let close = pos2(case.center().x + TARGET / 2.0, case.bottom() - CASE_PADDING - TARGET / 2.0);
        assert_eq!(click(&ctx, false, close), vec![Act::ToggleTabletTools]);
    }

    #[test]
    fn the_face_morphs_in_one_foreground_area_and_motion_preferences_settle_it_immediately() {
        let ctx = Context::default();
        let layout = CaseLayout::new(SCREEN, 0.0, 0.0, rack::fresh().len(), ToolbarDock::Right, true).unwrap();
        for _ in 0..3 {
            assert_eq!(frame(&ctx, true, vec![]).1.case, Some(layout.launcher()));
        }
        frame(&ctx, false, vec![]);
        let face = frame(&ctx, false, vec![]).1.case.unwrap();
        assert!(face.height() > layout.launcher().height() && face.height() < layout.body().height());
        assert_eq!(face.right_bottom(), layout.launcher().right_bottom());
        assert_eq!(ctx.layer_id_at(face.center()).unwrap().id, Id::unique(CASE));
        let case_layers = ctx
            .memory(|m| m.areas().visible_layer_ids().iter().filter(|l| l.id == Id::unique(CASE) || l.id == Id::unique(edge::LAUNCHER_ID)).count());
        assert_eq!(case_layers, 1);
        let area = ctx.memory(|m| m.area_rect(Id::unique(CASE))).unwrap();
        assert!(area.expand(0.5).contains_rect(face) && face.expand(0.5).contains_rect(area));
        for _ in 0..16 {
            frame(&ctx, false, vec![]);
        }
        assert_eq!(frame(&ctx, false, vec![]).1.case, Some(layout.body()));
        frame(&ctx, true, vec![]);
        let mut face = layout.body();
        for _ in 0..5 {
            face = frame(&ctx, true, vec![]).1.case.unwrap();
        }
        assert!(face.height() > layout.launcher().height() && face.height() < layout.body().height());
        assert_eq!(ctx.layer_id_at(face.center()).unwrap().id, Id::unique(edge::LAUNCHER_ID));

        for (reduce_motion, low_power) in [(true, false), (false, true)] {
            prefs(&ctx, nocturne_engine::folio::FolioOptions { reduce_motion, low_power, ..Default::default() });
            assert_eq!(frame(&ctx, false, vec![]).1.case, Some(layout.body()));
            assert_eq!(frame(&ctx, true, vec![]).1.case, Some(layout.launcher()));
        }
    }
    #[test]
    fn left_handed_case_and_popover_mirror_inside_view() {
        let right = CaseLayout::new(SCREEN, 0.0, 0.0, rack::fresh().len(), ToolbarDock::Right, true).unwrap();
        let left = CaseLayout::new(SCREEN, 0.0, 0.0, rack::fresh().len(), ToolbarDock::Left, true).unwrap();
        assert!((left.body().left() - (SCREEN.width() - right.body().right())).abs() < 0.01);
        assert!((left.launcher().left() - (SCREEN.width() - right.launcher().right())).abs() < 0.01);
        assert!(left.popover(370.0).left() > left.body().right());
        assert!(SCREEN.contains_rect(left.popover(370.0)));
        for size in [vec2(320.0, 568.0), vec2(568.0, 242.0), vec2(460.0, 162.0)] {
            let view = Rect::from_min_size(pos2(10.0, 15.0), size);
            let layout = CaseLayout::new(view, 8.0, 6.0, rack::fresh().len(), ToolbarDock::Left, true).unwrap();
            assert!(view.contains_rect(layout.launcher()));
            assert!(view.contains_rect(layout.body()));
            assert!(view.contains_rect(layout.popover(370.0)));
        }
    }

    #[test]
    fn case_and_popover_fit_phone_portrait_and_short_landscape() {
        for (size, expected) in [
            (vec2(320.0, 568.0), RackLayout::Sleeve),
            (vec2(568.0, 242.0), RackLayout::Tray),
            (vec2(460.0, 162.0), RackLayout::ScrollingCase),
            (vec2(1280.0, 720.0), RackLayout::Sleeve),
        ] {
            let view = Rect::from_min_size(pos2(10.0, 15.0), size);
            let edge = if expected == RackLayout::Tray { ToolbarDock::Bottom } else { ToolbarDock::Right };
            let layout = CaseLayout::new(view, 8.0, 6.0, rack::fresh().len(), edge, true).unwrap();
            assert!(layout.can_expand(), "the case expands at {size:?}");
            assert!(layout.rack == expected, "the case adapts to {size:?}");
            assert!(layout.rack_extent >= TARGET);
            assert!(view.contains_rect(layout.launcher()));
            assert!(view.contains_rect(layout.body()));
            assert!(view.contains_rect(layout.popover(370.0)));
            let popup = layout.popover(370.0);
            let case = layout.body();
            assert!(!popup.intersects(case), "{size:?}: options {popup:?} keep the case {case:?} available");
        }
    }
}
