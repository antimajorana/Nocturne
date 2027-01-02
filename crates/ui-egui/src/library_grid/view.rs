//! Responsive Studio library layout. A compact drawer and the fixed sidebar use the same controls.

use super::page_menu::PageMenu;
use super::{
    FAVOURITES_ROW, ImportKind, LIBRARY_SEARCH_FIELD, LibraryGrid, LibraryOut, LibraryScope, NARROW_BREAKPOINT, NewPageMode, pick_import_file,
};
use crate::icons::{self, Icon};
use crate::library_thumbs::{
    CARD_GAP, LibraryAction, PageCardEvent, SidebarIcon, card_grid_metrics, collect_pages, dots_button, draw_page_card, find_node, page_count,
    resolve_recents, resolve_search_cards, resolve_section_parent_for_path, sidebar_pill, sidebar_surface, target_section_for_path,
};
use crate::ribbon::Act;
use crate::theme::{Tokens, mix, readable_on};
use egui::{Align, Align2, Color32, FontId, Id, Key, Layout, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use nocturne_engine::{LibraryView, Output, Params, Session};
use nocturne_model::NodeKind;
use nocturne_store::tree::Node;
use std::path::{Path, PathBuf};

const SIDEBAR_WIDTH: f32 = 248.0;
const TARGET: f32 = 44.0;
const ACTION_GAP: f32 = 8.0;
const CONTROL_FONT: f32 = 14.5;
const SIDEBAR_TOGGLE: &str = "studio-library-sidebar-toggle";
const DRAWER: &str = "studio-library-drawer";
const DRAWER_OPEN: &str = "studio-library-drawer-button";
const DRAWER_CLOSE: &str = "studio-library-drawer-close";

impl LibraryGrid {
    pub fn show(&mut self, ui: &mut Ui, session: &mut Session, t: &Tokens, sync_busy: bool, sync_configured: bool) -> LibraryOut {
        let mut out = LibraryOut::default();
        self.sync_tree_state(session, &mut out);
        let recents = resolve_recents(session.root(), session.tree(), &self.recent_pages);
        let favourites = session.favourite_pages();
        let folder_counts = (recents.len(), favourites.len());
        let full = ui.available_rect_before_wrap();
        let compact = full.width() < NARROW_BREAKPOINT;
        if !compact {
            self.drawer_open = false;
            self.drawer_focus_pending = false;
        }
        let sidebar = (!compact && !self.sidebar_collapsed).then(|| {
            let width = (full.width() * 0.22).clamp(196.0, SIDEBAR_WIDTH);
            full.with_max_x(full.min.x + width)
        });
        if let Some(id) = self.restore_page_menu_focus.take() {
            let favourites_row = Id::unique(("library-pill", Path::new(FAVOURITES_ROW)));
            let focus = if id == favourites_row && sidebar.is_none() { Id::unique(if compact { DRAWER_OPEN } else { SIDEBAR_TOGGLE }) } else { id };
            ui.memory_mut(|memory| memory.request_focus(focus));
        }
        let main = sidebar.map_or(full, |left| full.with_min_x(left.max.x));
        ui.painter().rect_filled(full, 0.0, t.editor);
        if let Some(left) = sidebar {
            self.sidebar(ui, session, folder_counts, left, t, false, &mut out);
        }
        let drawer = compact && self.drawer_open;
        let ctx = ui.ctx().clone();
        let area = egui::Area::new(Id::unique(DRAWER)).order(egui::Order::Foreground).fixed_pos(full.min).constrain(false).movable(false);
        if drawer {
            ctx.memory_mut(|m| m.set_modal_layer(area.layer()));
        }
        let screen = (main, compact, sync_busy, sync_configured);
        ui.add_enabled_ui(!drawer, |ui| self.pages(ui, session, (&recents, &favourites), screen, t, &mut out));

        if compact && self.drawer_open {
            let layer = area.layer();
            let may_close =
                !ctx.any_popup_open() && !egui::Popup::is_any_open(&ctx) && ctx.memory(|m| m.top_modal_layer().is_none_or(|top| top == layer));
            let mut close = may_close && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
            area.show(&ctx, |ui| {
                ui.set_clip_rect(full);
                ui.set_min_size(full.size());
                let width = SIDEBAR_WIDTH.min((full.width() - 36.0).max(1.0));
                let left = full.with_max_x(full.min.x + width);
                let scrim = full.with_min_x(left.max.x);
                ui.painter().rect_filled(scrim, 0.0, t.scrim);
                if ui.interact(scrim, Id::unique("studio-library-drawer-scrim"), Sense::CLICK | Sense::DRAG).clicked() {
                    close = true;
                }
                self.sidebar(ui, session, folder_counts, left, t, true, &mut out);
            });
            if close || out.new_notebook || out.new_section_in.is_some() || !out.ribbon_acts.is_empty() || !out.actions.is_empty() {
                self.drawer_open = false;
            }
            if !self.drawer_open || !drawer {
                // The opening frame measures the overlay with its controls disabled.
                // Wait for the next pass so the focus target can accept a key.
                self.drawer_focus_pending = true;
                ctx.request_repaint();
            } else if std::mem::take(&mut self.drawer_focus_pending) {
                ctx.memory_mut(|m| m.request_focus(Id::unique(DRAWER_CLOSE)));
            }
        } else if std::mem::take(&mut self.drawer_focus_pending) {
            ctx.memory_mut(|m| m.request_focus(Id::unique(DRAWER_OPEN)));
        }
        if let Some((pages, section)) = ctx.data_mut(|d| d.remove_temp::<(Vec<PathBuf>, PathBuf)>(Id::unique("library-page-drop"))) {
            out.move_pages_to = Some((pages, section));
            self.selected_pages.clear();
            self.selecting_pages = false;
        }
        if let Some((path, _title)) = ctx.data_mut(|d| d.remove_temp::<(PathBuf, String)>(Id::unique("library-edit-cover")))
            && let Some(node) = find_node(session.tree(), &path)
        {
            self.open_cover_editor(node, &session.settings);
        }
        self.show_cover_editor(&ctx, &session.settings, t);
        self.show_page_menu(&ctx, session, t, &mut out);
        out
    }

    fn sidebar(
        &mut self,
        ui: &mut Ui,
        session: &Session,
        (recent_count, favourite_count): (usize, usize),
        rect: Rect,
        t: &Tokens,
        drawer: bool,
        out: &mut LibraryOut,
    ) {
        let tree = session.tree();
        let surface = sidebar_surface(t);
        let divider = mix(surface, t.border_subtle, 0.54);
        ui.painter().rect_filled(rect, 0.0, surface);
        ui.painter().line_segment([rect.right_top(), rect.right_bottom()], Stroke::new(1.0, divider));
        let pad = 12.0_f32.min(rect.width() * 0.1);
        let notebook = action_width(ui, crate::tl_id!("ui.new_notebook"), None);
        let section = action_width(ui, crate::tl_id!("ui.new_section_button"), None);
        let side_by_side = 2.0 * notebook.max(section) + ACTION_GAP <= rect.width() - 2.0 * pad;
        let footer_height = if side_by_side { TARGET + 2.0 * pad } else { 2.0 * TARGET + ACTION_GAP + 2.0 * pad };
        // In a short landscape window, the footer scrolls with the sidebar so creation stays reachable.
        let fixed_footer = rect.height() > footer_height + 175.0;
        let split = if fixed_footer { rect.max.y - footer_height } else { rect.max.y };
        let body = rect.with_max_y(split).shrink2(vec2(pad, pad));
        ui.scope_builder(egui::UiBuilder::new().id_salt("studio-library-sidebar").max_rect(body), |ui| {
            ui.set_clip_rect(body.intersect(ui.clip_rect()));
            ui.set_width(body.width());
            egui::ScrollArea::vertical().id_salt("studio-library-tree-scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = TARGET;
                ui.spacing_mut().item_spacing.y = 0.0;
                if drawer {
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), TARGET), Layout::right_to_left(Align::Center), |ui| {
                        let name = crate::tl_id!("ui.close");
                        let response = control_at(ui, name, None, ui.available_width().min(64.0), false, t, Some(Id::unique(DRAWER_CLOSE)));
                        if response.clicked() {
                            self.drawer_open = false;
                        }
                    });
                }
                ui.add_space(if drawer { 4.0 } else { 14.0 });
                let views = [
                    ("__recents__", crate::tl_id!("ui.library_recents"), recent_count, SidebarIcon::Icon(Icon::Clock), LibraryScope::Recents),
                    (FAVOURITES_ROW, crate::tl_id!("ui.library.favourites"), favourite_count, SidebarIcon::Star, LibraryScope::Favourites),
                ];
                for (id, name, count, icon, scope) in views {
                    let active = self.search_query.trim().is_empty() && self.scope.as_ref() == Some(&scope);
                    if sidebar_pill(ui, (Path::new(id), name, Some(count)), icon, (active, 0, None), None, t, &mut out.actions).0 {
                        self.clear_search();
                        self.scope = Some(scope);
                        if drawer {
                            self.drawer_open = false;
                        }
                    }
                }
                let deleted = (Path::new("__deleted__"), crate::tl_id!("ui.trash"), None);
                if sidebar_pill(ui, deleted, SidebarIcon::Icon(Icon::RecycleBin), (false, 0, None), None, t, &mut out.actions).0 {
                    out.ribbon_acts.push(Act::RecycleBin);
                }
                if !session.saved_searches().is_empty() {
                    let active = session.saved_search_index(&self.search_query);
                    sidebar_heading(ui, crate::tl_id!("ui.library.saved_searches"), t);
                    for (index, query) in session.saved_searches().iter().enumerate() {
                        let id = format!("__saved_search_{index}__");
                        let row = (Path::new(&id), query.as_str(), None);
                        let layout = (active == Some(index), 0, None);
                        if sidebar_pill(ui, row, SidebarIcon::Icon(Icon::Search), layout, None, t, &mut out.actions).0 {
                            // Even an already-active collection reruns its search so
                            // external changes and moved pages appear immediately.
                            self.clear_search();
                            self.search_query.clone_from(query);
                            self.drawer_open = false;
                            ui.ctx().request_repaint();
                        }
                    }
                }
                if !tree.is_empty() {
                    sidebar_heading(ui, crate::tl_id!("ui.notebooks"), t);
                    tree.iter().for_each(|node| self.tree_row(ui, node, 0, drawer, t, &mut out.actions));
                }
                if !fixed_footer {
                    ui.add_space(12.0);
                    self.create_notebook_controls(ui, tree, false, t, out);
                }
            });
        });
        if fixed_footer {
            ui.painter().line_segment([pos2(rect.min.x, split), pos2(rect.max.x, split)], Stroke::new(1.0, divider));
            let footer = rect.with_min_y(split).shrink2(vec2(pad, pad));
            ui.scope_builder(egui::UiBuilder::new().id_salt("studio-library-bottom").max_rect(footer), |ui| {
                ui.set_clip_rect(footer.intersect(ui.clip_rect()));
                ui.set_width(footer.width());
                self.create_notebook_controls(ui, tree, side_by_side, t, out);
            });
        }
    }

    fn create_notebook_controls(&self, ui: &mut Ui, tree: &[Node], side_by_side: bool, t: &Tokens, out: &mut LibraryOut) {
        let mut buttons = |ui: &mut Ui| {
            let width = if side_by_side { (ui.available_width() - ACTION_GAP) * 0.5 } else { ui.available_width() };
            if control(ui, crate::tl_id!("ui.new_notebook"), None, width, true, t).clicked() {
                out.new_notebook = true;
            }
            if control(ui, crate::tl_id!("ui.new_section_button"), None, width, true, t).clicked() {
                if let Some(parent) = resolve_section_parent_for_path(tree, self.scope_node_path()) {
                    out.new_section_in = Some(parent);
                } else {
                    out.new_notebook = true;
                }
            }
        };
        if side_by_side {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = ACTION_GAP;
                buttons(ui);
            });
        } else {
            ui.spacing_mut().item_spacing.y = ACTION_GAP;
            buttons(ui);
        }
    }

    fn tree_row(&mut self, ui: &mut Ui, node: &Node, depth: usize, drawer: bool, t: &Tokens, actions: &mut Vec<LibraryAction>) {
        if node.info.kind == NodeKind::Page {
            return;
        }
        let has_children = node.children.iter().any(|child| child.info.kind != NodeKind::Page);
        let expanded = self.expanded.contains(&node.path);
        let active = self.search_query.trim().is_empty() && self.scope_node_path() == Some(node.path.as_path());
        let row = (node.path.as_path(), node.info.title.as_str(), Some(page_count(node)));
        let layout = (active, depth, has_children.then_some(expanded));
        let colour = node.info.color.map(|c| {
            let (r, g, b) = c.rgb(t.is_dark());
            egui::Color32::from_rgb(r, g, b)
        });
        let icon = match node.info.kind {
            NodeKind::Notebook => SidebarIcon::Notebook(colour),
            NodeKind::SectionGroup => SidebarIcon::Coloured(Icon::Folder, colour),
            NodeKind::Section | NodeKind::Page => SidebarIcon::Coloured(Icon::Page, colour),
        };
        let (select, disclose) = sidebar_pill(ui, row, icon, layout, Some((node.info.kind, node.count(), node.info.color)), t, actions);
        if disclose {
            if !self.expanded.remove(&node.path) {
                self.expanded.insert(node.path.clone());
            }
        } else if select {
            self.clear_search();
            self.scope = Some(LibraryScope::Node(node.path.clone()));
            if has_children {
                self.expanded.insert(node.path.clone());
            }
            if drawer {
                self.drawer_open = false;
            }
        }
        if has_children && self.expanded.contains(&node.path) {
            for child in &node.children {
                self.tree_row(ui, child, depth + 1, drawer, t, actions);
            }
        }
    }

    fn pages(
        &mut self,
        ui: &mut Ui,
        session: &mut Session,
        lists: (&[(PathBuf, String)], &[(PathBuf, String)]),
        (rect, compact, sync_busy, sync_configured): (Rect, bool, bool, bool),
        t: &Tokens,
        out: &mut LibraryOut,
    ) {
        let mut preference = None;
        let gutter: f32 = if compact { 16.0 } else { 34.0 };
        let content = rect.shrink2(vec2(gutter.min(rect.width() * 0.1), 0.0));
        let scope_node = self.scope_node_path().and_then(|path| find_node(session.tree(), path));
        let title = match &self.scope {
            Some(LibraryScope::Favourites) => crate::tl_id!("ui.library.favourites"),
            _ => scope_node.map_or(crate::tl_id!("ui.library_recents"), |node| node.info.title.as_str()),
        }
        .to_owned();
        let parents = scope_node.and_then(|node| node.path.parent()).map_or_else(String::new, |path| breadcrumb(session.tree(), path));
        let target = target_section_for_path(session.tree(), self.scope_node_path());

        ui.scope_builder(egui::UiBuilder::new().id_salt("studio-library-right").max_rect(content), |ui| {
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            ui.set_width(content.width());
            egui::ScrollArea::vertical().id_salt("studio-library-cards-scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(if compact { 10.0 } else { 22.0 });
                let searching = !self.search_query.trim().is_empty();
                let notebook = (!searching)
                    .then(|| self.scope_node_path().and_then(|path| find_node(session.tree(), path)))
                    .flatten()
                    .filter(|node| node.info.kind == NodeKind::Notebook);
                if compact || ui.available_width() < 410.0 {
                    let inline_search = ui.available_width() >= 2.0 * TARGET + 2.0 * ACTION_GAP + 96.0;
                    ui.horizontal(|ui| self.toolbar(ui, compact, inline_search, (sync_busy, sync_configured), t, out));
                    if !inline_search {
                        self.search(ui, ui.available_width(), t);
                    }
                    ui.add_space(13.0);
                    if let Some(node) = notebook.filter(|_| self.search_query.trim().is_empty()) {
                        self.notebook_cover(ui, node, &session.settings, t);
                    } else {
                        draw_heading(ui, &title, &parents, !self.search_query.trim().is_empty(), compact, t);
                    }
                } else {
                    ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        let toolbar_width = (ui.available_width() * 0.47).clamp(220.0, 380.0);
                        let title_width = (ui.available_width() - toolbar_width - 16.0).max(1.0);
                        ui.allocate_ui_with_layout(vec2(title_width, TARGET), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(title_width);
                            if let Some(node) = notebook {
                                self.notebook_cover(ui, node, &session.settings, t);
                            } else {
                                draw_heading(ui, &title, &parents, searching, false, t);
                            }
                        });
                        ui.allocate_ui_with_layout(vec2(toolbar_width, TARGET), Layout::left_to_right(Align::Center), |ui| {
                            self.toolbar(ui, compact, true, (sync_busy, sync_configured), t, out);
                        });
                    });
                }

                let results = self.search_results(session);
                let searching = results.is_some();
                let (cards, context) = self.cards(session, lists, results.as_deref().map(|hits| &hits[..hits.len().min(100)]));
                if results.as_ref().is_some_and(|hits| hits.len() > 100) {
                    ui.colored_label(t.muted, crate::tl_id!("ui.research.concept_limit"));
                }
                ui.add_space(if compact { 10.0 } else { 14.0 });
                let show_actions = !searching && !self.selecting_pages;
                let inline = show_actions && ui.available_width() >= 555.0;
                if show_actions && !inline {
                    page_actions(ui, &target, t, out);
                    ui.add_space(8.0);
                }
                ui.horizontal_wrapped(|ui| {
                    if inline {
                        page_actions(ui, &target, t, out);
                    }

                    if searching && !self.selecting_pages {
                        let query = self.search_query.trim();
                        let existing = session.saved_search_index(query).and_then(|index| session.saved_searches().get(index));
                        let saved = existing.is_some();
                        let can_save = Session::valid_saved_search(query) && session.saved_searches().len() < Session::MAX_SAVED_SEARCHES;
                        if saved || can_save {
                            let label = if saved { crate::tl_id!("ui.library.remove_search") } else { crate::tl_id!("ui.library.save_search") };
                            if selection_button(ui, t, label).clicked() {
                                // Use the canonical spelling for removal, even when
                                // the field contains a differently spaced query.
                                let query = existing.map_or(query, String::as_str);
                                preference =
                                    Some(("search.saved", Params::from([("q".into(), query.into()), ("enabled".into(), (!saved).to_string())])));
                            }
                        } else {
                            ui.colored_label(t.muted, crate::tl_id!("ui.library.search_limit"));
                        }
                    }
                    let label =
                        if self.selecting_pages { crate::tl_id!("ui.library.cancel_selection") } else { crate::tl_id!("ui.library.select_pages") };
                    if (self.selecting_pages || !cards.is_empty()) && selection_button(ui, t, label).clicked() {
                        self.selecting_pages = !self.selecting_pages;
                        self.selected_pages.clear();
                    }
                    if self.selecting_pages && !cards.is_empty() {
                        let all = cards.iter().all(|&(path, _)| self.selected_pages.contains_key(path));
                        let select = if all { crate::tl_id!("ui.library.deselect_shown") } else { crate::tl_id!("ui.library.select_shown") };
                        if selection_button(ui, t, select).clicked() {
                            if all {
                                for &(path, _) in &cards {
                                    self.selected_pages.remove(path);
                                }
                            } else {
                                let ids = session.open_page_ids();
                                for &(path, _) in &cards {
                                    let Some(id) = ids.get(path.as_path()) else {
                                        self.selected_pages.clear();
                                        out.notice = Some(crate::tl_id!("ui.library.selection_changed").into());
                                        break;
                                    };
                                    self.selected_pages.insert(path.clone(), (*id).to_owned());
                                }
                            }
                        }
                    }
                    if self.selecting_pages && !self.selected_pages.is_empty() {
                        let count = self.selected_pages.len();
                        ui.label(crate::i18n::format_message_id("ui.library.selected_count", &[("count", &count.to_string())]));
                        let marked = lists.1.iter().filter(|(path, _)| self.selected_pages.contains_key(path)).count();
                        let add = marked < count;
                        let label = if add { crate::tl_id!("ui.library.add_favourite") } else { crate::tl_id!("ui.library.remove_favourite") };
                        if selection_button(ui, t, label).clicked() {
                            if let Ok(paths) = serde_json::to_string(&Self::selection_paths(&self.selected_pages)) {
                                preference = Some(("page.favourite", Params::from([("paths".into(), paths), ("enabled".into(), add.to_string())])));
                            } else {
                                out.notice = Some(crate::tl_id!("ui.library.selection_changed").into());
                            }
                        }
                        if selection_button(ui, t, crate::tl_id!("ui.library.move_to_section")).clicked() {
                            out.batch_move = Self::selection_paths(&self.selected_pages);
                            self.selected_pages.clear();
                            self.selecting_pages = false;
                        }
                        if selection_button(ui, t, crate::tl_id!("ui.library.duplicate_selected")).clicked() {
                            out.batch_duplicate = Self::selection_paths(&self.selected_pages);
                            self.selected_pages.clear();
                            self.selecting_pages = false;
                        }
                        if selection_button(ui, t, crate::tl_id!("ui.library.delete_selected")).clicked() {
                            out.batch_delete = Self::selection_paths(&self.selected_pages);
                            self.selected_pages.clear();
                            self.selecting_pages = false;
                        }
                        if !searching
                            && let Some(section) =
                                self.scope_node_path().and_then(|path| find_node(session.tree(), path)).filter(|n| n.info.kind == NodeKind::Section)
                            && self.selected_pages.keys().any(|page| page.parent() != Some(&section.path))
                            && selection_button(ui, t, crate::tl_id!("ui.library.move_here")).clicked()
                        {
                            out.move_pages_to = Some((Self::selection_paths(&self.selected_pages), section.path.clone()));
                            self.selected_pages.clear();
                            self.selecting_pages = false;
                        }
                    }
                });
                ui.add_space(if compact { 16.0 } else { 24.0 });
                if cards.is_empty() {
                    let text = if searching {
                        crate::tl_id!("ui.no_pages_match")
                    } else if session.tree().is_empty() {
                        crate::tl_id!("ui.no_notebooks_yet_use_new_notebook")
                    } else if matches!(self.scope, Some(LibraryScope::Recents)) {
                        crate::tl_id!("ui.library_no_recent_pages")
                    } else if matches!(self.scope, Some(LibraryScope::Favourites)) {
                        crate::tl_id!("ui.library.no_favourites")
                    } else {
                        crate::tl_id!("ui.no_pages_in_this_section_yet")
                    };
                    ui.label(RichText::new(text).size(15.0).color(t.muted));
                    if compact && !self.drawer_open && session.tree().is_empty() && !searching {
                        ui.add_space(8.0);
                        if control(ui, crate::tl_id!("ui.new_notebook"), Some(Icon::Plus), 155.0, true, t).clicked() {
                            out.new_notebook = true;
                        }
                    }
                }
                self.card_rows(ui, session, &cards, lists.1, context, t, out);
                ui.add_space(12.0);
            });
        });
        if let Some((id, params)) = preference {
            match session.run(id, &params) {
                Ok(_) => {
                    self.selected_pages.clear();
                    self.selecting_pages = false;
                    ui.ctx().request_repaint();
                }
                Err(error) => {
                    out.notice = Some(crate::i18n::format_message_id("ui.could_not_complete_the_action_error", &[("error", &error.to_string())]));
                }
            }
        }
    }

    fn card_rows(
        &mut self,
        ui: &mut Ui,
        session: &Session,
        cards: &[(&PathBuf, &str)],
        favourites: &[(PathBuf, String)],
        context: bool,
        t: &Tokens,
        out: &mut LibraryOut,
    ) {
        let (columns, card_size, preview_height) = card_grid_metrics(ui.available_width());
        let row_height = card_size.y + CARD_GAP;
        let rows = cards.len().div_ceil(columns);
        let origin = ui.next_widget_position().y;
        let viewport = ui.clip_rect();
        let visible_first = (((viewport.min.y - origin) / row_height).floor() as usize).min(rows);
        let visible_end = (((viewport.max.y - origin) / row_height).ceil() as usize).clamp(visible_first, rows);
        // Keep one row on either side available for Tab without loading its previews.
        let first = visible_first.saturating_sub(1);
        let end = visible_end.saturating_add(1).min(rows);
        let mut thumbnail_budget = if crate::app::folio::options(ui.ctx()).low_power { 1 } else { 3 };
        let mut pending_thumbnails = false;
        self.thumbs.set_visible_window((end - first) * columns);
        // Membership is already resolved for open pages. Avoid walking the full
        // notebook tree again for each visible card when scrolled deep into a section.
        let favourite_paths: std::collections::HashSet<_> = favourites.iter().map(|(dir, _)| dir).collect();
        // Account for skipped rows in the scroll height without laying out their widgets or loading previews.
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(first as f32 * row_height);
            for row in cards[(first * columns).min(cards.len())..(end * columns).min(cards.len())].chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = CARD_GAP;
                    for &(dir, name) in row {
                        let card_rect = Rect::from_min_size(ui.next_widget_position(), card_size);
                        let visible = ui.is_rect_visible(card_rect);
                        let preview_rect = card_rect.with_max_y(card_rect.min.y + preview_height);
                        let page_selected = self.selected_pages.contains_key(dir);
                        let selected = page_selected || self.page_menu.as_ref().is_some_and(|menu| menu.path == *dir);
                        let (thumb, favourite, location) = if visible {
                            super::transition::card(ui.ctx(), dir, preview_rect);
                            if self.thumbs.needs_work(dir, name) {
                                if thumbnail_budget > 0 {
                                    self.thumbs.get_or_build(dir, name);
                                    thumbnail_budget -= 1;
                                } else {
                                    pending_thumbnails = true;
                                }
                            }
                            let favourite = favourite_paths.contains(dir);
                            let location = if context { dir.parent().map(|path| breadcrumb(session.tree(), path)) } else { None };
                            (self.thumbs.cached(dir), favourite, location)
                        } else {
                            (None, false, None)
                        };
                        match draw_page_card(
                            ui,
                            (dir, name, location.as_deref(), favourite),
                            thumb,
                            (card_size, preview_height),
                            (t, selected, self.selecting_pages),
                            || if self.selecting_pages && page_selected { Self::selection_paths(&self.selected_pages) } else { vec![dir.clone()] },
                        ) {
                            Some(PageCardEvent::Open) => {
                                super::transition::begin(ui.ctx(), dir, preview_rect);
                                out.open_page = Some(dir.clone());
                            }
                            Some(PageCardEvent::Menu(anchor)) => self.page_menu = Some(PageMenu::new(dir.clone(), anchor, false)),
                            Some(PageCardEvent::Preview(anchor)) => self.page_menu = Some(PageMenu::new(dir.clone(), anchor, true)),
                            Some(PageCardEvent::Select) if self.selected_pages.contains_key(dir) => {
                                self.selected_pages.remove(dir);
                            }
                            Some(PageCardEvent::Select) => {
                                if let Some(node) = find_node(session.tree(), dir).filter(|n| n.info.kind == NodeKind::Page) {
                                    self.selected_pages.insert(dir.clone(), node.info.id.clone());
                                } else {
                                    out.notice = Some(crate::tl_id!("ui.library.selection_changed").into());
                                }
                            }
                            None => {}
                        }
                    }
                });
                ui.add_space(CARD_GAP);
            }
            ui.add_space(rows.saturating_sub(end) as f32 * row_height);
        });
        if pending_thumbnails {
            ui.ctx().request_repaint();
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, compact: bool, inline_search: bool, sync: (bool, bool), t: &Tokens, out: &mut LibraryOut) {
        ui.spacing_mut().item_spacing.x = ACTION_GAP;
        if compact {
            let name = crate::tl_id!("ui.notebooks");
            let maximum = ui.available_width() - 2.0 * ACTION_GAP - TARGET - 118.0;
            let width = action_width(ui, name, Some(Icon::Bars));
            let width = if maximum >= width { width } else { TARGET };
            if control_at(ui, name, Some(Icon::Bars), width, false, t, Some(Id::unique(DRAWER_OPEN))).clicked() {
                self.drawer_open = true;
            }
        } else {
            self.sidebar_toggle(ui, t);
        }
        if inline_search {
            self.search(ui, (ui.available_width() - TARGET - ACTION_GAP).max(1.0), t);
        }
        more_menu(ui, sync.0, sync.1, self.can_reopen, t, out);
    }

    fn sidebar_toggle(&mut self, ui: &mut Ui, t: &Tokens) {
        let label =
            if self.sidebar_collapsed { crate::tl_id!("ui.show_the_notebooks_again") } else { crate::tl_id!("ui.show_or_hide_the_notebooks_column") };
        let response = control_at(ui, label, Some(Icon::Bars), TARGET, false, t, Some(Id::unique(SIDEBAR_TOGGLE)));
        if response.clicked() {
            self.sidebar_collapsed = !self.sidebar_collapsed;
            ui.ctx().request_repaint();
        }
    }

    fn search_results(&mut self, session: &mut Session) -> Option<std::sync::Arc<[(PathBuf, String)]>> {
        let query = self.search_query.trim();
        if !query.is_empty() {
            if query != self.last_searched {
                let params = Params::from([("q".to_string(), query.to_owned()), ("limit".to_string(), "101".to_string())]);
                let hits = match session.run("search.query", &params) {
                    Ok(Output::Hits(hits)) => hits.into_iter().map(|hit| hit.path).collect(),
                    _ => Vec::new(),
                };
                self.search_cards = resolve_search_cards(session.tree(), &hits).into();
                self.last_searched = query.to_string();
            }
            return Some(self.search_cards.clone());
        }
        // Backspace can clear the field without invoking the clear button.
        // Pasting the same phrase again must refresh the results too.
        if !self.last_searched.is_empty() {
            self.last_searched.clear();
            self.search_cards = Default::default();
        }
        None
    }

    fn cards<'a>(
        &self,
        session: &'a Session,
        (recents, favourites): (&'a [(PathBuf, String)], &'a [(PathBuf, String)]),
        search: Option<&'a [(PathBuf, String)]>,
    ) -> (Vec<(&'a PathBuf, &'a str)>, bool) {
        let saved = search.or(match self.scope {
            Some(LibraryScope::Recents) => Some(recents),
            Some(LibraryScope::Favourites) => Some(favourites),
            _ => None,
        });
        if let Some(saved) = saved {
            return (saved.iter().map(|(dir, title)| (dir, title.as_str())).collect(), true);
        }
        let mut cards = Vec::new();
        let mut context = false;
        if let Some(node) = self.scope_node_path().and_then(|p| find_node(session.tree(), p)) {
            collect_pages(node, &mut cards);
            context = node.info.kind != NodeKind::Section;
        }
        (cards, context)
    }

    fn search(&mut self, ui: &mut Ui, width: f32, t: &Tokens) {
        let (_, bounds) = ui.allocate_space(vec2(width, TARGET));
        let has_query = !self.search_query.is_empty();
        let has_icon = bounds.width() >= 96.0;
        let field = bounds.shrink2(vec2(0.0, 3.0));
        let surface = mix(t.editor, t.sidebar, 0.54);
        let painter = ui.painter_at(bounds);
        painter.rect_filled(field, t.radius(10), surface);
        if has_icon {
            let icon = Rect::from_center_size(pos2(bounds.min.x + 19.0, bounds.center().y), vec2(17.0, 17.0));
            icons::paint(&painter, icon, Icon::Search, readable_on(t.muted, surface, 3.0, t.is_dark()));
        }
        let id = Id::unique(LIBRARY_SEARCH_FIELD);
        let clear_width = if has_query { TARGET.min(bounds.width() * 0.43) } else { 0.0 };
        let left_pad = if has_icon { 34.0 } else { 8.0 };
        let edit_max = bounds.max.x - clear_width - 6.0_f32.min(bounds.width() * 0.1);
        let edit_min = (bounds.min.x + left_pad).min(bounds.center().x).min(edit_max);
        let edit_rect = bounds.with_min_x(edit_min).with_max_x(edit_max);
        let leading = ui.interact(bounds.with_max_x(edit_min), Id::unique("studio-library-search-leading"), Sense::CLICK);
        if leading.clicked() {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let mut edit_ui = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect).layout(Layout::left_to_right(Align::Center)));
        edit_ui.set_clip_rect(edit_rect.intersect(ui.clip_rect()));
        let edit = egui::TextEdit::singleline(&mut self.search_query)
            .id(id)
            .hint_text(crate::tl_id!("ui.search_all_pages"))
            .text_color(readable_on(t.text, surface, 4.5, t.is_dark()))
            .font(FontId::proportional(CONTROL_FONT))
            .vertical_align(Align::Center)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(edit_rect.width().max(1.0))
            .min_size(vec2(0.0, TARGET));
        let response = edit_ui.add(edit);
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        if response.has_focus() {
            painter.rect_stroke(field, t.radius(10), Stroke::new(2.0, t.accent_text), StrokeKind::Inside);
        }
        if has_query {
            let clear_rect = bounds.with_min_x(bounds.max.x - clear_width);
            let id_clear = Id::unique("studio-library-clear-search");
            let clear = ui.interact(clear_rect, id_clear, Sense::click());
            let name = crate::tl_id!("ui.library_clear_search");
            clear.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, clear.enabled(), name));
            let ink = readable_on(t.muted, surface, 4.5, t.is_dark());
            let mark = Rect::from_center_size(clear_rect.center(), vec2(8.0, 8.0));
            let stroke = Stroke::new(1.5, ink);
            let highlight = Rect::from_center_size(clear_rect.center(), vec2(26.0, 26.0));
            if clear.hovered() || clear.is_pointer_button_down_on() {
                painter.rect_filled(highlight, t.radius(7), t.row_hover);
            }
            painter.line_segment([mark.left_top(), mark.right_bottom()], stroke);
            painter.line_segment([mark.right_top(), mark.left_bottom()], stroke);
            if clear.has_focus() {
                painter.rect_stroke(highlight, t.radius(7), Stroke::new(2.0, t.accent_text), StrokeKind::Inside);
            }
            if clear.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(name).clicked() {
                self.clear_search();
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
    }
}

