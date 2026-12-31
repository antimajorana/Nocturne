//! The compact pencil case for the borderless canvas.

use super::{draw_tool_popovers, edge, edge::LAUNCHER};
use crate::icons::{self, Icon};
use crate::ribbon::{Act, Pointer, View};
use crate::tablet_chrome::{DOCK_MARGIN, STUDIO_TARGET as TARGET, paint_studio_btn_chrome, studio_icon_btn, studio_more_btn};
use crate::tablet_nibs::paint_case_nib;
use crate::theme::{RADIUS_POPUP, Tokens};
use egui::{Context, CornerRadius, Id, Order, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use nocturne_engine::{DockRoster, DockTool, StudioOptions, ToolbarDock};
use nocturne_ink::shapes::Shape;

const CASE_WIDTH: f32 = 104.0;
const CASE_PADDING: f32 = (CASE_WIDTH - 2.0 * TARGET) / 2.0;
const POPOVER_GAP: f32 = 10.0;
const POPOVER_PADDING: f32 = 10.0;
const CASE_MIN_HEIGHT: f32 = 5.0 * TARGET + 2.0 * CASE_PADDING;
const PAGE: &str = "studio-floating-pencils-page";

/// The two independently occupied places in the canvas. Ink between them remains reachable.
#[derive(Clone, Copy, Debug, Default)]
pub struct PencilOverlay {
    pub case: Option<Rect>,
    pub popover: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    More,
    Insert,
    Nib(usize),
    Eraser,
    Shapes,
}

#[derive(Clone, Copy)]
struct CaseLayout {
    envelope: Rect,
    corner: Pos2,
    scroll_case: bool,
    rack_height: f32,
    height: f32,
    left_handed: bool,
}

impl CaseLayout {
    #[allow(clippy::cast_precision_loss)]
    fn new(view: Rect, right_clearance: f32, bottom_clearance: f32, pens: usize, left_handed: bool) -> Option<Self> {
        let envelope = Rect::from_min_max(view.min + vec2(DOCK_MARGIN, DOCK_MARGIN), view.max - vec2(DOCK_MARGIN, DOCK_MARGIN));
        if envelope.width() < LAUNCHER || envelope.height() < LAUNCHER {
            return None;
        }
        let corner = pos2(
            if left_handed {
                envelope.left()
            } else {
                (envelope.right() - right_clearance.max(0.0)).max(envelope.left() + CASE_WIDTH).min(envelope.right())
            },
            (envelope.bottom() - bottom_clearance.max(0.0)).max(envelope.top() + LAUNCHER),
        );
        let height = corner.y - envelope.top();
        let fixed_height = CASE_MIN_HEIGHT - TARGET;
        let pens_height = pens as f32 * TARGET;
        let scroll_case = height < fixed_height + TARGET.min(pens_height);
        let rack_height = if scroll_case { pens_height } else { pens_height.min(height - fixed_height) };
        Some(Self { envelope, corner, scroll_case, rack_height, height: (fixed_height + rack_height).min(height), left_handed })
    }

    fn can_expand(self) -> bool {
        self.envelope.width() >= CASE_WIDTH && self.corner.y - self.envelope.top() >= 2.0 * TARGET + 2.0 * CASE_PADDING
    }

    fn launcher(self) -> Rect {
        if self.left_handed {
            Rect::from_min_size(self.corner - vec2(0.0, LAUNCHER), vec2(LAUNCHER, LAUNCHER))
        } else {
            Rect::from_min_max(self.corner - vec2(LAUNCHER, LAUNCHER), self.corner)
        }
    }

    fn body(self) -> Rect {
        if self.left_handed {
            Rect::from_min_size(self.corner - vec2(0.0, self.height), vec2(CASE_WIDTH, self.height))
        } else {
            Rect::from_min_max(self.corner - vec2(CASE_WIDTH, self.height), self.corner)
        }
    }

    fn popover(self, height: f32) -> Rect {
        let available = if self.left_handed {
            self.envelope.right() - self.body().right() - POPOVER_GAP
        } else {
            self.body().left() - POPOVER_GAP - self.envelope.left()
        };
        let separate = available >= 3.0 * TARGET + 2.0 * POPOVER_PADDING + 8.0;
        let width = if separate { available.min(304.0) } else { self.envelope.width().min(304.0) };
        let left = if self.left_handed {
            if separate { self.body().right() + POPOVER_GAP } else { self.envelope.left() }
        } else if separate {
            self.body().left() - POPOVER_GAP - width
        } else {
            self.envelope.right() - width
        };
        let height = height.min(self.envelope.height());
        Rect::from_min_size(pos2(left, (self.corner.y - height).max(self.envelope.top())), vec2(width, height))
    }
}

/// Draws the launcher, case, and its transient page at the chosen bottom corner of the page view.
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
    let Some(layout) = CaseLayout::new(view_rect, right_clearance, bottom_clearance, pens, studio.left_handed) else {
        return (acts, overlays);
    };
    let was_expanded = !view.tablet_tools_minimized && layout.can_expand();
    let mut expanded = was_expanded;
    let mut page = ctx.data(|d| d.get_temp::<Page>(Id::unique(PAGE))).filter(|page| match *page {
        Page::Nib(i) => view.pointer == Pointer::Draw && view.nib == i && i < pens,
        Page::Eraser => view.pointer == Pointer::Erase && has_tool(roster, DockTool::Eraser),
        Page::Shapes => matches!(view.pointer, Pointer::Shape(_)) && has_tool(roster, DockTool::Shapes),
        _ => true,
    });
    let initial_page = page;
    if expanded {
        let body = layout.body();
        let before = page;
        overlays.case = Some(body);
        surface(ctx, "studio-apple-pencil-pill", body, 33, false, t, |ui| {
            let inner = body.shrink(CASE_PADDING);
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Center)), |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                if layout.scroll_case {
                    egui::ScrollArea::vertical().id_salt("short-pencil-case").max_height(inner.height() - TARGET).min_scrolled_height(TARGET).show(
                        ui,
                        |ui| {
                            draw_case(ui, layout, roster, view, t, &mut page, &mut acts);
                        },
                    );
                } else {
                    draw_case(ui, layout, roster, view, t, &mut page, &mut acts);
                }
                ui.horizontal(|ui| {
                    let (edge, tapped) = edge::dock_grip(ui, view_rect, true, t);
                    if let Some(edge) = edge {
                        page = None;
                        acts.push(Act::ToolbarDock(edge));
                    } else if tapped {
                        page = None;
                        acts.push(Act::ToggleToolSettings);
                    }
                    expanded = !edge::close_button(ui, ToolbarDock::Bottom, t);
                });
            });
        });
        // A newly requested options page may require the selected tool's action to have run first.
        if expanded
            && before == page
            && let Some(open) = page
        {
            let height = match open {
                Page::Insert => 156.0,
                Page::More => 202.0,
                Page::Shapes => 152.0,
                Page::Nib(_) => 370.0,
                Page::Eraser => 250.0,
            };
            let rect = layout.popover(height);
            overlays.popover = Some(rect);
            crate::ribbon::mark_popup_open(ctx);
            surface(ctx, "studio-floating-pencils-popover", rect, RADIUS_POPUP + 4, true, t, |ui| {
                let inner = rect.shrink(POPOVER_PADDING);
                ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                    draw_page(ui, open, roster, view, settings_open, t, &mut page, &mut acts);
                });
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
            ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !popover.contains(p) && !body.contains(p)))
        }) {
            page = None;
        }
    } else {
        let launcher = layout.launcher();
        overlays.case = Some(launcher);
        page = None;
        acts.extend(edge::launcher(ctx, view_rect, launcher, ToolbarDock::Bottom, layout.can_expand(), view, t));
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
    egui::Area::new(Id::unique(id)).order(Order::Foreground).fixed_pos(rect.min).default_size(rect.size()).movable(false).constrain(false).show(
        ctx,
        |ui| {
            ui.set_min_size(rect.size());
            let radius = CornerRadius::same(radius);
            let shadow = if popup { t.shadow_popup() } else { t.shadow_floating() };
            ui.painter().add(shadow.as_shape(rect, radius));
            ui.painter().rect(rect, radius, crate::app::folio::surface(ui.ctx(), t), Stroke::new(1.0, t.border_subtle), StrokeKind::Inside);
            show(ui);
        },
    );
}

