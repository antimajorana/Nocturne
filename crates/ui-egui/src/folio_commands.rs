//! Searchable direct actions. Detailed pickers are available through the command groups.
use super::{folio::search_matches, ribbon::Act};
use crate::{ribbon::Pointer, tl_id};
use egui::{Ui, vec2};

pub(super) fn catalogue(ui: &mut Ui, query: &str, app: &super::NocturneApp) -> Option<Act> {
    let source = app.show_source;
    let page = app.editor.is_some();
    let editable = app.editor.as_ref().is_some_and(|editor| editor.writable) && !source;
    let tools_label = if app.tools_minimized() { tl_id!("ui.pencils.open") } else { tl_id!("ui.minimize_drawing_tools") };
    let source_label = if source { tl_id!("ui.hide_the_page_source") } else { tl_id!("ui.show_the_page_source") };
    let map_label = if app.minimap_visible_now() { tl_id!("ui.canvas_hide_map") } else { tl_id!("ui.show_minimap") };
    let actions = [
        (tl_id!("ui.settings"), "View", Act::Options, true),
        (tl_id!("ui.research.math_symbols"), "Insert", Act::MathSymbols, editable),
        (tl_id!("ui.beta.help"), "Help", Act::BetaHelp, true),
        (tl_id!("ui.beta.updates"), "Help", Act::BetaUpdates, true),
        (tl_id!("ui.folio.notebook_safety"), "History", Act::Recovery, true),
        (tl_id!("ui.page_versions_2"), "History", Act::PageVersions, page),
        (tl_id!("ui.deleted_pages"), "History", Act::RecycleBin, true),
        (tl_id!("ui.sync_short"), "File", Act::OpenCloudSync, true),
        (tl_id!("ui.theme"), "View", Act::OpenThemes, true),
        (tl_id!("ui.undo"), "Home", Act::Undo, page),
        (tl_id!("ui.redo"), "Home", Act::Redo, page),
        (tl_id!("ui.paste"), "Home", Act::Paste, editable),
        (tl_id!("ui.bold"), "Home", Act::Mark("bold"), editable),
        (tl_id!("ui.italic"), "Home", Act::Mark("italic"), editable),
        (tl_id!("ui.strikethrough"), "Home", Act::Mark("strike"), editable),
        (tl_id!("ui.clear_formatting"), "Home", Act::ClearFormatting, editable),
        (tl_id!("ui.link"), "Insert", Act::Insert("link"), editable),
        (tl_id!("ui.insert_table"), "Insert", Act::InsertTableDialog, editable),
        (tl_id!("ui.picture_insert"), "Insert", Act::AddPicture, editable),
        (tl_id!("ui.file_insert"), "Insert", Act::AddFile, editable),
        (tl_id!("ui.insert_printout"), "Insert", Act::AddPrintout, editable),
        (tl_id!("ui.diagram"), "Insert", Act::Insert("diagram"), editable),
        (tl_id!("ui.insert_symbol"), "Insert", Act::Symbols, editable),
        (tl_id!("ui.page_templates_title"), "Insert", Act::PageTemplates, editable),
        (tl_id!("ui.eraser"), "Draw", Act::InkPointer(Pointer::Erase), editable),
        (tl_id!("ui.lasso_select"), "Draw", Act::InkPointer(Pointer::Lasso), editable),
        (tools_label, "Draw", Act::ToggleTabletTools, page && !source),
        (tl_id!("ui.tool_settings"), "Draw", Act::ToggleToolSettings, page && !source),
        (tl_id!("ui.fit_all_content"), "View", Act::FitAllContent, page && !source),
        (tl_id!("ui.page_width"), "View", Act::PageWidth, page && !source),
        (tl_id!("ui.zoom_in"), "View", Act::Zoom(1), page && !source),
        (tl_id!("ui.zoom_out"), "View", Act::Zoom(-1), page && !source),
        (map_label, "View", Act::ToggleMinimap, page && !source),
        (source_label, "View", Act::ToggleSource, page),
    ];
    let mut result = None;
    let mut matched = false;
    for (label, category, action, available) in actions {
        let translated = crate::tl!(category);
        let alias = match action {
            Act::Options => tl_id!("ui.folio.settings"),
            Act::ToggleMinimap => tl_id!("ui.toggle_minimap"),
            Act::ToggleTabletTools => tl_id!("ui.drawing_tools"),
            Act::ToggleToolSettings => tl_id!("ui.floating_pencils"),
            _ => "",
        };
        if available && search_matches(query, &[label, translated, alias]) {
            matched = true;
            let title = label.replace('\n', " ");
            let button = egui::Button::new(title).frame(false).min_size(vec2(ui.available_width(), 44.0)).wrap();
            if ui.add(button).on_hover_text(translated).clicked() {
                result = Some(action);
            }
        }
    }
    if !matched {
        ui.colored_label(app.tokens.muted, tl_id!("ui.folio.no_matches"));
    }
    result
}