fn sidebar_heading(ui: &mut Ui, title: &str, t: &Tokens) {
    ui.add_space(17.);
    ui.horizontal(|ui| {
        ui.add_space(8.);
        let ink = readable_on(t.muted, sidebar_surface(t), 4.5, t.is_dark());
        ui.add(egui::Label::new(RichText::new(title).strong().size(13.).color(ink)).truncate());
    });
    ui.add_space(5.);
}

fn draw_heading(ui: &mut Ui, title: &str, parents: &str, searching: bool, compact: bool, t: &Tokens) {
    if !searching && !parents.is_empty() {
        ui.add(egui::Label::new(RichText::new(parents).size(13.0).color(t.muted)).truncate());
    }
    let title = if searching { crate::tl_id!("ui.library_search_results") } else { title };
    let family = crate::fonts::folio_title_family(ui.ctx());
    let font = FontId::new(if compact { 29.0 } else { 35.0 }, family);
    let mut job = egui::text::LayoutJob::simple(title.to_owned(), font, t.strong, ui.available_width());
    job.wrap.max_rows = 2;
    job.wrap.break_anywhere = true;
    ui.add(egui::Label::new(job).wrap().selectable(false)).on_hover_text(title);
}

pub(crate) fn breadcrumb(tree: &[Node], path: &Path) -> String {
    let labels: Vec<_> = path.ancestors().filter_map(|ancestor| find_node(tree, ancestor).map(|node| node.info.title.as_str())).collect();
    labels.into_iter().rev().collect::<Vec<_>>().join(" / ")
}

