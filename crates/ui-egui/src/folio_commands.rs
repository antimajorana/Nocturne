//! Searchable direct actions. Detailed pickers are available through the command groups.
use super::{Dialog, NocturneApp, folio::search_matches, ribbon::Act, workspace::Panel};
use crate::{icons::Icon, ribbon::Pointer, tl_id};
use egui::{Key, Modifiers, Ui, vec2};

pub(super) const FIELD: &str = "folio-command-query";

#[derive(Default)]
pub(super) struct Search {
    pub(super) query: String,
    focus: bool,
    selected: usize,
}

enum Action {
    Edit(Act),
    Notebook(&'static str),
    Move,
    Bookmarks,
    Focus,
}

fn catalogue(query: &str, app: &NocturneApp) -> Vec<(&'static str, &'static str, Action)> {
    let source = app.show_source;
    let page = app.editor.is_some();
    let editable = app.page_is_writable() && !source;
    let selected = app.pad.as_ref().map(|pad| pad.selection()).unwrap_or_default();
    let held = editable && app.held_ink_count() > 0 && !selected.locked;
    let tools_label = if app.tools_minimized() { tl_id!("ui.pencils.open") } else { tl_id!("ui.minimize_drawing_tools") };
    let source_label = if source { tl_id!("ui.hide_the_page_source") } else { tl_id!("ui.show_the_page_source") };
    let map_label = if app.minimap_visible_now() { tl_id!("ui.canvas_hide_map") } else { tl_id!("ui.show_minimap") };
    let actions = [
        (tl_id!("ui.file"), tl_id!("ui.file"), Act::File, true),
        (tl_id!("ui.settings"), tl_id!("ui.view"), Act::Options, true),
        (tl_id!("ui.beta.help"), tl_id!("ui.help"), Act::BetaHelp, true),
        (tl_id!("ui.beta.updates"), tl_id!("ui.help"), Act::BetaUpdates, true),
        (tl_id!("ui.folio.notebook_safety"), tl_id!("ui.history"), Act::Recovery, true),
        (tl_id!("ui.page_versions_2"), tl_id!("ui.history"), Act::PageVersions, page),
        (tl_id!("ui.deleted_pages"), tl_id!("ui.history"), Act::RecycleBin, true),
        (tl_id!("ui.sync_short"), tl_id!("ui.file"), Act::OpenCloudSync, true),
        (tl_id!("ui.theme"), tl_id!("ui.view"), Act::OpenThemes, true),
        (tl_id!("ui.undo"), tl_id!("ui.home"), Act::Undo, app.can_undo()),
        (tl_id!("ui.redo"), tl_id!("ui.home"), Act::Redo, app.can_redo()),
        (tl_id!("ui.find_tags"), tl_id!("ui.home"), Act::FindTags, true),
        (tl_id!("ui.paper.study_mode"), tl_id!("ui.view"), Act::Study, page && !source),
        (tl_id!("ui.paste"), tl_id!("ui.home"), Act::Paste, editable),
        (tl_id!("ui.bold"), tl_id!("ui.home"), Act::Mark("bold"), editable),
        (tl_id!("ui.italic"), tl_id!("ui.home"), Act::Mark("italic"), editable),
        (tl_id!("ui.strikethrough"), tl_id!("ui.home"), Act::Mark("strike"), editable),
        (tl_id!("ui.clear_formatting"), tl_id!("ui.home"), Act::ClearFormatting, editable),
        (tl_id!("ui.link"), tl_id!("ui.insert"), Act::Insert("link"), editable),
        (tl_id!("ui.insert_table"), tl_id!("ui.insert"), Act::InsertTableDialog, editable),
        (tl_id!("ui.diagram"), tl_id!("ui.insert"), Act::Insert("diagram"), editable),
        (tl_id!("ui.insert_symbol"), tl_id!("ui.insert"), Act::Symbols, editable),
        (tl_id!("ui.page_templates_title"), tl_id!("ui.insert"), Act::PageTemplates, editable),
        (tl_id!("ui.underline"), tl_id!("ui.home"), Act::Mark("underline"), editable),
        (tl_id!("ui.date"), tl_id!("ui.insert"), Act::Insert("date"), editable),
        (tl_id!("ui.time"), tl_id!("ui.insert"), Act::Insert("time"), editable),
        (tl_id!("ui.date_time_2"), tl_id!("ui.insert"), Act::Insert("datetime"), editable),
        (tl_id!("ui.ink_fit"), tl_id!("ui.draw"), Act::InkFitSelection, held && !selected.grouped && matches!(app.held_ink_count(), 1..=6)),
        (tl_id!("ui.flip_horizontal"), tl_id!("ui.draw"), Act::InkFlipSelection(true), held),
        (tl_id!("ui.flip_vertical"), tl_id!("ui.draw"), Act::InkFlipSelection(false), held),
        (tl_id!("ui.rotate_right_90"), tl_id!("ui.draw"), Act::InkRotateSelection(90), held),
        (tl_id!("ui.rotate_left_90"), tl_id!("ui.draw"), Act::InkRotateSelection(-90), held),
        (tl_id!("ui.duplicate"), tl_id!("ui.draw"), Act::InkDuplicateSelection, held),
        (tl_id!("ui.panning_hand_2"), tl_id!("ui.draw"), Act::InkPointer(Pointer::Pan), page && !source),
        (tl_id!("ui.laser_pointer"), tl_id!("ui.draw"), Act::InkPointer(Pointer::Laser), page && !source),
        (tl_id!("ui.insert_space_2"), tl_id!("ui.draw"), Act::InsertSpaceTool, editable),
        (tl_id!("ui.zoom_to_100"), tl_id!("ui.view"), Act::Zoom(0), page && !source),
        (tl_id!("ui.pen"), tl_id!("ui.draw"), Act::InkPointer(Pointer::Draw), editable),
        (tl_id!("ui.type"), tl_id!("ui.draw"), Act::InkPointer(Pointer::Write), editable),
        (tl_id!("ui.select"), tl_id!("ui.draw"), Act::InkPointer(Pointer::Pick), editable),
        (tl_id!("ui.eraser"), tl_id!("ui.draw"), Act::InkPointer(Pointer::Erase), editable),
        (tl_id!("ui.lasso_select"), tl_id!("ui.draw"), Act::InkPointer(Pointer::Lasso), editable),
        (tools_label, tl_id!("ui.draw"), Act::ToggleTabletTools, page && !source),
        (tl_id!("ui.tool_settings"), tl_id!("ui.draw"), Act::ToggleToolSettings, page && !source),
        (tl_id!("ui.fit_all_content"), tl_id!("ui.view"), Act::FitAllContent, page && !source),
        (tl_id!("ui.page_width"), tl_id!("ui.view"), Act::PageWidth, page && !source),
        (tl_id!("ui.zoom_in"), tl_id!("ui.view"), Act::Zoom(1), page && !source),
        (tl_id!("ui.zoom_out"), tl_id!("ui.view"), Act::Zoom(-1), page && !source),
        (map_label, tl_id!("ui.view"), Act::ToggleMinimap, page && !source),
        (source_label, tl_id!("ui.view"), Act::ToggleSource, page),
    ];
    let mut results = Vec::new();
    let mut add = |label: &'static str, category: &'static str, alias: &str, action| {
        if search_matches(query, &[label, category, alias]) {
            results.push((label, category, action));
        }
    };
    for (label, category, action, available) in actions {
        if !available {
            continue;
        }
        let alias = match action {
            Act::OpenCloudSync => tl_id!("ui.kdrive_sync_open_btn"),
            Act::Options => tl_id!("ui.folio.settings"),
            Act::ToggleMinimap => tl_id!("ui.toggle_minimap"),
            Act::ToggleTabletTools => tl_id!("ui.drawing_tools"),
            Act::ToggleToolSettings => tl_id!("ui.floating_pencils"),
            _ => "",
        };
        add(label, category, alias, Action::Edit(action));
    }
    if editable && app.held_ink_count() > 0 {
        for (operation, _) in nocturne_ink::arrange::Arrange::COMMANDS {
            if operation.available(selected) {
                let label = crate::ink_selection::arrange_label(operation);
                add(label, tl_id!("ui.ink_arrange"), tl_id!("ui.draw"), Action::Edit(Act::InkArrangeSelection(operation)));
            }
        }
    }
    // A group name is also a shortcut to its detailed controls. Keep the
    // unfiltered list for direct actions, with all groups in the header.
    if !query.trim().is_empty() {
        for name in crate::ribbon::tabs(source, app.caret_in_table()) {
            add(crate::tl!(name), tl_id!("ui.command_groups"), "", Action::Edit(Act::Tab(name.to_owned())));
        }
    }
    if editable {
        add(tl_id!("ui.page_move.title"), tl_id!("ui.home"), "", Action::Move);
        for shape in nocturne_ink::shapes::Shape::ALL {
            add(crate::tl!(shape.label()), tl_id!("ui.draw"), tl_id!("ui.shapes"), Action::Edit(Act::InkPointer(Pointer::Shape(shape))));
        }
    }
    if page {
        if !source {
            add(tl_id!("ui.canvas_bookmarks"), tl_id!("ui.view"), "", Action::Bookmarks);
            add(tl_id!("ui.folio_focus"), tl_id!("ui.view"), tl_id!("ui.writing_focus"), Action::Focus);
        }
        app.notebook_tool_groups(|category, items| {
            for &(id, label, enabled) in items {
                if enabled {
                    let alias = match id {
                        "pdf" => tl_id!("ui.insert_printout"),
                        "pin" => tl_id!("ui.reference_title"),
                        "citations" => "BibTeX",
                        _ => "",
                    };
                    add(label, category, alias, Action::Notebook(id));
                }
            }
        });
    }
    let needle = query.trim().to_lowercase();
    if !needle.is_empty() {
        results.sort_by_cached_key(|(label, _, _)| {
            let term = label.replace('\n', " ").to_lowercase();
            (term != needle, !term.starts_with(&needle), !term.contains(&needle))
        });
    }
    results
}

impl NocturneApp {
    pub(super) fn open_command_search(&mut self, focus: bool) {
        self.set_commands_open(true);
        self.command_search = Some(Search { focus, ..Default::default() });
    }

