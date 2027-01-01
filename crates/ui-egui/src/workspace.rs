//! Tablet and desktop notebook tools. The main canvas is always the only editor.
//! The other pane and the movable reference have independent navigation.
#[path = "workspace/citations.rs"]
mod citations;
#[path = "workspace/interleaf.rs"]
mod interleaf;
#[path = "workspace/pdf_excerpt.rs"]
mod pdf_excerpt;
#[path = "workspace/reading.rs"]
mod reading;
pub(super) use pdf_excerpt::{PdfExcerptPreview, is_pdf_excerpt_link};
#[path = "workspace/research.rs"]
mod research;
#[path = "workspace/symbols.rs"]
mod symbols;
#[path = "workspace/typography.rs"]
mod typography;
use super::*;
use crate::{inkpad::Pad, library_thumbs, modal::Modal, tl_id};
use egui::{Rect, Vec2, pos2};
use nocturne_engine::canvas::{CanvasState, Viewpoint};
use nocturne_formats::Block;
use nocturne_model::Container;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Panel {
    Tools,
    Bookmarks,
    Split,
    Pdf,
    Study,
    Research,
    Citations,
    Symbols,
}

#[derive(Default)]
pub(super) struct Workspace {
    pub(super) name: String,
    pub(super) hidden: bool,
    hide_until: Option<Instant>,
    before_focus: Option<bool>,
    tabs: Option<bool>,
    state: CanvasState,
    last_change: Option<(Viewpoint, Instant)>,
    split: Option<Reference>,
    split_sides: [f32; 2],
    last_split: String,
    closed: Vec<PathBuf>,
    pin: Option<Reference>,
    pub(super) sheets: Vec<nocturne_engine::annotated_pdf::Sheet>,
    margin: u32,
    reader: reading::Reader,
    pdf_excerpt_jump: Option<pdf_excerpt::Jump>,
    research: research::Research,
    citations: citations::Citations,
    symbols: symbols::Symbols,
    text_frames: preview::NoteFrames,
    pub(super) jump_after_load: Option<(PathBuf, String)>,
    pub(super) pin_rect: Option<Rect>,
}

impl Workspace {
    pub(super) fn load(s: &Session) -> Self {
        let closed = s
            .settings
            .get("closed_pages")
            .and_then(|raw| serde_json::from_str::<Vec<PathBuf>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|path| s.resolve(path.to_str()?).ok())
            .take(12)
            .collect();
        Self {
            symbols: symbols::Symbols::load(&s.settings),
            tabs: s.settings.get("show_recent_tabs").and_then(|v| v.parse().ok()),
            margin: s.settings.get("printout_margin").and_then(|v| v.parse().ok()).unwrap_or(20u32).min(100),
            closed,
            split_sides: [0.44, 0.40],
            last_split: s.settings.get("reading_pane").unwrap_or_default(),
            ..Self::default()
        }
    }

    pub(super) fn relocate(&mut self, from: &Path, to: &Path) {
        for page in &mut self.closed {
            if let Ok(rest) = page.strip_prefix(from) {
                *page = to.join(rest);
            }
        }
        for reference in [&mut self.pin, &mut self.split].into_iter().flatten() {
            if let Ok(rest) = reference.path.strip_prefix(from) {
                reference.path = to.join(rest);
            }
        }
    }

    pub(super) fn measure_printouts(&mut self, ui: &Ui, ed: &Editor, zoom: f32, view: Rect, guide: Option<egui::Color32>) {
        let ctx = ui.ctx();
        self.sheets.clear();
        self.text_frames = preview::finish_note_layout(ui);
        for (_, rect) in &mut self.text_frames {
            *rect = crate::minimap::viewport_in_page(*rect, ed.origin, zoom);
        }
        let hits = ctx.data(|d| d.get_temp::<Vec<preview::RenderedImage>>(preview::rendered_images_id())).unwrap_or_default();
        for hit in hits.into_iter().filter(|h| preview::is_printout_src(&h.src)) {
            if hit.rect.is_positive() && hit.rect.is_finite() {
                if let Some(colour) = guide.filter(|_| self.margin > 0) {
                    let export_area = hit.rect.expand2(vec2(hit.rect.width() * self.margin as f32 / 100.0, 0.0));
                    ui.painter_at(view).rect_stroke(export_area, 0.0, (1.0, colour.gamma_multiply(0.55)), egui::StrokeKind::Inside);
                }
                let r = crate::minimap::viewport_in_page(hit.rect, ed.origin, zoom);
                self.sheets.push(nocturne_engine::annotated_pdf::Sheet {
                    src: hit.src,
                    x: r.left(),
                    y: r.top(),
                    width: r.width(),
                    height: r.height(),
                });
            }
        }
    }

    pub(super) fn ordered_sheets(&self) -> Vec<nocturne_engine::annotated_pdf::Sheet> {
        let mut sheets = self.sheets.clone();
        if sheets.iter().any(|s| s.src.starts_with("assets/leaf-")) {
            interleaf::reading_order(&mut sheets);
        }
        sheets
    }

    pub(super) fn research_text(&self, panel: Panel, id: egui::Id) -> Option<&str> {
        match panel {
            Panel::Research if id == egui::Id::new("research-query") => Some(self.research.query.as_str()),
            Panel::Citations => self.citations.focused_text(id),
            Panel::Symbols => self.symbols.focused_text(id),
            _ => None,
        }
    }

    pub(super) fn reader_search(&self) -> &str {
        self.reader.search()
    }

    pub(super) fn has_pin(&self) -> bool {
        self.pin.is_some()
    }

    pub(super) fn has_split(&self) -> bool {
        self.split.is_some()
    }

    pub(super) fn focused(&self) -> bool {
        self.before_focus.is_some()
    }

    pub(super) fn tabs_visible(&self) -> bool {
        self.tabs.unwrap_or(false)
    }
}

impl NocturneApp {
    pub(super) fn recently_closed(&self) -> Option<&Path> {
        self.workspace
            .closed
            .iter()
            .find(|p| {
                self.editor.as_ref().is_none_or(|ed| ed.dir != **p)
                    && library_thumbs::find_node(self.session.tree(), p).is_some_and(|node| node.info.kind == NodeKind::Page)
            })
            .map(PathBuf::as_path)
    }

    pub(super) fn remember_closed(&mut self, page: &Path, closed: bool) {
        if !closed && !self.workspace.closed.iter().any(|p| p == page) {
            return;
        }
        self.workspace.closed.retain(|p| p != page);
        if closed {
            self.workspace.closed.insert(0, page.to_path_buf());
            self.workspace.closed.truncate(12);
        }
        self.persist_closed();
    }

    pub(super) fn persist_closed(&self) {
        let paths: Vec<_> = self.workspace.closed.iter().filter_map(|p| p.strip_prefix(self.session.root()).ok()).collect();
        if let Ok(data) = serde_json::to_string(&paths) {
            let _ = self.session.settings.set("closed_pages", &data);
        }
    }

    pub(super) fn remember_split(&mut self) {
        let state = self
            .workspace
            .split
            .as_ref()
            .and_then(|other| {
                let path = other.path.strip_prefix(self.session.root()).ok()?.to_str()?;
                Some(json!([path, other.zoom, other.pan.x, other.pan.y, self.workspace.split_sides]).to_string())
            })
            .unwrap_or_default();
        if state != self.workspace.last_split && self.session.settings.set("reading_pane", &state).is_ok() {
            self.workspace.last_split = state;
        }
    }