fn more_menu(ui: &mut Ui, sync_busy: bool, sync_configured: bool, can_reopen: bool, t: &Tokens, out: &mut LibraryOut) {
    let label = crate::tl_id!("ui.more");
    let (_, rect) = ui.allocate_space(vec2(TARGET.min(ui.available_width()), TARGET));
    let response = dots_button(ui, rect, Id::unique("studio-library-more"), label, t.text, t.row_hover);
    egui::Popup::menu(&response).show(|ui| {
        ui.spacing_mut().interact_size.y = TARGET;
        crate::ribbon::mark_popup_open(ui.ctx());
        ui.set_min_width(210.0);
        let mut action = |ui: &mut Ui, label: &str, action: Act| {
            if ui.button(label).clicked() {
                out.ribbon_acts.push(action);
                ui.close();
            }
        };
        if can_reopen && ui.button(crate::tl_id!("ui.reopen_page")).clicked() {
            out.reopen_closed = true;
            ui.close();
        }
        action(ui, crate::tl_id!("ui.trash"), Act::RecycleBin);
        action(ui, crate::tl_id!("ui.recovery.title"), Act::Recovery);
        action(ui, crate::tl_id!("ui.use_classic_tree"), Act::LibraryView(LibraryView::ClassicTree));
        ui.separator();
        if sync_configured {
            let label = if sync_busy { crate::tl_id!("ui.syncing_short") } else { crate::tl_id!("ui.kdrive_sync_now_btn") };
            if ui.add_enabled(!sync_busy, egui::Button::new(label)).clicked() {
                out.sync_now = true;
                ui.close();
            }
        }
        action(ui, crate::tl_id!("ui.kdrive_sync_open_btn"), Act::OpenCloudSync);
        action(ui, crate::tl_id!("ui.theme"), Act::OpenThemes);
        action(ui, crate::tl_id!("ui.settings"), Act::Options);
        action(ui, crate::tl_id!("ui.beta.help"), Act::BetaHelp);
        action(ui, crate::tl_id!("ui.file"), Act::File);
    });
}