fn has_tool(roster: DockRoster, tool: DockTool) -> bool {
    roster.shown().any(|entry| entry == tool)
}

fn toggle_page(page: &mut Option<Page>, next: Page) {
    *page = if *page == Some(next) { None } else { Some(next) };
}

fn draw_case(ui: &mut Ui, layout: CaseLayout, roster: DockRoster, view: &View<'_>, t: &Tokens, page: &mut Option<Page>, acts: &mut Vec<Act>) {
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    ui.horizontal(|ui| {
        if studio_icon_btn(ui, Icon::Undo, false, view.can_undo, crate::tl_id!("ui.undo"), t).clicked() {
            acts.push(Act::Undo);
        }
        if studio_icon_btn(ui, Icon::Redo, false, view.can_redo || view.can_ink_redo, crate::tl_id!("ui.redo"), t).clicked() {
            acts.push(Act::Redo);
        }
    });
    if has_tool(roster, DockTool::Pens) && layout.rack_height >= TARGET {
        pen_rack(ui, layout.rack_height, layout.left_handed, view, t, page, acts);
    }
    ui.horizontal(|ui| {
        if has_tool(roster, DockTool::Eraser) {
            if studio_icon_btn(ui, Icon::Eraser, view.pointer == Pointer::Erase, true, crate::tl_id!("ui.eraser"), t).clicked() {
                if view.pointer == Pointer::Erase {
                    toggle_page(page, Page::Eraser);
                } else {
                    *page = None;
                    acts.push(Act::InkPointer(Pointer::Erase));
                }
            }
        } else {
            ui.add_space(TARGET);
        }
        if has_tool(roster, DockTool::Lasso) {
            if studio_icon_btn(ui, Icon::Lasso, view.pointer == Pointer::Lasso, true, crate::tl_id!("ui.lasso_select"), t).clicked() {
                *page = None;
                acts.push(Act::InkPointer(Pointer::Lasso));
            }
        } else {
            ui.add_space(TARGET);
        }
    });
    ui.horizontal(|ui| {
        if studio_icon_btn(ui, Icon::Plus, *page == Some(Page::Insert), true, crate::tl_id!("ui.pencils.insert"), t).clicked() {
            toggle_page(page, Page::Insert);
        }
        let more = studio_more_btn(ui, *page == Some(Page::More), crate::tl_id!("ui.pencils.more"), t);
        if more.gained_focus() {
            more.scroll_to_me(None);
        }
        if more.clicked() {
            toggle_page(page, Page::More);
        }
    });
}