    pub(super) fn reopen_split(&mut self) {
        let Ok((relative, zoom, x, y, ratios)) = serde_json::from_str::<(String, f32, f32, f32, [f32; 2])>(&self.workspace.last_split) else {
            return;
        };
        let Ok(path) = self.session.resolve(&relative) else { return };
        if self.editor.as_ref().is_none_or(|ed| ed.dir == path)
            || !library_thumbs::find_node(self.session.tree(), &path).is_some_and(|n| n.info.kind == NodeKind::Page)
        {
            return;
        }
        if let Ok(mut other) = Reference::load(path) {
            other.zoom = zoom.clamp(0.0, 4.0);
            other.pan = vec2(x, y).clamp(Vec2::splat(-1.0e6), Vec2::splat(1.0e6));
            self.workspace.split_sides = ratios.map(|v| v.clamp(0.1, 0.9));
            self.workspace.split = Some(other);
        }
    }

    fn viewpoint(&self) -> Viewpoint {
        Viewpoint {
            zoom: self.zoom_percent,
            pan_x: self.canvas_pan.x,
            pan_y: self.canvas_pan.y,
            scroll: self.pending_scroll_offset_y.unwrap_or(self.page_scroll_y),
            fit_width: self.fit_page_width,
        }
    }

    pub(super) fn remember_view(&mut self) {
        if self.scratchpad.is_some() || self.show_source || self.pending_fit_bounds.is_some() {
            return;
        }
        let Some(ed) = self.editor.as_ref().filter(|ed| ed.origin_in_canvas.is_some()) else { return };
        let at = self.viewpoint();
        if self.workspace.state.last == Some(at) || !at.valid() {
            return;
        }
        // A removed page isn't an error when the user has just moved or recycled it.
        if !ed.dir.is_dir() {
            return;
        }
        let p = params(&[("path", &path_str(&ed.dir)), ("action", "remember"), ("view", &json!(at).to_string())]);
        match self.session.run("view.canvas", &p) {
            Ok(out) => self.apply_canvas(&out, false),
            Err(error) => log::warn!("could not save page view: {error}"),
        }
        self.workspace.last_change = None;
    }

    pub(super) fn apply_canvas(&mut self, out: &Output, restore: bool) {
        let Output::Json(raw) = out else { return };
        let Ok(state) = serde_json::from_value::<CanvasState>(raw.clone()) else { return };
        if restore && let Some(view) = state.last.filter(|v| v.valid()) {
            self.set_zoom_percent(view.zoom);
            self.fit_page_width = view.fit_width;
            self.canvas_pan = vec2(view.pan_x, view.pan_y);
            self.pending_fit_bounds = None;
            self.pending_external_scroll_y = 0.0;
            self.pending_scroll_offset_y = Some(view.scroll);
        }
        self.workspace.state = state;
    }

    pub(super) fn restore_canvas(&mut self, path: &Path) {
        self.workspace.state = CanvasState::default();
        self.workspace.sheets.clear();
        self.workspace.reader = reading::Reader::default();
        self.workspace.text_frames.clear();
        self.workspace.last_change = None;
        self.workspace.name.clear();
        if let Ok(out) = self.session.run("view.canvas", &params(&[("path", &path_str(path))])) {
            self.apply_canvas(&out, true);
        }
    }

    fn edit_bookmark(&mut self, action: &str, name: &str) {
        let Some(ed) = self.editor.as_ref() else { return };
        let p = params(&[("path", &path_str(&ed.dir)), ("action", action), ("name", name), ("view", &json!(self.viewpoint()).to_string())]);
        if let Some(out) = self.run("view.canvas", &p) {
            self.apply_canvas(&out, action == "jump");
            self.workspace.name.clear();
        }
    }

    pub(super) fn leave_writing_focus(&mut self) {
        if let Some(old) = self.workspace.before_focus.take() {
            self.full_page = old;
            self.workspace.hide_until = None;
            self.workspace.hidden = false;
        }
    }