fn page_actions(ui: &mut Ui, target: &Option<PathBuf>, t: &Tokens, out: &mut LibraryOut) {
    let labels = [
        (crate::tl_id!("ui.library_handwrite"), Icon::Pen),
        (crate::tl_id!("ui.library_type"), Icon::Page),
        (crate::tl_id!("ui.library_import"), Icon::Attach),
    ];
    let widths = labels.map(|(label, icon)| action_width(ui, label, Some(icon)));
    let available = ui.available_width();
    let mut draw = |ui: &mut Ui, index: usize, width: f32| {
        let (label, icon) = labels[index];
        let response = control(ui, label, Some(icon), width, true, t);
        match index {
            0 if response.clicked() => out.new_page = Some((target.clone(), NewPageMode::Handwrite)),
            1 if response.clicked() => out.new_page = Some((target.clone(), NewPageMode::Type)),
            2 => {
                egui::Popup::menu(&response).show(|ui| {
                    ui.spacing_mut().interact_size.y = TARGET;
                    crate::ribbon::mark_popup_open(ui.ctx());
                    ui.set_min_width(170.0);
                    for (label, kind) in [
                        (crate::tl_id!("ui.library_import_document"), ImportKind::Document),
                        (crate::tl_id!("ui.library_import_picture"), ImportKind::Picture),
                    ] {
                        if ui.button(label).clicked() {
                            trigger_import(ui.ctx(), target, kind, out);
                            ui.close();
                        }
                    }
                });
            }
            _ => {}
        }
    };
    let total_width = widths.iter().sum::<f32>() + ACTION_GAP * 2.0;
    if available >= TARGET * 3.0 + ACTION_GAP * 2.0 {
        let max_width = ((available - ACTION_GAP * 2.0) / 3.0).max(TARGET);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = ACTION_GAP;
            for (index, width) in widths.into_iter().enumerate() {
                draw(ui, index, if total_width <= available { width } else { max_width });
            }
        });
    } else {
        draw(ui, 0, available);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = ACTION_GAP;
            let half = ((available - ACTION_GAP) * 0.5).max(1.0);
            draw(ui, 1, half);
            draw(ui, 2, half);
        });
    }
}