    pub(super) fn show_command_search(&mut self, ui: &mut Ui, mut search: Search) {
        let id = egui::Id::unique(FIELD);
        let mut close =
            self.dialog.is_none() && !self.theme_window && !self.tool_settings_open && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let mut browse = false;
        let mut reset_scroll = search.focus;
        let mut picked = None;
        let tokens = self.tokens;
        let focused = ui.memory(|m| m.has_focus(id));
        let consume = |key| focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let (up, down, enter) = (consume(Key::ArrowUp), consume(Key::ArrowDown), consume(Key::Enter));
        egui::Panel::bottom("folio-palette")
            .exact_size((ui.available_height() * 0.48).clamp(124., 300.))
            .frame(egui::Frame::new().fill(tokens.panel).inner_margin(egui::Margin::symmetric(8, 4)))
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let label = tl_id!("ui.close_commands");
                    let response = ui.add_sized(
                        vec2(44., 44.),
                        egui::Button::new(egui::RichText::new(tl_id!("ui.reference_close_symbol")).size(20.)).frame(false),
                    );
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                    close |= response.on_hover_text(label).clicked();
                    let width = (ui.available_width() - ui.spacing().item_spacing.x - 44.).max(40.);
                    let response = ui.add_sized(
                        vec2(width, 44.),
                        egui::TextEdit::singleline(&mut search.query).id(id).hint_text(tl_id!("ui.folio.search_commands")),
                    );
                    if std::mem::take(&mut search.focus) {
                        response.request_focus();
                    }
                    if response.changed() {
                        search.selected = 0;
                        reset_scroll = true;
                    }
                    browse = crate::tablet_chrome::studio_icon_btn(ui, Icon::Bars, false, true, tl_id!("ui.command_groups"), &tokens).clicked();
                });
                let results = catalogue(&search.query, self);
                let last = results.len().saturating_sub(1);
                search.selected = search.selected.saturating_sub(usize::from(up)).saturating_add(usize::from(down)).min(last);
                let mut scroll = egui::ScrollArea::vertical().id_salt("folio-command-results");
                if reset_scroll {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll.show(ui, |ui| {
                    if results.is_empty() {
                        ui.colored_label(tokens.muted, tl_id!("ui.folio.no_matches"));
                    }
                    for (n, (label, category, action)) in results.into_iter().enumerate() {
                        let current = search.selected == n && focused;
                        let title = label.replace('\n', " ");
                        let width = ui.available_width();
                        let detail = if width >= 480. && category != title { category } else { "" };
                        let button = egui::Button::selectable(current, title.as_str())
                            .right_text(egui::RichText::new(detail).color(tokens.muted).size(13.))
                            .min_size(vec2(width, 44.))
                            .wrap();
                        let response = ui.add(button);
                        // Keep the command name stable as the category column adapts to width.
                        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, current, &title));
                        let response = if detail.is_empty() { response.on_hover_text(category) } else { response };
                        if current && (up || down) {
                            response.scroll_to_me(None);
                        }
                        if response.clicked() || (current && enter) {
                            picked = Some(action);
                        }
                    }
                });
            });
        if !close && !browse && picked.is_none() {
            self.command_search = Some(search);
            return;
        }
        let ctx = ui.ctx();
        ctx.memory_mut(|m| m.surrender_focus(id));
        self.set_commands_open(browse);
        ctx.request_repaint();
        if close || browse {
            return;
        }
        match picked {
            Some(Action::Edit(action)) => {
                if let Some(i) = self.editor.as_ref().and_then(|e| crate::containers::selected(ctx, &e.dir))
                    && self.act_on_box(ctx, i, &action)
                {
                    return;
                }
                self.ribbon_act(action);
            }
            Some(Action::Notebook(id)) => self.run_notebook_tool(ctx, id),
            Some(Action::Move) => self.open_move_page_dialog(ctx),
            Some(Action::Bookmarks) => self.dialog = Some(Dialog::NotebookTools(Panel::Bookmarks)),
            Some(Action::Focus) => self.workspace_action(ctx, "focus", None, Some(true)),
            None => (),
        }
    }
}