    pub(super) fn workspace_before_page(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.workspace.hidden = false;
        if self.editor.is_none() {
            self.workspace.before_focus = None;
            return;
        }
        let now = Instant::now();
        if !self.show_source && self.pending_scroll_offset_y.is_none() && self.pending_fit_bounds.is_none() {
            let at = self.viewpoint();
            if self.workspace.state.last != Some(at) && self.editor.as_ref().is_some_and(|ed| ed.origin_in_canvas.is_some()) {
                let (previous, start) = self.workspace.last_change.get_or_insert((at, now));
                if *previous != at {
                    *previous = at;
                    *start = now;
                }
                let wait = Duration::from_millis(800).saturating_sub(now.duration_since(*start));
                if wait.is_zero() { self.remember_view() } else { ctx.request_repaint_after(wait) }
            }
        }
        if self.workspace.before_focus.is_some() {
            if self.dialog.is_none() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.workspace_action(&ctx, "focus", None, Some(false));
            } else {
                // Keep the content origin fixed while the pen is down. Removing a panel
                // mid-stroke would translate the page and kink the line.
                if self.pad.as_ref().is_some_and(Pad::is_tool_drag_active) || (self.stylus.sample().down && self.stylus.sample().pen) {
                    self.workspace.hide_until = Some(now + Duration::from_millis(1100));
                }
                if let Some(until) = self.workspace.hide_until.filter(|t| *t > now) {
                    self.workspace.hidden = self.dialog.is_none();
                    ctx.request_repaint_after(until.duration_since(now));
                }
                return;
            }
        }
        if !self.workspace.tabs_visible() || self.compact_list_fills() || self.compact_pane_fills() {
            return;
        }
        let paths = self.library_grid.recent_paths();
        if paths.len() < 2 {
            return;
        }
        let mut clicked = None;
        egui::Panel::top("recent-page-tabs").show(ui, |ui| {
            ui.add_enabled_ui(self.dialog.is_none(), |ui| {
                egui::ScrollArea::horizontal().id_salt("recent-pages").auto_shrink([false, true]).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().interact_size.y = 44.0;
                        for path in paths {
                            let Some(node) = library_thumbs::find_node(self.session.tree(), path) else { continue };
                            let active = self.editor.as_ref().is_some_and(|ed| ed.dir == *path);
                            ui.push_id(path, |ui| {
                                let label = egui::Button::selectable(active, &node.info.title).truncate();
                                if ui.add_sized(vec2(145.0, 44.0), label).on_hover_text(&node.info.title).clicked() && !active {
                                    clicked = Some(path.clone());
                                }
                            });
                        }
                    });
                });
            });
        });
        if let Some(path) = clicked {
            self.open_from_workspace(&path);
        }
    }

    /// A tab, backlink or history entry can also open the page in the reading
    /// pane. Keep both pages available and avoid a stale duplicate of the editor.
    pub(super) fn exchange_split_if_opening(&mut self, path: &Path) {
        if self.workspace.split.as_ref().is_some_and(|other| other.path == path) {
            self.workspace.split = self.editor.as_ref().filter(|ed| ed.dir != path && ed.dir.is_dir()).map(|ed| Reference::current(self, ed, false));
        }
    }

    pub(super) fn open_from_workspace(&mut self, path: &Path) {
        if self.editor.as_ref().is_some_and(|ed| ed.dir == path) {
            return;
        }
        self.save_now();
        if self.is_dirty() {
            return;
        }
        self.expand_to(path);
        self.open_page(path);
    }

    pub(super) fn workspace_action(&mut self, ctx: &Context, action: &str, path: Option<&Path>, enabled: Option<bool>) {
        let mut p = params(&[("action", action)]);
        if let Some(dir) = path.or_else(|| self.editor.as_ref().map(|ed| ed.dir.as_path())) {
            p.insert("path".into(), path_str(dir));
        }
        if let Some(on) = enabled {
            p.insert("enabled".into(), on.to_string());
        }
        if let Some(out) = self.run("view.workspace", &p) {
            self.apply_workspace_action(ctx, &out);
        }
    }

    pub(super) fn apply_workspace_action(&mut self, ctx: &Context, out: &Output) {
        let Output::Json(data) = out else { return };
        let path = data["path"].as_str().map(PathBuf::from);
        let on = data["enabled"].as_bool().unwrap_or_default();
        let action = data["action"].as_str().unwrap_or_default();
        if self.scratchpad.is_some() && !matches!(action, "discard_scratchpad" | "save_scratchpad" | "scratchpad") {
            return;
        }
        match action {
            "tabs" => self.workspace.tabs = Some(on),
            "focus" => {
                if on {
                    self.workspace.before_focus.get_or_insert(self.full_page);
                    self.full_page = true;
                    self.set_show_source(false);
                } else {
                    self.leave_writing_focus();
                }
            }
            "last_stroke" => {
                if let Some(path) = path {
                    self.open_from_workspace(&path);
                }
                if let Some(dab) = self.pad.as_ref().and_then(|pad| pad.drawing.strokes.last()).and_then(|s| s.dabs.last()) {
                    self.pending_fit_bounds = Some(Rect::from_center_size(pos2(dab.x, dab.y), Vec2::splat(1.0)));
                }
            }
            "split" | "pin" => {
                let Some(path) = path else { return };
                let active = self.editor.as_ref().is_some_and(|ed| ed.dir == path);
                let mut reference = if active {
                    let Some(ed) = self.editor.as_ref() else { return };
                    Reference::current(self, ed, action == "pin")
                } else {
                    match Reference::load(path) {
                        Ok(view) => view,
                        Err(err) => {
                            self.complain(&err.to_string());
                            return;
                        }
                    }
                };
                if action == "pin" {
                    self.workspace.pin = Some(reference);
                    super::folio_navigation::reveal_reference(ctx);
                } else {
                    reference.viewport = None;
                    self.workspace.split = Some(reference);
                }
            }
            "unsplit" => self.workspace.split = None,
            "unpin" => self.workspace.pin = None,
            "scratchpad" => self.toggle_scratchpad(ctx),
            "save_scratchpad" => self.save_scratchpad(ctx),
            "discard_scratchpad" => self.discard_scratchpad(ctx),
            _ => return,
        }
        if matches!(action, "split" | "unsplit") {
            self.remember_split();
        }
        ctx.request_repaint();
    }

    pub(super) fn open_research_tools(&mut self, citations: bool) {
        if citations {
            self.open_citations();
        } else {
            self.prepare_research();
            self.dialog = Some(Dialog::NotebookTools(Panel::Research));
        }
    }

    pub(super) fn notebook_tools(&mut self, ctx: &Context, panel: Panel) -> bool {
        let title = match panel {
            Panel::Tools => tl_id!("ui.notebook_tools"),
            Panel::Bookmarks => tl_id!("ui.canvas_bookmarks"),
            Panel::Split => tl_id!("ui.split_choose"),
            Panel::Pdf => tl_id!("ui.export_pdf"),
            Panel::Study => return self.study_printout(ctx),
            Panel::Research => return self.research_panel(ctx),
            Panel::Citations => return self.citations_panel(ctx),
            Panel::Symbols => return self.math_symbols_panel(ctx),
        };
        let mut action = None;
        let mut chosen = None;
        let mut bookmark = None;
        let writable = self.page_is_writable() && !self.show_source;
        let tokens = self.tokens;
        let res = Modal::new(("notebook-tools", panel as u8), title).width(536.0).max_height_fraction(0.94).show(ctx, &tokens, |ui| {
            ui.spacing_mut().interact_size.y = 44.0;
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            match panel {
                Panel::Tools => {
                    let has_printout = self.editor.as_ref().is_some_and(|e| e.blocks.iter().any(is_printout));
                    let mut group = |heading: &str, items: &[(&str, &str, bool)]| {
                        // A blank page has no study sheets or last stroke. Keep the
                        // ways to add content and navigation to other pages available.
                        let items: Vec<_> = items.iter().filter_map(|&(id, label, available)| available.then_some((id, label))).collect();
                        if items.is_empty() {
                            return;
                        }
                        ui.label(egui::RichText::new(heading).color(tokens.muted).size(14.0).strong());
                        egui::Frame::NONE.fill(tokens.faint).corner_radius(14).inner_margin(4).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
                            let n = if ui.available_width() >= 430.0 { 2 } else { 1 };
                            for row in items.chunks(n) {
                                ui.horizontal(|ui| {
                                    let width = (ui.available_width() - ui.spacing().item_spacing.x * (n - 1) as f32) / n as f32;
                                    for &(id, label) in row {
                                        if tool_button(ui, &tokens, width, id, label).clicked() {
                                            action = Some(id.to_string());
                                        }
                                    }
                                });
                            }
                        });
                        ui.add_space(2.0);
                    };
                    group(
                        tl_id!("ui.workspace_view"),
                        &[
                            ("scratchpad", if self.scratchpad_draft_exists { tl_id!("ui.scratchpad_resume") } else { tl_id!("ui.scratchpad") }, true),
                            ("last_stroke", tl_id!("ui.canvas_last_stroke"), self.ink_stroke_count() > 0 && !self.show_source),
                            ("pin", tl_id!("ui.reference_pin"), !self.show_source),
                            (
                                if self.workspace.split.is_some() { "unsplit" } else { "choose" },
                                if self.workspace.split.is_some() { tl_id!("ui.split_close") } else { tl_id!("ui.split_open") },
                                !self.show_source,
                            ),
                        ],
                    );
                    group(
                        tl_id!("ui.page_links"),
                        &[
                            ("backlinks", tl_id!("ui.backlinks"), true),
                            ("equation", tl_id!("ui.insert_equation_reference"), writable),
                            ("symbols", tl_id!("ui.research.math_symbols"), !self.show_source),
                            ("research", tl_id!("ui.research_open"), !self.show_source),
                            ("citations", tl_id!("ui.citation_open"), !self.show_source),
                        ],
                    );
                    group(
                        tl_id!("ui.pdf_section"),
                        &[
                            ("pdf", tl_id!("ui.annotate_pdf"), writable),
                            ("annotations", tl_id!("ui.research.annotations"), !self.show_source),
                            ("export", tl_id!("ui.export_pdf"), has_printout && !self.show_source),
                            ("study", tl_id!("ui.pdf_study"), has_printout && !self.show_source),
                            ("beside", tl_id!("ui.pdf_beside"), has_printout && writable),
                            ("photo", tl_id!("ui.picture_insert"), writable),
                            ("file", tl_id!("ui.file_insert"), writable),
                        ],
                    );
                    if self.editor.as_ref().is_some_and(|ed| nocturne_engine::reading::has_ink_captions(&self.session, &ed.dir))
                        && ui.button(tl_id!("ui.pdf_ink_forget")).clicked()
                    {
                        action = Some("forget".into());
                    }
                }
                Panel::Study | Panel::Research | Panel::Citations | Panel::Symbols => {}
                Panel::Bookmarks => {
                    ui.horizontal(|ui| {
                        let text = egui::TextEdit::singleline(&mut self.workspace.name)
                            .id(Id::unique("canvas-bookmark-name"))
                            .char_limit(80)
                            .hint_text(tl_id!("ui.bookmark_name"))
                            .desired_width((ui.available_width() - 135.0).max(60.0));
                        let field = ui.add(text);
                        let valid = !self.workspace.name.trim().is_empty();
                        if ui.add_enabled(valid, egui::Button::new(tl_id!("ui.bookmark_save"))).clicked()
                            || (valid && field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                        {
                            bookmark = Some(("bookmark", self.workspace.name.clone()));
                        }
                    });
                    for (name, point) in &self.workspace.state.bookmarks {
                        ui.horizontal(|ui| {
                            let width = (ui.available_width() - 115.0).max(60.0);
                            if ui.add_sized(vec2(width, 44.0), egui::Button::new(format!("{name}  ·  {}%", point.zoom)).truncate()).clicked() {
                                bookmark = Some(("jump", name.clone()));
                            }
                            if ui.button(tl_id!("ui.delete")).clicked() {
                                bookmark = Some(("remove", name.clone()));
                            }
                        });
                    }
                }
                Panel::Split => {
                    let mut pages = Vec::new();
                    for node in self.session.tree() {
                        library_thumbs::collect_pages(node, &mut pages);
                    }
                    if pages.len() < 2 {
                        ui.label(tl_id!("ui.split_empty"));
                    }
                    for (path, name) in pages {
                        if self.editor.as_ref().is_some_and(|ed| ed.dir == *path) {
                            continue;
                        }
                        let folder = path
                            .parent()
                            .and_then(|p| p.strip_prefix(self.session.root()).ok())
                            .map_or_else(String::new, |p| p.display().to_string());
                        if ui.add_sized(vec2(ui.available_width(), 44.0), egui::Button::new(format!("{name}   ·   {folder}")).truncate()).clicked() {
                            chosen = Some(path.clone());
                        }
                    }
                }
                Panel::Pdf => {
                    ui.label(tl_id!("ui.pdf_ink_hint"));
                    ui.label(tl_id!("ui.pdf_margin"));
                    ui.add(egui::Slider::new(&mut self.workspace.margin, 0..=100).suffix("%"));
                    if ui.button(tl_id!("ui.pdf_continue")).clicked() {
                        action = Some("annotate".into());
                    }
                    if crate::modal::primary_button(ui, tl_id!("ui.export_pdf"), &tokens).clicked() {
                        action = Some("write".into());
                    }
                }
            }
        });
        if panel == Panel::Pdf && (res.closed || res.backdrop_clicked || action.is_some()) {
            let _ = self.session.settings.set("printout_margin", &self.workspace.margin.to_string());
        }
        if let Some((id, name)) = bookmark {
            self.edit_bookmark(id, &name);
            return id == "remove" && self.dialog.is_none();
        }
        if let Some(path) = chosen {
            self.workspace_action(ctx, "split", Some(&path), None);
            return false;
        }
        if let Some(action) = action {
            match action.as_str() {
                "research" | "citations" => self.open_research_tools(action == "citations"),
                "backlinks" => self.open_backlinks(),
                "equation" => self.open_equation_references(),
                "symbols" => self.open_math_symbols(),
                "choose" => self.dialog = Some(Dialog::NotebookTools(Panel::Split)),
                "export" => self.dialog = Some(Dialog::NotebookTools(Panel::Pdf)),
                "forget" => {
                    if let Some(dir) = self.editor.as_ref().map(|ed| path_str(&ed.dir))
                        && self.run("page.index_ink", &params(&[("path", &dir), ("clear", "true")])).is_some()
                    {
                        self.searched.clear();
                        self.library_grid.invalidate_all();
                        self.say(tl_id!("ui.pdf_ink_forgotten"));
                    }
                }
                "study" => self.open_reader(),
                "annotations" => self.open_research_view("annotations"),
                "beside" => self.read_beside_new_notes(ctx),
                "pdf" => self.ribbon_act(ribbon::Act::AddPrintout),
                "photo" => self.ribbon_act(ribbon::Act::AddPicture),
                "file" => self.ribbon_act(ribbon::Act::AddFile),
                "annotate" => self.ink_insert(),
                "write" => self.export_annotations(ctx),
                other => self.workspace_action(ctx, other, None, None),
            }
            ctx.request_repaint();
            return false;
        }
        !res.closed && !res.backdrop_clicked
    }

    fn export_annotations(&mut self, ctx: &Context) {
        self.save_now();
        if self.is_dirty() {
            return;
        }
        let Some(ed) = self.editor.as_ref() else { return };
        if self.workspace.sheets.is_empty() || self.workspace.sheets.len() != ed.blocks.iter().filter(|b| is_printout(b)).count() {
            self.complain(tl_id!("ui.pdf_not_ready"));
            return;
        }
        let Some(notes) = self.typed_pdf_notes(ctx) else {
            self.complain(tl_id!("ui.pdf_text_error"));
            return;
        };
        let p = params(&[
            ("path", &path_str(&ed.dir)),
            ("sheets", &json!(self.workspace.ordered_sheets()).to_string()),
            ("notes", &notes.to_string()),
            ("margin", &self.workspace.margin.to_string()),
        ]);
        if let Some(Output::Path(path)) = self.run("page.annotated_pdf", &p) {
            let message = crate::i18n::format_message_id("ui.pdf_saved", &[("path", &path.display().to_string())]);
            self.studio_notice = Some((message.clone(), Instant::now()));
            self.say(message);
        }
    }
}