pub(super) fn trigger_import(ctx: &egui::Context, target: &Option<PathBuf>, kind: ImportKind, out: &mut LibraryOut) {
    let Some(section) = target.as_ref() else {
        out.new_notebook = true;
        return;
    };
    if cfg!(any(target_os = "ios", target_os = "android")) {
        out.import = Some((Some(section.clone()), kind));
    } else if ctx.os() == egui::os::OperatingSystem::IOS {
        out.notice = Some(crate::tl_id!("ui.ios_no_file_picker").to_string());
    } else if let Some(file) = pick_import_file(kind) {
        out.actions.push(LibraryAction::ImportFile { section: section.clone(), kind, file });
    }
}

fn selection_button(ui: &mut Ui, t: &Tokens, label: &str) -> Response {
    let width = action_width(ui, label, None).min(ui.max_rect().width().max(TARGET));
    control(ui, label, None, width, false, t)
}

fn action_width(ui: &Ui, label: &str, icon: Option<Icon>) -> f32 {
    let text = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(CONTROL_FONT), Color32::PLACEHOLDER);
    (text.size().x + if icon.is_some() { 42.0 } else { 16.0 }).max(TARGET)
}

// i18n-ui-text: label
fn control(ui: &mut Ui, label: &str, icon: Option<Icon>, width: f32, filled: bool, t: &Tokens) -> Response {
    control_at(ui, label, icon, width, filled, t, None)
}