fn pen_rack(ui: &mut Ui, height: f32, left_handed: bool, view: &View<'_>, t: &Tokens, page: &mut Option<Page>, acts: &mut Vec<Act>) {
    ui.spacing_mut().scroll = egui::style::ScrollStyle { bar_width: 4.0, floating_allocated_width: 0.0, ..egui::style::ScrollStyle::floating() };
    egui::ScrollArea::vertical().id_salt("floating-pen-rack").max_height(height).min_scrolled_height(height).show(ui, |ui| {
        for (i, &nib) in view.rack.iter().enumerate() {
            let selected = view.pointer == Pointer::Draw && view.nib == i;
            let (rect, response) = ui.allocate_exact_size(vec2(2.0 * TARGET, TARGET), Sense::click());
            let colour = nib.colour.hex();
            let index = (i + 1).to_string();
            let label =
                crate::i18n::format_message_id("ui.dock_pen_slot", &[("tool", crate::tl!(nib.tool.label())), ("colour", &colour), ("slot", &index)]);
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, &label));
            if response.gained_focus() {
                response.scroll_to_me(None);
            }
            paint_studio_btn_chrome(ui, rect.shrink2(vec2(1.0, 3.0)), &response, selected, true, t);
            // Animate only the artwork; the full-size hit target and focus ring stay fixed.
            // egui's configured animation time also allows motion to be disabled.
            let options = crate::app::folio::options(ui.ctx());
            let animate =
                |id, value| if options.reduce_motion || options.low_power { if value { 1.0 } else { 0.0 } } else { ui.ctx().animate_bool(id, value) };
            let picked = animate(response.id.with("case-picked"), selected);
            let hover = animate(response.id.with("case-hover"), response.hovered());
            let length = 67.0 + 10.0 * picked + 6.0 * hover * (1.0 - picked);
            let nib_rect = if left_handed {
                Rect::from_min_size(pos2(rect.left() - 2.0, rect.center().y - 10.0), vec2(length, 20.0))
            } else {
                let end = pos2(rect.right() + 2.0, rect.center().y + 10.0);
                Rect::from_min_max(end - vec2(length, 20.0), end)
            };
            let direction = if left_handed { ToolbarDock::Left } else { ToolbarDock::Right };
            paint_case_nib(&ui.painter().with_clip_rect(rect), nib_rect, direction, nib, t);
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
    });
}