/// Keep the entire labelled row clickable. Long translated labels wrap instead
/// of clipping, and keyboard focus is visible without relying on colour alone.
fn tool_button(ui: &mut Ui, t: &Tokens, width: f32, action: &str, label: &str) -> egui::Response {
    let icon = match action {
        "scratchpad" => Icon::Pen,
        "last_stroke" => Icon::Replay,
        "pin" => Icon::Clip,
        "choose" | "unsplit" => Icon::TableColumn,
        "research" => Icon::Search,
        "backlinks" | "citations" => Icon::Link,
        "equation" | "symbols" => Icon::Equation,
        "pdf" | "study" | "annotations" => Icon::Page,
        "beside" => Icon::TableColumn,
        "export" => Icon::Folder,
        "photo" => Icon::Picture,
        "file" => Icon::Attach,
        _ => Icon::Bars,
    };
    let text = t.text;
    let galley = ui.painter().layout(label.into(), egui::FontId::proportional(15.5), text, (width - 51.0).max(1.0));
    let size = vec2(width, (galley.size().y + 14.0).max(44.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label));
    let painter = ui.painter_at(rect);
    let fill = if response.is_pointer_button_down_on() {
        t.row_selected
    } else if response.hovered() {
        t.row_hover
    } else {
        t.faint
    };
    let edge = if response.has_focus() { egui::Stroke::new(2.0, t.accent_text) } else { egui::Stroke::NONE };
    painter.rect(rect, 9.0, fill, edge, egui::StrokeKind::Inside);
    let centre = pos2(rect.min.x + 21.0, rect.center().y);
    icons::paint(&painter, Rect::from_center_size(centre, Vec2::splat(22.0)), icon, t.accent_text);
    painter.galley(pos2(rect.min.x + 39.0, centre.y - galley.size().y / 2.0), galley, text);
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn is_printout(block: &Block) -> bool {
    matches!(block,Block::Image{src,..} if preview::is_printout_src(src))
}

/// A bounded snapshot. Drawing samples are Arc-backed. The editing history, selection,
/// save machinery and document paths used for writing all stay on the primary canvas.
struct Reference {
    stamp: Option<library_thumbs::ThumbStamp>,
    checked_at: Option<f64>,
    stale: bool,
    colour: Option<nocturne_model::PaperColor>,
    path: PathBuf,
    title: String,
    blocks: Vec<Block>,
    boxes: Vec<Container>,
    dir: Option<nocturne_model::Dir>,
    columns: nocturne_model::tablecols::Widths,
    justified: nocturne_model::justify::Justified,
    pad: Pad,
    viewport: Option<Rect>,
    visible: Option<Rect>,
    zoom: f32,
    pan: Vec2,
    passage: Option<String>,
    selection: bool,
}

impl Reference {
    fn current(app: &NocturneApp, ed: &Editor, pin: bool) -> Self {
        let scale = app.zoom_percent as f32 / 100.0;
        let mut pad = Pad::temporary();
        let held = app.pad.as_ref().and_then(Pad::held_bounds);
        let viewport = if pin && let Some([l, t, r, b]) = held {
            Some(Rect::from_min_max(pos2(l, t), pos2(r, b)).expand(6.0))
        } else {
            app.page_view_rect.map(|r| crate::minimap::viewport_in_page(r, ed.origin, scale))
        };
        let passage = (pin && held.is_none()).then(|| app.selected_text_for_platform()).filter(|s| !s.trim().is_empty());
        if let Some(active) = &app.pad {
            pad.drawing = active.drawing.clone();
        }
        Self {
            stamp: library_thumbs::ThumbStamp::of_page(&ed.dir),
            checked_at: None,
            stale: false,
            path: ed.dir.clone(),
            colour: ed.colour,
            title: ed.title.clone(),
            blocks: ed.blocks.clone(),
            boxes: ed.boxes.clone(),
            dir: ed.page_dir,
            columns: ed.columns.clone(),
            justified: ed.justified.clone(),
            pad,
            viewport,
            visible: None,
            zoom: 0.0,
            pan: Vec2::ZERO,
            passage,
            selection: pin && held.is_some(),
        }
    }

    fn load(path: PathBuf) -> Result<Self, nocturne_store::StoreError> {
        let page = nocturne_store::page::load_page(&path)?;
        let (blocks, boxes) = nocturne_formats::boxes::read(page.format, &page.body);
        let boxes = boxes.unwrap_or_else(|| nocturne_store::page::containers(&path).unwrap_or_default());
        let columns = nocturne_store::page::table_columns(&path).unwrap_or_default();
        let justified = nocturne_store::page::justified(&path).unwrap_or_default();
        let pad = Pad::of_page(&path);
        Ok(Self {
            stamp: library_thumbs::ThumbStamp::of_page(&path),
            checked_at: None,
            stale: false,
            colour: super::folio::saved_paper(&path),
            path,
            title: page.title,
            blocks,
            boxes,
            dir: page.dir,
            columns,
            justified,
            pad,
            viewport: None,
            visible: None,
            zoom: 0.0,
            pan: Vec2::ZERO,
            passage: None,
            selection: false,
        })
    }

    // Inspect live edits on the source page, even before autosave. For an
    // inactive source use the same lightweight file/ink stamp as the library.
    // No disk access on the pen path and no timer to wake a sleeping canvas.
    fn check_source(&mut self, now: f64, ed: &Editor, pad: Option<&Pad>) {
        if self.checked_at.is_some_and(|last| now - last < 0.75) {
            return;
        }
        self.checked_at = Some(now);
        self.stale = if ed.dir == self.path {
            self.title != ed.title
                || self.blocks != ed.blocks
                || self.colour != ed.colour
                || self.dir != ed.page_dir
                || self.columns != ed.columns
                || self.justified != ed.justified
                || pad.is_some_and(|ink| self.pad.drawing.strokes != ink.drawing.strokes)
        } else {
            library_thumbs::ThumbStamp::of_page(&self.path) != self.stamp
        };
    }

    fn show(&mut self, ui: &mut Ui, tokens: &Tokens, floating: bool) -> (bool, bool) {
        let (mut jump, mut close, mut factor) = (false, false, 1.0);
        ui.spacing_mut().interact_size.y = 44.0;
        let control = |ui: &mut Ui, symbol: &str, label: &str| {
            let response = ui.add(egui::Button::new(symbol).min_size(Vec2::splat(44.0)));
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
            response.on_hover_text(label).clicked()
        };
        if !floating {
            ui.horizontal(|ui| {
                ui.add_sized(
                    vec2((ui.available_width() - 56.0).max(40.0), 34.0),
                    egui::Label::new(egui::RichText::new(&self.title).strong()).truncate(),
                );
                close = control(ui, tl_id!("ui.reference_close_symbol"), tl_id!("ui.split_close"));
            });
        }
        ui.horizontal_wrapped(|ui| {
            if control(ui, tl_id!("ui.reference_zoom_out"), tl_id!("ui.zoom_out")) {
                factor = 1.0 / 1.2
            }
            if control(ui, tl_id!("ui.reference_zoom_in"), tl_id!("ui.zoom_in")) {
                factor = 1.2
            }
            if control(ui, tl_id!("ui.reference_fit"), tl_id!("ui.fit_all_content")) {
                self.zoom = 0.0;
                self.pan = Vec2::ZERO;
            }
            jump = ui.button(if floating { tl_id!("ui.reference_source") } else { tl_id!("ui.reference_swap") }).clicked();
        });
        let size = ui.available_size().max(vec2(32.0, 48.0));
        if let Some(text) = &self.passage {
            if self.zoom == 0.0 {
                self.zoom = 1.0;
            }
            self.zoom = (self.zoom * factor).clamp(0.5, 3.0);
            egui::ScrollArea::vertical().id_salt("passage").auto_shrink([false, false]).show(ui, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(text).size(18.0 * self.zoom)).wrap());
            });
            return (jump, close);
        }
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let clip = rect.intersect(ui.clip_rect());
        if !clip.is_positive() {
            return (jump, close);
        }
        if self.zoom == 0.0 {
            let frame = self.viewport.unwrap_or_else(|| {
                let b = self.pad.bounds().unwrap_or([0.0; 4]);
                let left = self.boxes.iter().map(|c| c.x).fold(b[0].min(0.0), f32::min);
                let top = self.boxes.iter().map(|c| c.y).fold(b[1].min(0.0), f32::min);
                let right = self.boxes.iter().map(|c| c.x + c.width).fold(b[2].max(780.0), f32::max);
                Rect::from_min_max(pos2(left, top), pos2(right, top + 1.0))
            });
            self.zoom = ((rect.width() - 12.0) / frame.width().max(1.0)).min((rect.height() - 12.0) / frame.height().max(1.0)).clamp(0.05, 4.0);
            // Start a large pinned viewport at a readable scale. Fit still shows
            // the entire area, and a lasso always starts with its complete selection.
            self.pan = if floating && self.visible.is_none() && !self.selection && self.zoom < 0.7 {
                self.zoom = 0.7;
                let b = self.pad.bounds().unwrap_or([0.0; 4]);
                let start = frame.min.max(pos2(b[0].min(0.0), b[1].min(0.0)));
                Vec2::splat(6.0) - start.to_vec2() * self.zoom
            } else if self.viewport.is_some() {
                size * 0.5 - frame.center().to_vec2() * self.zoom
            } else {
                Vec2::splat(6.0) - frame.min.to_vec2() * self.zoom
            };
        }
        let resp = ui.interact(rect, ui.id().with("reference-canvas"), Sense::click_and_drag());
        let multi = ui.input(|i| i.multi_touch()).filter(|touch| clip.contains(touch.center_pos));
        if let Some(touch) = multi {
            self.pan += touch.translation_delta;
            factor *= touch.zoom_delta;
        } else if resp.dragged() {
            self.pan += resp.drag_delta();
        } else if resp.hovered() {
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
            self.pan += scroll;
            factor *= zoom;
        }
        if factor != 1.0 && factor.is_finite() {
            let new_zoom = (self.zoom * factor).clamp(0.05, 4.0);
            let anchor = multi.map(|t| t.center_pos).or_else(|| resp.hover_pos()).unwrap_or(rect.center()) - rect.min;
            self.pan = anchor - (anchor - self.pan) * (new_zoom / self.zoom);
            self.zoom = new_zoom;
        }
        let origin = rect.min + self.pan;
        self.visible = Some(crate::minimap::viewport_in_page(clip, origin, self.zoom));
        let tokens = &crate::theme::paper_tokens(tokens, super::folio::paper_colour(ui.ctx(), self.colour));
        ui.painter_at(clip).rect_filled(rect, 4.0, tokens.editor);
        let area = Rect::from_min_size(origin, vec2(780.0 * self.zoom, rect.height()));
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)));
        body.set_clip_rect(clip);
        body.spacing_mut().interact_size = vec2(40.0, 18.0);
        let hits = preview::rendered_images_id();
        let saved = ui.data_mut(|d| d.remove_temp::<Vec<preview::RenderedImage>>(hits));
        preview::record_equation_numbers(&body, &self.path, &self.blocks);
        crate::containers::show_reference(
            &mut body,
            &self.blocks,
            &mut self.boxes,
            &self.path,
            tokens,
            self.dir,
            &self.justified,
            &self.columns,
            &self.title,
            self.zoom,
        );
        ui.data_mut(|d| {
            d.remove::<Vec<preview::RenderedImage>>(hits);
            if let Some(saved) = saved {
                d.insert_temp(hits, saved);
            }
        });
        self.pad.paint_background(&body, clip, origin, self.zoom, tokens);
        (jump, close)
    }
}