// i18n-ui-text: label
fn control_at(ui: &mut Ui, label: &str, icon: Option<Icon>, width: f32, filled: bool, t: &Tokens, id: Option<Id>) -> Response {
    // Give wrapping rows the full requested width so a control moves to
    // the next line instead of becoming a narrow, unlabeled sliver.
    let room = if ui.layout().main_wrap() { ui.max_rect().width() } else { ui.available_width() };
    let (auto_id, rect) = ui.allocate_space(vec2(width.min(room).max(1.0), TARGET));
    let response = ui.interact(rect, id.unwrap_or(auto_id), Sense::click());
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let name = label.to_owned();
    let enabled = response.enabled();
    response.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &name));
    let active = response.hovered() || response.is_pointer_button_down_on();
    let painter = ui.painter_at(rect);
    let background = rect.shrink2(vec2(0.0, 3.0));
    if active || filled {
        let fill = if active { t.row_hover } else { mix(t.editor, t.sidebar, 0.62) };
        painter.rect_filled(background, t.radius(9), fill);
    }
    if response.has_focus() {
        painter.rect_stroke(background, t.radius(9), Stroke::new(2.0, t.accent_text), StrokeKind::Inside);
    }
    let text = t.text;
    if let Some(icon) = icon
        && rect.width() <= TARGET
    {
        let icon_rect = Rect::from_center_size(rect.center(), vec2(20.0, 20.0));
        icons::paint(&painter, icon_rect, icon, text);
        return response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label);
    }
    let use_icon = icon.filter(|_| rect.width() >= 58.0);
    let font = FontId::proportional(CONTROL_FONT);
    let text_width = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), text).size().x;
    let icon_space = if use_icon.is_some() { 25.0 } else { 0.0 };
    let group_width = (text_width + icon_space).min((rect.width() - 12.0).max(1.0));
    let start = rect.center().x - group_width * 0.5;
    if let Some(icon) = use_icon {
        let icon_rect = Rect::from_center_size(pos2(start + 9.0, rect.center().y), vec2(18.0, 18.0));
        icons::paint(&painter, icon_rect, icon, text);
    }
    let label_rect = Rect::from_x_y_ranges(start + icon_space..=start + group_width, rect.y_range());
    let mut job = egui::text::LayoutJob::simple(label.to_owned(), font, text, label_rect.width().max(1.0));
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let anchor = if use_icon.is_some() { Align2::LEFT_CENTER } else { Align2::CENTER_CENTER };
    let at = if use_icon.is_some() { label_rect.left_center() } else { label_rect.center() };
    painter.galley(anchor.anchor_size(at, galley.size()).min, galley, text);
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if text_width + icon_space > group_width { response.on_hover_text(label) } else { response }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use egui::{Context, Event, Modifiers, RawInput};
    use nocturne_store::{Settings, testing::TempDir};

    #[test]
    fn compact_notebook_drawer_moves_keyboard_focus_and_dismisses_with_escape() {
        let temp = TempDir::new("library-drawer-keyboard");
        let settings = Settings::at(temp.path().join("settings.toml"));
        let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
        let ctx = Context::default();
        let mut grid = LibraryGrid::default();
        let render = |session: &mut Session, grid: &mut LibraryGrid, key: Option<Key>| {
            let events =
                key.into_iter().map(|key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }).collect();
            let input = RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(320.0, 560.0))), events, ..Default::default() };
            let mut frame = ctx.run_ui(input, |ui| {
                grid.show(ui, session, &Theme::DEFAULT.tokens(), false, false);
            });
            frame.textures_delta.clear();
        };
        render(&mut session, &mut grid, None);
        ctx.memory_mut(|memory| memory.request_focus(Id::unique(DRAWER_OPEN)));
        render(&mut session, &mut grid, Some(Key::Enter));
        assert!(grid.drawer_open());
        render(&mut session, &mut grid, None);
        assert!(ctx.memory(|memory| memory.has_focus(Id::unique(DRAWER_CLOSE))));

        render(&mut session, &mut grid, Some(Key::Escape));
        assert!(!grid.drawer_open());
        render(&mut session, &mut grid, None);
        assert!(ctx.memory(|memory| memory.has_focus(Id::unique(DRAWER_OPEN))));
    }
}