#[derive(Clone)]
enum TileAction {
    Command(Act),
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

#[allow(clippy::too_many_arguments)]
fn draw_page(
    ui: &mut Ui,
    open: Page,
    roster: DockRoster,
    view: &View<'_>,
    settings_open: bool,
    t: &Tokens,
    page: &mut Option<Page>,
    acts: &mut Vec<Act>,
) {
    let mut tiles = Vec::new();
    match open {
        Page::More => {
            for tool in roster.shown() {
                match tool {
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
            // Compact case layouts use this tile to keep insert tools reachable.
            tiles.push(Tile {
                active: view.finger_drawing,
                ..Tile::command(Icon::Hand, crate::tl_id!("ui.draw_with_finger"), Act::ToggleFingerDrawing)
            });
        }
        Page::Insert => {
            if has_tool(roster, DockTool::Picture) {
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
        Page::Nib(i) => {
            draw_tool_popovers(ui, view, t, ui.available_size(), &mut Some(i), false, false, acts);
            return;
        }
        Page::Eraser | Page::Shapes => {
            draw_tool_popovers(ui, view, t, ui.available_size(), &mut None, open == Page::Eraser, open == Page::Shapes, acts);
            return;
        }
    }
    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
    let room = if open == Page::More { ui.available_height() - TARGET - 6.0 } else { ui.available_height() };
    egui::ScrollArea::vertical().id_salt("grid").max_height(room).show(ui, |ui| {
        let cols = if ui.available_width() >= 3.0 * TARGET + 8.0 { 3 } else { 2 };
        let width = if cols == 3 { (ui.available_width() - 8.0) / 3.0 } else { ((ui.available_width() - 4.0) / 2.0).max(TARGET) };
        for row in tiles.chunks(cols) {
            ui.horizontal(|ui| {
                for tile in row {
                    if tile_button(ui, tile, width, t) {
                        *page = match &tile.action {
                            TileAction::Command(act) => {
                                acts.push(act.clone());
                                None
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
    });
    if open == Page::More {
        ui.separator();
        let button = egui::Button::new(crate::tl_id!("ui.tool_settings")).selected(settings_open);
        if ui.add_sized(vec2(ui.available_width(), TARGET), button).clicked() {
            acts.push(Act::ToggleToolSettings);
            *page = None;
        }
    }
}

fn tile_button(ui: &mut Ui, tile: &Tile, width: f32, t: &Tokens) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 62.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, tile.active, tile.label));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    ui.painter().rect_filled(rect, RADIUS_POPUP, t.panel);
    paint_studio_btn_chrome(ui, rect, &response, tile.active, true, t);
    let center = rect.center_top() + vec2(0.0, 19.0);
    icons::paint(ui.painter(), Rect::from_center_size(center, vec2(20.0, 20.0)), tile.icon, if tile.active { t.accent } else { t.text });
    let label = ui.painter().layout(tile.label.to_owned(), egui::FontId::proportional(11.0), t.text, width - 8.0);
    let label_top = rect.top() + 34.0;
    ui.painter().with_clip_rect(rect.shrink(2.0)).galley(pos2(rect.center().x - label.size().x * 0.5, label_top), label, t.text);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tile.label).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_ink::rack;

    const SCREEN: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(820.0, 640.0));

    fn frame(ctx: &Context, minimized: bool, events: Vec<egui::Event>) -> (Vec<Act>, PencilOverlay) {
        let mut result = None;
        let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(SCREEN), events, ..Default::default() }, |ui| {
            let rack = rack::fresh();
            let view = View { tablet_tools_minimized: minimized, rack: &rack, can_undo: true, can_redo: true, ..Default::default() };
            result = Some(show_floating_pencils(
                ui.ctx(),
                SCREEN,
                0.0,
                0.0,
                StudioOptions::default(),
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
    fn left_handed_case_and_popover_mirror_inside_view() {
        let right = CaseLayout::new(SCREEN, 0.0, 0.0, rack::fresh().len(), false).unwrap();
        let left = CaseLayout::new(SCREEN, 0.0, 0.0, rack::fresh().len(), true).unwrap();
        assert!((left.body().left() - (SCREEN.width() - right.body().right())).abs() < 0.01);
        assert!((left.launcher().left() - (SCREEN.width() - right.launcher().right())).abs() < 0.01);
        assert!(left.popover(370.0).left() > left.body().right());
        assert!(SCREEN.contains_rect(left.popover(370.0)));
        for size in [vec2(320.0, 568.0), vec2(568.0, 242.0), vec2(460.0, 162.0)] {
            let view = Rect::from_min_size(pos2(10.0, 15.0), size);
            let layout = CaseLayout::new(view, 8.0, 6.0, rack::fresh().len(), true).unwrap();
            assert!(view.contains_rect(layout.launcher()));
            assert!(view.contains_rect(layout.body()));
            assert!(view.contains_rect(layout.popover(370.0)));
        }
    }

    #[test]
    fn case_and_popover_fit_phone_portrait_and_short_landscape() {
        for size in [vec2(320.0, 568.0), vec2(568.0, 242.0), vec2(460.0, 162.0), vec2(1280.0, 720.0)] {
            let view = Rect::from_min_size(pos2(10.0, 15.0), size);
            let layout = CaseLayout::new(view, 8.0, 6.0, rack::fresh().len(), false).unwrap();
            assert!(layout.can_expand());
            assert!(layout.rack_height >= TARGET);
            assert!(view.contains_rect(layout.launcher()));
            assert!(view.contains_rect(layout.body()));
            assert!(view.contains_rect(layout.popover(370.0)));
            assert!(layout.popover(370.0).right() < layout.body().left());
        }
    }
}