impl NocturneApp {
    pub(super) fn side_reference(&mut self, ui: &mut Ui) {
        if self.editor.is_none() || self.show_source || self.compact_list_fills() || self.compact_pane_fills() {
            return;
        }
        let Some(reference) = self.workspace.split.as_mut() else { return };
        let room = ui.available_size();
        let panel = if room.x < 560.0 {
            egui::Panel::bottom("reference-bottom").default_size(room.y * self.workspace.split_sides[1]).size_range(100.0..=(room.y * 0.6).max(100.0))
        } else {
            egui::Panel::right("reference-right").default_size(room.x * self.workspace.split_sides[0]).size_range(220.0..=(room.x - 285.0).max(220.0))
        };
        let out = panel.resizable(true).show(ui, |ui| ui.add_enabled_ui(self.dialog.is_none(), |ui| reference.show(ui, &self.tokens, false)).inner);
        let vertical = room.x < 560.;
        let fraction = if vertical { out.response.rect.height() / room.y } else { out.response.rect.width() / room.x };
        if fraction.is_finite() {
            self.workspace.split_sides[usize::from(vertical)] = fraction.clamp(0.1, 0.9);
        }
        let (jump, close) = out.inner;
        if close {
            self.workspace_action(ui.ctx(), "unsplit", None, None);
        } else if jump {
            let path = reference.path.clone();
            let anchor = reference.visible;
            self.open_from_workspace(&path);
            if self.editor.as_ref().is_some_and(|ed| ed.dir == path) {
                self.pending_fit_bounds = anchor;
            }
        }
        if !ui.input(|i| i.pointer.any_down() || i.multi_touch().is_some() || i.smooth_scroll_delta != Vec2::ZERO) {
            self.remember_split();
        }
    }

    pub(super) fn floating_reference(&mut self, ctx: &Context) {
        self.workspace.pin_rect = None;
        if !super::folio_navigation::reference_is_open(ctx)
            || self.workspace.focused()
            || self.editor.is_none()
            || self.dialog.is_some()
            || self.show_source
            || self.compact_list_fills()
            || self.compact_pane_fills()
        {
            return;
        }
        let (Some(reference), Some(ed)) = (self.workspace.pin.as_mut(), self.editor.as_ref()) else { return };
        if !ctx.input(|i| i.pointer.any_down()) {
            reference.check_source(ctx.input(|i| i.time), ed, self.pad.as_ref());
        }
        let mut refresh = false;
        let screen = ctx.content_rect();
        let mut open = true;
        let mut jump = false;
        let shown = egui::Window::new(format!("{} · {}", tl_id!("ui.reference_title"), reference.title))
            .id(Id::new("notebook-floating-reference"))
            .order(egui::Order::Foreground)
            .default_pos(pos2((screen.right() - 456.0).max(screen.left() + 10.0), screen.top() + 138.0))
            .default_size(vec2(430.0, 350.0))
            .min_size(vec2(195.0, 110.0))
            .max_size((screen.size() - Vec2::splat(45.0)).max(vec2(195.0, 110.0)))
            .constrain_to(screen)
            .open(&mut open)
            .show(ctx, |ui| {
                if reference.stale {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(tl_id!("ui.reference_changed")).color(self.tokens.muted));
                        let title = if reference.passage.is_some() { tl_id!("ui.reference_refresh_page") } else { tl_id!("ui.refresh") };
                        refresh = crate::modal::secondary_button(ui, title, &self.tokens).clicked();
                    });
                }
                jump = reference.show(ui, &self.tokens, true).0;
            });
        self.workspace.pin_rect = shown.map(|out| out.response.rect);
        if !open {
            super::folio_navigation::dismiss_reference(ctx);
        } else if refresh {
            let path = reference.path.clone();
            let view = (reference.viewport, reference.visible, reference.zoom, reference.pan, reference.selection);
            let passage = reference.passage.is_some();
            // Reuse the pin command. A text selection has no stable position
            // once its source changed, so explicitly offer the entire page.
            if self.run("view.workspace", &params(&[("action", "pin"), ("path", &path_str(&path))])).is_none() {
                return;
            }
            let updated = if let Some(editor) = self.editor.as_ref().filter(|editor| editor.dir == path) {
                Ok(Reference::current(self, editor, false))
            } else {
                Reference::load(path)
            };
            match updated {
                Ok(mut updated) => {
                    if passage {
                        updated.viewport = None;
                    } else {
                        (updated.viewport, updated.visible, updated.zoom, updated.pan, updated.selection) = view;
                    }
                    self.workspace.pin = Some(updated);
                }
                Err(error) => self.complain(&error.to_string()),
            }
        } else if jump {
            let path = reference.path.clone();
            let target = reference.viewport;
            self.open_from_workspace(&path);
            if self.editor.as_ref().is_some_and(|ed| ed.dir == path) {
                self.pending_fit_bounds = target;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable as _};
    use nocturne_ink::{Dab, Rgb, Stroke, Tool};
    use nocturne_store::{Settings, testing::TempDir};

    type Window = Harness<'static, NocturneApp>;
    fn window(fixture: &str) -> (TempDir, nocturne_engine::sample::Sample, Window) {
        let t = TempDir::new(fixture);
        let settings = Settings::at(t.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("settings");
        let mut session = Session::new(&t.path().join("notebooks"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, Some(crate::LOGO_PNG)).expect("sample");
        let mut app = NocturneApp::new(session);
        app.open_page(&sample.html_page);
        let mut h = Harness::builder()
            .with_size(vec2(1180.0, 820.0))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        h.ctx.set_os(egui::os::OperatingSystem::IOS);
        for _ in 0..6 {
            h.step();
        }
        (t, sample, h)
    }

    fn ink(x: f32, y: f32) -> Stroke {
        let mut stroke = Stroke::new(Tool::Pen, Rgb(255, 0, 0), 6.0);
        stroke.add(Dab::new(x, y, 1.0));
        stroke.add(Dab::new(x + 45.0, y, 1.0));
        stroke
    }

    #[test]
    fn finishing_an_autosave_preserves_clipboard_feedback() {
        let (_t, sample, mut h) = window("autosave-clipboard");
        let app = h.state_mut();
        let body = app.editor.as_ref().expect("editor").saved_body.clone();
        app.saver.submit(&sample.html_page, &body);
        app.say(tl_id!("ui.copied"));
        app.take_saves(true);
        assert!(app.editor.as_ref().expect("editor").last_saved.is_some());
        assert_eq!(app.status(), tl_id!("ui.copied"));
    }

    #[test]
    fn canvas_bookmarks_and_tabs_resume_after_navigation_and_restart() {
        let (t, sample, mut h) = window("recent-canvas");
        let app = h.state_mut();
        app.set_zoom_percent(171);
        app.canvas_pan = vec2(-100.0, 35.0);
        let saved = app.viewpoint();
        app.edit_bookmark("bookmark", "First equation");
        app.open_page(&sample.md_page);
        assert!(app.workspace.state.bookmarks.is_empty());
        for _ in 0..5 {
            h.step();
        }
        let app = h.state_mut();
        app.set_zoom_percent(88);
        app.open_page(&sample.html_page);
        assert_eq!(app.viewpoint(), saved);
        app.set_zoom_percent(44);
        app.edit_bookmark("jump", "First equation");
        assert_eq!(app.viewpoint(), saved);
        let settings = Settings::at(t.path().join("settings.toml"));
        let mut other = NocturneApp::new(Session::new(&t.path().join("notebooks"), settings).expect("reopen"));
        other.restore_last_page();
        assert_eq!(other.viewpoint(), saved);
        other.edit_bookmark("remove", "First equation");
        assert!(other.workspace.state.bookmarks.is_empty());
        let ctx = h.ctx.clone();
        h.state_mut().workspace_action(&ctx, "tabs", None, Some(true));
        for _ in 0..4 {
            h.step();
        }
        h.get_by_label("Format ideas").click();
        for _ in 0..6 {
            h.step();
        }
        assert_eq!(h.state().editor.as_ref().expect("editor").dir, sample.md_page);
        assert_eq!(h.state().zoom_percent, 88);
    }

    #[test]
    fn small_screens_keep_the_header_clear_and_commands_reachable() {
        let (_t, _, mut h) = window("narrow-studio");
        for (os, width) in [(egui::os::OperatingSystem::IOS, 320.0), (egui::os::OperatingSystem::Android, 390.0)] {
            h.ctx.set_os(os);
            h.set_size(vec2(width, 800.0));
            h.state_mut().minimap_override = None;
            for _ in 0..6 {
                h.step();
            }
            assert!(!h.state().minimap_visible_now());
            assert!(!h.state().commands_open);
            let header = h.state().header_pill_rect.expect("header");
            for label in ["Notebook tools", "Search all pages", "More..."] {
                let rect = h.get_by_label(label).rect();
                assert!(rect.width() >= 43.9 && rect.height() >= 43.9, "{label} at {rect:?}");
                assert!(header.expand(1.0).contains_rect(rect));
            }
            h.state_mut().minimap_override = Some(true);
            for _ in 0..5 {
                h.step();
            }
            let map = h.ctx.memory(|m| m.area_rect(Id::new("infinite-canvas-minimap"))).expect("map");
            assert!(!map.intersects(header), "{map:?} overlaps {header:?}");
            h.get_by_label("More...").click();
            for _ in 0..5 {
                h.step();
            }
            h.get_by_label("All commands").click();
            for _ in 0..5 {
                h.step();
            }
            assert!(h.state().commands_open);
            assert!(h.state_mut().system_back());
            assert!(!h.state().commands_open);
        }
        assert!(h.state_mut().system_back());
        assert!(h.state().editor.is_none());
    }

    #[test]
    fn notebook_tools_open_from_header_and_restore_focus_mode() {
        let (_t, _, mut h) = window("open-tablet-workspace");
        h.get_by_label("Notebook tools").click();
        for _ in 0..6 {
            h.step();
        }
        assert!(matches!(h.state().dialog, Some(Dialog::NotebookTools(Panel::Tools))));
        h.get_by_label("Scratchpad");
        h.get_by_label("Backlinks");
        h.get_by_label("Insert Equation Reference");
        h.get_by_label("Insert PDF printout");
        for label in ["Export annotated PDF", "Study printout", "New notes beside printout"] {
            assert!(h.query_by_label(label).is_none(), "{label} requires a printout on the active page");
        }
        for label in ["Canvas bookmarks", "Move page", "Recent page tabs", "Full screen writing", "All commands"] {
            assert!(h.query_by_label(label).is_none(), "{label} belongs in the page menu");
        }
        h.key_press(Key::Escape);
        h.run_steps(5);
        h.get_by_label("More...").click();
        h.run_steps(5);
        h.get_by_label("Focus").click();
        for _ in 0..6 {
            h.step();
        }
        assert!(h.state().full_page && h.state().workspace.focused());
        h.key_press(Key::Escape);
        h.step();
        assert!(!h.state().workspace.focused());
    }

    #[test]
    fn closing_and_restarting_keeps_recent_pages_and_the_reading_pane() {
        let (t, sample, mut h) = window("split-restart");
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        app.workspace_action(&ctx, "split", Some(&sample.md_page), None);
        let reference = app.workspace.split.as_mut().expect("split");
        reference.zoom = 1.625;
        reference.pan = vec2(108., -52.);
        app.workspace.split_sides = [0.35, 0.42];
        app.save();
        let reopen = || {
            let session = Session::new(&t.path().join("notebooks"), Settings::at(t.path().join("settings.toml"))).expect("restart");
            let mut other = NocturneApp::new(session);
            other.restore_last_page();
            other
        };
        let mut other = reopen();
        assert_eq!(other.editor.as_ref().expect("page").dir, sample.html_page);
        let pane = other.workspace.split.as_ref().expect("reopened split");
        assert_eq!(pane.path, sample.md_page);
        assert_eq!(pane.zoom, 1.625);
        assert_eq!(pane.pan, vec2(108., -52.));
        assert_eq!(other.workspace.split_sides, [0.35, 0.42]);
        other.workspace_action(&ctx, "unsplit", None, None);
        other.close_to_library();
        assert_eq!(other.recently_closed(), Some(sample.html_page.as_path()));
        let mut restored = reopen();
        assert!(restored.editor.is_none());
        assert_eq!(restored.recently_closed(), Some(sample.html_page.as_path()));
        restored.open_page(&sample.html_page);
        assert!(restored.recently_closed().is_none());
        assert!(restored.workspace.split.is_none());
    }

    #[test]
    fn read_beside_notes_opens_an_editable_page_without_overwriting_the_reference() {
        let (_t, sample, mut h) = window("beside-notes");
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        let original = nocturne_store::page::load_page(&sample.html_page).expect("before");
        app.read_beside_new_notes(&ctx);
        assert!(app.page_is_writable());
        assert_ne!(app.editor.as_ref().expect("primary").dir, sample.html_page);
        assert_eq!(app.workspace.split.as_ref().expect("reference").path, sample.html_page);
        assert_eq!(nocturne_store::page::load_page(&sample.html_page).expect("after").body, original.body);
    }

    #[test]
    fn pin_stays_frozen_until_refresh_and_preserves_view_and_unsaved_ink() {
        let (_temp, sample, mut h) = window("refresh-pin");
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        app.workspace_action(&ctx, "pin", None, None);
        let pin = app.workspace.pin.as_mut().expect("pinned");
        pin.zoom = 1.125;
        pin.pan = vec2(15., 40.);
        let count = pin.pad.drawing.strokes.len();
        app.pad.as_mut().expect("active").drawing.add(ink(70., 120.));
        h.run_steps(5);
        assert_eq!(h.state().workspace.pin.as_ref().expect("snapshot").pad.drawing.strokes.len(), count);
        h.get_by_label("Refresh").click_accesskit();
        h.run_steps(5);
        let refreshed = h.state().workspace.pin.as_ref().expect("updated");
        assert_eq!(refreshed.path, sample.html_page);
        assert_eq!(refreshed.pad.drawing.strokes.len(), count + 1);
        assert_eq!((refreshed.zoom, refreshed.pan), (1.125, vec2(15., 40.)));
        assert!(h.query_by_label("Source changed").is_none());
    }

    #[test]
    fn refresh_reads_an_inactive_page_without_navigating() {
        let (_temp, sample, mut h) = window("refresh-inactive");
        let ctx = h.ctx.clone();
        h.state_mut().workspace_action(&ctx, "pin", Some(&sample.md_page), None);
        nocturne_store::page::save_body(&sample.md_page, "A new line in a revised proof.").expect("edit source");
        h.run_steps(5);
        h.get_by_label("Refresh").click();
        h.run_steps(5);
        let reference = h.state().workspace.pin.as_ref().expect("pin");
        assert_eq!(reference.stamp, library_thumbs::ThumbStamp::of_page(&sample.md_page));
        assert_eq!(h.state().editor.as_ref().expect("active").dir, sample.html_page);
        assert!(!reference.stale);
    }

    #[test]
    fn pinned_and_split_sheets_resolve_paper_independently() {
        use nocturne_model::PaperColor;
        let (_temp, sample, mut h) = window("reference-paper");
        let ctx = h.ctx.clone();
        nocturne_store::page::set_appearance(&sample.md_page, None, Some("#A6E5F2")).expect("custom paper");
        let app = h.state_mut();
        app.workspace_action(&ctx, "pin", None, None);
        app.workspace_action(&ctx, "split", Some(&sample.md_page), None);
        for (r, g, b) in [(255, 246, 198), (33, 54, 72)] {
            h.state_mut().folio.default_paper = Some(PaperColor::Rgb(r, g, b));
            h.run_steps(8);
            let sheets =
                |fill| {
                    h.output().shapes.iter().filter(|s| {
                matches!(&s.shape, egui::Shape::Rect(rect) if rect.fill == fill && rect.rect.width() > 100. && rect.rect.height() > 100.)
            }).count()
                };
            assert!(sheets(egui::Color32::from_rgb(r, g, b)) >= 2, "editor and pin inherit");
            assert!(sheets(egui::Color32::from_rgb(166, 229, 242)) >= 1, "split keeps its own paper");
        }
    }

    #[test]
    fn reference_and_split_have_their_own_view_and_keep_the_primary_editable() {
        let (_t, sample, mut h) = window("reference-split");
        let ctx = h.ctx.clone();
        let wide = h.state().page_view_rect.expect("primary").width();
        let app = h.state_mut();
        let pad = app.pad.as_mut().expect("pad");
        pad.drawing.add(ink(120.0, 350.0));
        pad.hold_touching((100.0, 300.0, 190.0, 380.0));
        app.workspace_action(&ctx, "pin", None, None);
        app.workspace_action(&ctx, "split", Some(&sample.md_page), None);
        for _ in 0..8 {
            h.step();
        }
        let app = h.state_mut();
        let pin = app.workspace.pin.as_ref().expect("pin");
        assert!(pin.viewport.expect("selection").width() < 90.0);
        assert!(app.page_view_rect.expect("narrow").width() < wide);
        assert!(app.workspace.split.as_ref().expect("split").zoom > 0.0);
        assert!(app.page_is_writable());
        app.workspace_action(&ctx, "last_stroke", None, None);
        assert_eq!(app.pending_fit_bounds.expect("target").center(), pos2(165.0, 350.0));
        app.open_page(&sample.deep_page);
        assert_eq!(app.workspace.pin.as_ref().expect("pin").path, sample.html_page);
        assert_eq!(app.workspace.split.as_ref().expect("split").path, sample.md_page);
        app.open_page(&sample.md_page);
        assert_eq!(app.workspace.split.as_ref().expect("split after swap").path, sample.deep_page);
        app.workspace_action(&ctx, "unsplit", None, None);
        app.workspace_action(&ctx, "unpin", None, None);
        for _ in 0..4 {
            h.step();
        }
        assert_eq!(h.state().page_view_rect.expect("wide").width(), wide);
    }

    #[test]
    fn an_unreadable_printout_never_provides_a_placeholder_for_pdf_export() {
        let (t, sample, mut h) = window("paper-unreadable");
        let source = "assets/damaged.pdf.printout-001.png";
        std::fs::create_dir_all(sample.html_page.join("assets")).expect("assets");
        std::fs::write(sample.html_page.join(source), b"\x89PNG\r\n\x1a\n").expect("truncated image");
        let app = h.state_mut();
        let format = app.editor.as_ref().expect("editor").format;
        app.insert_in_own_container(&snippets::printout_page(format, source, 1));
        h.step();
        assert!(h.state().workspace.sheets.is_empty());
        let ctx = h.ctx.clone();
        let app = h.state_mut();
        app.export_annotations(&ctx);
        assert_eq!(app.status(), tl_id!("ui.pdf_not_ready"));
        assert!(!t.path().join("notebooks/Annotated-001.pdf").exists());
    }

    #[test]
    fn annotated_pdf_roundtrip_on_both_page_formats_includes_margin_ink() {
        let (t, sample, mut h) = window("paper-export");
        for (index, path) in [sample.html_page, sample.md_page].iter().enumerate() {
            let app = h.state_mut();
            app.open_page(path);
            let format = app.editor.as_ref().expect("editor").format;
            let source = "assets/worksheet.pdf.printout-001.png";
            std::fs::create_dir_all(path.join("assets")).expect("assets");
            image::RgbImage::from_pixel(240, 140, image::Rgb([255, 255, 255])).save(path.join(source)).expect("image");
            let body = snippets::printout_page(format, source, 1);
            app.insert_in_own_container(&body);
            app.set_zoom_percent(125);
            let start = Instant::now();
            let sheet = loop {
                h.step();
                if let Some(sheet) = h.state().workspace.sheets.first() {
                    break sheet.clone();
                }
                assert!(start.elapsed() < std::time::Duration::from_secs(10), "printout did not load");
                std::thread::yield_now();
            };
            assert!((sheet.width - 240.0).abs() < 1.0 && (sheet.height - 140.0).abs() < 1.0, "first exportable sheet: {sheet:?}");
            let ctx = h.ctx.clone();
            let app = h.state_mut();
            let pad = app.pad.as_mut().expect("pad");
            pad.drawing.add(ink(sheet.x - 20.0, sheet.y + 40.0));
            pad.dirty = true;
            app.export_annotations(&ctx);
            let pdf = t.path().join("notebooks").join(format!("Annotated-{:03}.pdf", index + 1));
            assert!(pdf.exists(), "{}", app.status());
            let rendered = printout::render(&pdf).expect("render the export with Hayro");
            let page = image::open(&rendered.pages()[0]).expect("rasterized page").into_rgb8();
            assert!((335..=337).contains(&page.width()), "20% margins on both sides: {}", page.width());
            assert!((139..=141).contains(&page.height()), "original printout height: {}", page.height());
            assert!(page.enumerate_pixels().any(|(x, _, p)| x < 48 && p[0] > 200 && p[1] < 50), "red margin ink");
            assert!(page.enumerate_pixels().any(|(x, _, p)| x > 48 && p[0] > 200 && p[1] < 50), "red ink on the printout");
        }
    }
}
