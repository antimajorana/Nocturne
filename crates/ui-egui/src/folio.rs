//! Per-device presentation. No canvas options or preview state are serialized to a page.
use super::{Dialog, Instant, NocturneApp, path_str, ribbon, workspace};
use crate::{
    modal::{ButtonKind, Modal, touch_button},
    tl_id,
};
use egui::{Context, Id, Ui};
use nocturne_engine::ToolbarDock;
use nocturne_engine::folio::{Corner, FolioOptions, Paper, WorkspaceLayout};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Default)]
pub(super) struct State {
    pub options: FolioOptions,
    pub active_layout: Option<WorkspaceLayout>,
    pub sync_failure: Option<String>,
    pub pending_before_sync: bool,
    writing_until: Option<Instant>,
    quiet_until: Option<Instant>,
    zoom: Option<ZoomTransition>,
}

struct ZoomTransition {
    from: u32,
    to: u32,
    started: Option<f64>,
}

impl State {
    pub fn load(settings: &nocturne_store::Settings) -> Self {
        Self { options: FolioOptions::load(settings), ..Self::default() }
    }
    pub fn hide_tools(&mut self, ctx: &Context, enabled: bool, writing: bool) -> bool {
        const DELAY: Duration = Duration::from_millis(650);
        let now = Instant::now();
        if !enabled {
            self.writing_until = None;
            return false;
        }
        if writing {
            self.writing_until = Some(now + DELAY);
            return true;
        }
        if let Some(remaining) = self.writing_until.and_then(|time| time.checked_duration_since(now)) {
            ctx.request_repaint_after(remaining);
            return true;
        }
        self.writing_until = None;
        false
    }
    pub(super) fn quiet_header(&mut self, ctx: &Context, reading_or_writing: bool) -> bool {
        if !self.options.adaptive {
            self.quiet_until = None;
            return false;
        }
        let now = Instant::now();
        if reading_or_writing {
            self.quiet_until = Some(now + Duration::from_millis(850));
        }
        if let Some(remaining) = self.quiet_until.and_then(|time| time.checked_duration_since(now)) {
            ctx.request_repaint_after(remaining);
            return true;
        }
        false
    }

    pub(super) fn animate_zoom(&mut self, from: u32, to: u32) {
        self.zoom = (from != to && !self.options.reduce_motion && !self.options.low_power).then_some(ZoomTransition { from, to, started: None });
    }

    pub(super) fn stop_zoom(&mut self) {
        self.zoom = None;
    }

    pub(super) fn render_zoom(&mut self, ctx: &Context, canonical: u32, interrupt: bool) -> f32 {
        if let Some(transition) = &mut self.zoom {
            if !interrupt && transition.to == canonical {
                let now = ctx.input(|i| i.time);
                let elapsed = now - *transition.started.get_or_insert(now);
                let progress = (elapsed / 0.16).clamp(0.0, 1.0);
                if progress < 1.0 {
                    let eased = progress * progress * (3.0 - 2.0 * progress);
                    ctx.request_repaint_after(Duration::from_millis(16));
                    return egui::lerp(transition.from as f32..=transition.to as f32, eased as f32) / 100.0;
                }
            }
            self.stop_zoom();
        }
        canonical as f32 / 100.0
    }

    pub fn clear_writing(&mut self) {
        self.quiet_until = None;
        self.stop_zoom();
        self.writing_until = None;
    }
}

pub(crate) fn options(ctx: &Context) -> FolioOptions {
    ctx.data(|d| d.get_temp(Id::new("folio-options"))).unwrap_or_default()
}

pub(crate) fn surface(ctx: &Context, t: &crate::theme::Tokens) -> egui::Color32 {
    if options(ctx).opaque || ctx.data(|d| d.get_temp::<bool>(Id::new("folio-busy-paper"))).unwrap_or(true) {
        t.surface_elevated
    } else {
        t.surface_elevated.gamma_multiply(0.94)
    }
}

pub(crate) fn anchor(c: Corner) -> egui::Align2 {
    use egui::Align2;
    match c {
        Corner::TopLeft => Align2::LEFT_TOP,
        Corner::TopRight => Align2::RIGHT_TOP,
        Corner::BottomLeft => Align2::LEFT_BOTTOM,
        Corner::BottomRight => Align2::RIGHT_BOTTOM,
    }
}

pub(super) fn layout(ctx: &Context) -> WorkspaceLayout {
    let size = ctx.content_rect().size() * ctx.zoom_factor();
    WorkspaceLayout::for_size(size.x, size.y)
}

fn corner_label(corner: Corner) -> &'static str {
    match corner {
        Corner::TopLeft => tl_id!("ui.folio.tl"),
        Corner::TopRight => tl_id!("ui.folio.tr"),
        Corner::BottomLeft => tl_id!("ui.folio.bl"),
        Corner::BottomRight => tl_id!("ui.folio.br"),
    }
}

fn placement(ui: &mut Ui, title: &str, position: &mut Corner) {
    ui.strong(title);
    ui.horizontal_wrapped(|ui| {
        for c in [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight] {
            ui.selectable_value(position, c, corner_label(c));
        }
    });
}

fn layout_label(layout: WorkspaceLayout) -> &'static str {
    match layout {
        WorkspaceLayout::Portrait => tl_id!("ui.folio.portrait"),
        WorkspaceLayout::Landscape => tl_id!("ui.folio.landscape"),
        WorkspaceLayout::Split => tl_id!("ui.folio.split_view"),
    }
}

fn dock_label(dock: ToolbarDock) -> &'static str {
    match dock {
        ToolbarDock::Top => tl_id!("ui.folio.edge_top"),
        ToolbarDock::Bottom => tl_id!("ui.folio.edge_bottom"),
        ToolbarDock::Left => tl_id!("ui.folio.edge_left"),
        ToolbarDock::Right => tl_id!("ui.folio.edge_right"),
    }
}

fn preview(ui: &mut Ui, draft: FolioOptions, dock: ToolbarDock, t: &crate::theme::Tokens) {
    let (page, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 92.0), egui::Sense::hover());
    let paper = crate::pictures::printout_sample(t, draft.paper);
    let p = ui.painter_at(page);
    p.rect(page, 8, paper, (1.0, t.border), egui::StrokeKind::Inside);
    let inner = page.shrink(8.0);
    let header = anchor(draft.header);
    let map = anchor(draft.map);
    use crate::icons::{self, Icon};
    use egui::{Color32, Rect, Vec2, vec2};
    let actions = [
        (true, Icon::PageStack),
        (true, Icon::Plus),
        (true, Icon::Search),
        (draft.quick_undo, Icon::Undo),
        (draft.quick_redo, Icon::Redo),
        (draft.quick_fit, Icon::ExitFullPage),
        (draft.quick_settings, Icon::Settings),
    ];
    let count = actions.iter().filter(|(visible, _)| *visible).count();
    let header_w = (12. * count as f32 + 8.).min(inner.width() * 0.39);
    let header = header.anchor_size(header.pos_in_rect(&inner), vec2(header_w, 15.0));
    let map = map
        .anchor_size(map.pos_in_rect(&if draft.header == draft.map { inner.shrink2(egui::vec2(0.0, 19.0)) } else { inner }), egui::vec2(28.0, 15.0));
    let center = match dock {
        ToolbarDock::Top => inner.center_top() + egui::vec2(0.0, 5.0),
        ToolbarDock::Bottom => inner.center_bottom() - egui::vec2(0.0, 5.0),
        ToolbarDock::Left => inner.left_center() + egui::vec2(5.0, 0.0),
        ToolbarDock::Right => inner.right_center() - egui::vec2(5.0, 0.0),
    };
    let pen_size = if dock.is_vertical() { egui::vec2(10.0, 33.0) } else { egui::vec2(54.0, 10.0) };
    // Give each control the same visual cues as its full-size counterpart.
    let fg = if crate::theme::contrast(paper, Color32::BLACK) > 4.5 { Color32::BLACK } else { Color32::WHITE };
    let ink = crate::theme::mix(paper, fg, 0.36);
    let origin = inner.center() - vec2((inner.width() * 0.18).min(60.), 10.);
    for (i, ratio) in [0.55, 1., 0.78].into_iter().enumerate() {
        let start = origin + vec2(0., 10. * i as f32);
        p.line_segment([start, start + vec2((inner.width() * 0.36).min(120.) * ratio, 0.)], (if i == 0 { 3. } else { 1.5 }, ink));
    }
    let pens = Rect::from_center_size(center, pen_size);
    for rect in [header, map, pens] {
        p.rect(rect, 5, t.surface_elevated, (1.0, t.border), egui::StrokeKind::Inside);
    }
    let pitch = (header_w - 6.) / count as f32;
    for (i, (_, icon)) in actions.into_iter().filter(|(visible, _)| *visible).enumerate() {
        let at = header.left_center() + vec2(3. + (i as f32 + 0.5) * pitch, 0.);
        icons::paint(&p, Rect::from_center_size(at, Vec2::splat(pitch.min(10.))), icon, t.text);
    }
    p.rect(Rect::from_center_size(map.center(), vec2(13., 7.)), 1, t.row_selected, (1., t.accent_text), egui::StrokeKind::Inside);
    for (i, colour) in [t.text, t.accent_text, t.link].into_iter().enumerate() {
        let delta = if dock.is_vertical() { vec2(0., 9.) } else { vec2(14., 0.) };
        p.circle_filled(center + delta * (i as f32 - 1.), 2.5, colour);
    }
}

pub(super) fn search_matches(query: &str, labels: &[&str]) -> bool {
    let text = labels.join(" ").to_lowercase();
    query.split_whitespace().all(|word| text.contains(&word.to_lowercase()))
}

impl NocturneApp {
    pub(super) fn open_canvas_settings(&mut self) {
        self.dialog = Some(Dialog::CanvasSettings(self.folio.options));
    }

    pub(super) fn canvas_settings(&mut self, ctx: &Context, draft: &mut FolioOptions) -> bool {
        let t = self.tokens;
        let mut save = false;
        let mut reset = false;
        let mut cancel = false;
        let mut destination = None;
        let mut general = false;
        let query_id = Id::new("folio-settings-query");
        let profile_id = Id::new("folio-settings-profile");
        let mut query = ctx.data(|d| d.get_temp::<String>(query_id)).unwrap_or_default();
        let mut profile = ctx.data(|d| d.get_temp::<WorkspaceLayout>(profile_id)).unwrap_or_else(|| layout(ctx));
        let base_dock = self.session.studio_options_for(profile == WorkspaceLayout::Landscape).toolbar_dock;
        let response = Modal::new("canvas-preferences", tl_id!("ui.settings")).width(525.0).max_height_fraction(0.94).show_with_footer(
            ctx,
            &t,
            |ui| {
                ui.spacing_mut().interact_size.y = 36.0;
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 5.0);
                ui.add(egui::TextEdit::singleline(&mut query).hint_text(tl_id!("ui.folio.search_settings")).desired_width(f32::INFINITY));
                let placement_title = tl_id!("ui.folio.workspace_layout");
                let paper_title = tl_id!("ui.folio.paper");
                let quick_title = tl_id!("ui.folio.quick_actions");
                let show_layout =
                    search_matches(&query, &[placement_title, tl_id!("ui.folio.header"), tl_id!("ui.minimap"), tl_id!("ui.folio.pen_dock")]);
                let show_paper =
                    search_matches(&query, &[paper_title, tl_id!("ui.folio.warm"), tl_id!("ui.folio.night"), tl_id!("ui.folio.original")]);
                let show_quick =
                    search_matches(&query, &[quick_title, tl_id!("ui.undo"), tl_id!("ui.redo"), tl_id!("ui.fit_all_content"), tl_id!("ui.settings")]);
                if show_layout || show_paper || show_quick {
                    let dock = draft.placement(profile).pens.map_or(base_dock, Into::into);
                    preview(ui, draft.resolved(profile), dock, &t);
                }
                if show_layout {
                    ui.strong(placement_title);
                    ui.horizontal_wrapped(|ui| {
                        for value in [WorkspaceLayout::Portrait, WorkspaceLayout::Landscape, WorkspaceLayout::Split] {
                            ui.selectable_value(&mut profile, value, layout_label(value));
                        }
                    });
                    let resolved = draft.resolved(profile);
                    let selected = draft.placement_mut(profile);
                    for (title, option, current) in
                        [(tl_id!("ui.folio.header"), &mut selected.header, resolved.header), (tl_id!("ui.minimap"), &mut selected.map, resolved.map)]
                    {
                        let mut current_value = current;
                        placement(ui, title, &mut current_value);
                        if current_value != current {
                            *option = Some(current_value);
                        }
                    }
                    ui.strong(tl_id!("ui.folio.pen_dock"));
                    let mut edge = selected.pens.map_or(base_dock, Into::into);
                    ui.horizontal_wrapped(|ui| {
                        for dock in ToolbarDock::ALL {
                            if ui.selectable_value(&mut edge, dock, dock_label(dock)).clicked() {
                                selected.pens = Some(dock.into());
                            }
                        }
                    });
                    reset = touch_button(ui, tl_id!("ui.folio.reset"), ButtonKind::Secondary, true, &t).clicked();
                    ui.separator();
                }
                if show_paper {
                    ui.strong(paper_title);
                    ui.horizontal_wrapped(|ui| {
                        for (value, label) in [
                            (Paper::Auto, tl_id!("ui.folio.auto")),
                            (Paper::Original, tl_id!("ui.folio.original")),
                            (Paper::Warm, tl_id!("ui.folio.warm")),
                            (Paper::Night, tl_id!("ui.folio.night")),
                        ] {
                            ui.selectable_value(&mut draft.paper, value, label);
                        }
                    });
                    ui.separator();
                }
                if show_quick {
                    ui.strong(quick_title);
                    for (field, label) in [
                        (&mut draft.quick_undo, tl_id!("ui.undo")),
                        (&mut draft.quick_redo, tl_id!("ui.redo")),
                        (&mut draft.quick_fit, tl_id!("ui.fit_all_content")),
                        (&mut draft.quick_settings, tl_id!("ui.settings")),
                    ] {
                        ui.checkbox(field, label);
                    }
                    ui.separator();
                }
                let mut matched = show_layout || show_paper || show_quick;
                for (field, label) in [
                    (&mut draft.adaptive, tl_id!("ui.folio.adaptive")),
                    (&mut draft.smart_zoom, tl_id!("ui.folio.zoom")),
                    (&mut draft.peek_links, tl_id!("ui.folio.links")),
                    (&mut draft.low_power, tl_id!("ui.folio.energy")),
                    (&mut draft.reduce_motion, tl_id!("ui.folio.motion")),
                    (&mut draft.opaque, tl_id!("ui.folio.opaque")),
                ] {
                    if search_matches(&query, &[label]) {
                        matched = true;
                        if crate::tool_settings::switch(ui, label, *field, &t).clicked() {
                            *field = !*field;
                        }
                    }
                }
                for (label, action) in [
                    (tl_id!("ui.theme"), ribbon::Act::OpenThemes),
                    (tl_id!("ui.tool_settings"), ribbon::Act::ToggleToolSettings),
                    (tl_id!("ui.folio.notebook_safety"), ribbon::Act::Recovery),
                    (tl_id!("ui.beta.updates"), ribbon::Act::BetaUpdates),
                    (tl_id!("ui.beta.help"), ribbon::Act::BetaHelp),
                ] {
                    if search_matches(&query, &[label]) {
                        matched = true;
                        if touch_button(ui, label, ButtonKind::Secondary, true, &t).clicked() {
                            destination = Some(action);
                        }
                    }
                }
                if search_matches(&query, &[tl_id!("ui.folio.general_settings"), tl_id!("ui.folio.language"), tl_id!("ui.default_format")]) {
                    matched = true;
                    if touch_button(ui, tl_id!("ui.folio.general_settings"), ButtonKind::Secondary, true, &t).clicked() {
                        general = true;
                    }
                }
                if !matched {
                    ui.label(tl_id!("ui.folio.no_matches"));
                }
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    cancel = touch_button(ui, tl_id!("ui.cancel"), ButtonKind::Secondary, true, &t).clicked() || cancel;
                    save = touch_button(ui, tl_id!("ui.save"), ButtonKind::Primary, true, &t).clicked();
                });
            },
        );
        if reset {
            *draft.placement_mut(profile) = Default::default();
        }
        let close = if let Some(action) = destination {
            self.ribbon_act(action);
            true
        } else if general {
            self.backstage = Some("Options");
            true
        } else if cancel || response.closed {
            true
        } else if save && self.run("ui.folio", &draft.params()).is_some() {
            self.folio.options = *draft;
            true
        } else {
            false
        };
        ctx.data_mut(|d| {
            d.insert_temp(query_id, if close { String::new() } else { query });
            if close {
                d.remove::<WorkspaceLayout>(profile_id);
            } else {
                d.insert_temp(profile_id, profile);
            }
        });
        !close
    }
}

pub(super) struct Peek {
    dir: PathBuf,
    href: String,
    title: String,
    body: Preview,
}
enum Preview {
    Equation(String),
    Pdf(workspace::PdfExcerptPreview),
    Text(String, Option<crate::library_thumbs::CachedThumb>),
    Missing,
}

impl NocturneApp {
    pub(super) fn peek_link(&mut self, dir: &Path, href: &str) {
        let mut title = String::new();
        let body = if workspace::is_pdf_excerpt_link(href) {
            self.pdf_excerpt_target(dir, href).map_or(Preview::Missing, Preview::Pdf)
        } else if let Ok(page) = nocturne_store::page::load_page(dir) {
            title = page.title;
            let stored;
            let blocks = if let Some(ed) = self.editor.as_ref().filter(|ed| ed.dir == dir) {
                ed.blocks.as_slice()
            } else {
                stored = nocturne_formats::boxes::read(page.format, &page.body).0;
                stored.as_slice()
            };
            if let Some(label) = nocturne_formats::equations::fragment(href) {
                nocturne_formats::equations::locate(blocks, label).and_then(|i| blocks.get(i)).map_or(Preview::Missing, |b| match b {
                    nocturne_formats::Block::MathBlock(tex) => Preview::Equation(nocturne_formats::equations::split_label(tex).0.to_owned()),
                    _ => Preview::Missing,
                })
            } else {
                let mut lines = String::new();
                for b in blocks {
                    let line = crate::pageedit::caret_text(b);
                    if !line.trim().is_empty() {
                        if !lines.is_empty() {
                            lines.push('\n');
                        }
                        lines.extend(line.chars().take(1800));
                        if lines.len() >= 1800 {
                            lines.push('…');
                            break;
                        }
                    }
                }
                let thumb = nocturne_store::page::load_ink_drawing(dir).map(|drawing| {
                    let (aspect, strokes) = crate::library_thumbs::normalize_drawing(&drawing);
                    crate::library_thumbs::CachedThumb {
                        image_revision: 0,
                        title: String::new(),
                        paper: None,
                        page_colour: None,
                        aspect,
                        lines: Vec::new(),
                        strokes,
                        printout: None,
                    }
                });
                Preview::Text(lines, thumb)
            }
        } else {
            Preview::Missing
        };
        self.dialog = Some(Dialog::Peek(Box::new(Peek { dir: dir.to_owned(), href: href.to_owned(), title, body })));
    }
    pub(super) fn peek_panel(&mut self, ctx: &Context, p: &Peek) -> bool {
        let t = self.tokens;
        let mut open = false;
        let mut close = false;
        let resp = Modal::new("link-preview", tl_id!("ui.folio.preview")).width(520.0).max_height_fraction(0.8).show_with_footer(
            ctx,
            &t,
            |ui| {
                if !p.title.is_empty() {
                    ui.strong(&p.title);
                }
                match &p.body {
                    Preview::Missing => {
                        ui.colored_label(t.warn, tl_id!("ui.folio.missing"));
                    }
                    Preview::Equation(formula) => {
                        crate::mathview::display(ui, formula, 22.0, t.strong);
                    }
                    Preview::Pdf(preview) => {
                        preview.show(ui);
                    }
                    Preview::Text(text, thumb) => {
                        ui.label(text);
                        if let Some(thumb) = thumb {
                            let (clip, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 158.0), egui::Sense::hover());
                            ui.painter().rect_filled(clip, 8.0, t.editor);
                            crate::library_thumbs::paint_thumb_strokes(&ui.painter_at(clip), clip.shrink(5.0), thumb, t.theme.mode.is_dark());
                        }
                    }
                }
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    close = touch_button(ui, tl_id!("ui.close"), ButtonKind::Secondary, true, &t).clicked();
                    open = touch_button(ui, tl_id!("ui.folio.open"), ButtonKind::Primary, !matches!(p.body, Preview::Missing), &t).clicked();
                });
            },
        );
        if open {
            if workspace::is_pdf_excerpt_link(&p.href) {
                if !self.go_to_pdf_excerpt(&p.dir, &p.href) {
                    self.complain(tl_id!("ui.folio.missing"));
                }
            } else {
                self.open_path(&path_str(&p.dir));
                if let Some(label) = nocturne_formats::equations::fragment(&p.href) {
                    self.jump_to_equation(ctx, &p.dir, label);
                }
            }
        }
        !open && !close && !resp.closed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum SaveState {
    #[default]
    Local,
    Temporary,
    Editing,
    Syncing,
    Pending,
    Attention,
}
impl SaveState {
    pub(super) fn new(dirty: bool, failed: bool, syncing: bool, pending: bool, temporary: bool) -> Self {
        if temporary {
            Self::Temporary
        } else if failed {
            Self::Attention
        } else if dirty {
            Self::Editing
        } else if syncing {
            Self::Syncing
        } else if pending {
            Self::Pending
        } else {
            Self::Local
        }
    }
    pub(crate) fn for_header(ctx: &Context) -> Option<Self> {
        // Session-only hosts already show a persistent storage warning. Keep
        // recovery in the page menu without duplicating that warning here.
        ctx.data(|d| d.get_temp::<Self>(Id::new("folio-save"))).filter(|state| *state != Self::Temporary)
    }
    pub(crate) fn button(self, ui: &mut Ui, t: &crate::theme::Tokens) -> bool {
        let state = self;
        let label = tl_id!("ui.folio.status");
        let detail = match state {
            Self::Temporary => tl_id!("ui.kept_in_this_tab"),
            Self::Attention => tl_id!("ui.folio.check"),
            Self::Local => tl_id!("ui.saved"),
            Self::Editing => tl_id!("ui.folio.saving"),
            Self::Syncing => tl_id!("ui.syncing_short"),
            Self::Pending => tl_id!("ui.folio.pending"),
        };
        let (rect, r) = ui.allocate_exact_size(egui::Vec2::splat(crate::tablet_chrome::STUDIO_TARGET), egui::Sense::click());
        let hint = format!("{label} · {detail}");
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &hint));
        crate::tablet_chrome::paint_studio_btn_chrome(ui, rect, &r, false, true, t);
        let c = rect.center();
        let fg = match state {
            Self::Attention | Self::Temporary => t.warn,
            Self::Local => t.muted,
            _ => t.accent_text,
        };
        let line = egui::Stroke::new(1.7, fg);
        let painter = ui.painter();
        painter.circle_stroke(c, 9.0, line);
        let v = egui::vec2;
        match state {
            Self::Attention | Self::Temporary => {
                painter.line_segment([c - v(0., 5.), c + v(0., 1.)], line);
                painter.circle_filled(c + v(0., 4.), 1.2, fg);
            }
            Self::Local => {
                painter.add(egui::Shape::line(vec![c + v(-4., 0.), c + v(-1., 3.), c + v(5., -3.)], line));
            }
            Self::Editing => {
                painter.circle_filled(c, 3.8, fg);
            }
            Self::Pending | Self::Syncing => {
                painter.add(egui::Shape::line(vec![c - v(0., 5.), c, c + v(4., 2.)], line));
            }
        }
        r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(hint).clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, vec2};
    use nocturne_engine::{LibraryView, Session};
    use nocturne_store::{Settings, page, testing::TempDir};
    fn app(name: &str) -> (TempDir, NocturneApp, PathBuf) {
        let tmp = TempDir::new(name);
        let settings = Settings::at(tmp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let mut session = Session::new(&tmp.path().join("notes"), settings).expect("session");
        session.set_library_view(LibraryView::StudioGrid);
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
        let mut app = NocturneApp::new(session);
        page::save_body(&sample.md_page, "See the equation").expect("text");
        app.open_page(&sample.md_page);
        (tmp, app, sample.md_page)
    }

    #[test]
    fn equation_peek_preserves_caret_camera_and_open_page() {
        let (_tmp, mut app, source) = app("folio-preview");
        let target = nocturne_store::ops::create_node(
            source.parent().expect("section"),
            "Result",
            nocturne_model::NodeKind::Page,
            None,
            &app.session.settings,
        )
        .expect("page");
        page::save_body(&target, "$$\nx=1 \\label{test}\n$$\n").expect("equation");
        let ctx = Context::default();
        let caret = crate::pageedit::Caret { text: "See the equation".into(), selection: (4, 7), ..Default::default() };
        app.editor.as_mut().expect("editor").caret = Some(caret.clone());
        app.zoom_percent = 150;
        app.canvas_pan = vec2(36.0, 98.0);
        app.page_scroll_y = 63.;
        app.folio.options.peek_links = true;
        app.follow_link(&ctx, "../result/#eq-test");
        let Some(Dialog::Peek(preview)) = app.dialog.take() else { panic!("expected a preview") };
        assert!(matches!(&preview.body,Preview::Equation(text) if text=="x=1"));
        let editor = app.editor.as_ref().expect("editor");
        assert_eq!(editor.caret, Some(caret));
        assert_eq!(editor.dir, source);
        assert_eq!(app.canvas_pan, vec2(36.0, 98.0));
        assert_eq!(app.zoom_percent, 150);
        assert_eq!(app.page_scroll_y, 63.);
        app.follow_link(&ctx, "../result/#eq-no-such-equation");
        assert!(matches!(app.dialog.take(),Some(Dialog::Peek(p)) if matches!(p.body,Preview::Missing)));
    }

    #[test]
    fn header_and_map_do_not_obscure_each_other_in_the_same_corner() {
        let room = Rect::from_min_size(Pos2::ZERO, vec2(540., 690.));
        let pen = Rect::from_min_size(egui::pos2(14., 180.), vec2(60., 360.));
        for corner in [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight] {
            let pivot = anchor(corner);
            let header = pivot.anchor_size(pivot.pos_in_rect(&room.shrink(12.)), vec2(282., 48.));
            let free = crate::minimap::clear_controls(room, Some(header), Some(pen), corner);
            let chip = pivot.anchor_size(pivot.pos_in_rect(&free.shrink(12.)), vec2(94., 44.));
            assert!(room.contains_rect(chip) && !chip.intersects(header) && !chip.intersects(pen), "{corner:?}");
        }
    }

    #[test]
    fn status_opens_recovery_and_bottom_header_opens_preferences() {
        use egui_kittest::kittest::Queryable;
        let (_tmp, mut app, _) = app("folio-status");
        app.folio.options.header = Corner::BottomRight;
        app.folio.options.map = Corner::BottomRight;
        app.set_minimap_mode("collapsed");
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(1024., 768.))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        h.run_steps(5);
        let header = h.state().header_pill_rect.expect("header");
        assert!(header.min.x > 512. && header.min.y > 620.);
        let map = h.ctx.memory(|m| m.area_rect(egui::Id::new("infinite-canvas-minimap"))).expect("map");
        assert!(!header.intersects(map));
        let pen = h.state().pencil_pill_rect.expect("pen");
        assert!(!header.intersects(pen) && !pen.intersects(map));
        h.query_by_label_contains("Save and sync status").expect("save status").click();
        h.run_steps(4);
        assert!(matches!(h.state().dialog, Some(Dialog::Recovery(_))));
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        h.query_by_label("More...").expect("page menu").click();
        h.run_steps(4);
        h.query_by_label("View").expect("view").click();
        h.run_steps(4);
        h.query_by_label("Canvas preferences").expect("preferences").click();
        h.run_steps(4);
        assert!(matches!(h.state().dialog, Some(Dialog::CanvasSettings(_))));
        h.query_by_label("Warm").expect("paper").click();
        h.run_steps(3);
        h.query_by_label("Save").expect("save button").click();
        h.run_steps(3);
        assert_eq!(FolioOptions::load(&h.state().session.settings).paper, Paper::Warm);
    }

    #[test]
    fn command_search_opens_a_result_without_editing_the_page() {
        use egui_kittest::kittest::Queryable;
        let (_tmp, mut app, _) = app("folio-catalogue");
        let text = app.body().map(str::to_owned);
        app.set_commands_open(true);
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(1024., 768.))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        h.run_steps(5);
        h.get_by_label("Search commands").click();
        h.run_steps(5);
        h.input_mut().events.push(egui::Event::Text("feedback".into()));
        h.run_steps(3);
        assert!(h.query_by_label("Notebook Safety").is_none());
        h.get_by_label("Help & feedback").click();
        h.run_steps(4);
        assert!(matches!(h.state().dialog, Some(Dialog::Beta(_))));
        assert!(!h.state().commands_open);
        assert_eq!(h.state().body(), text.as_deref());
    }

    #[test]
    fn settings_search_accepts_case_insensitive_words_in_any_order() {
        assert!(search_matches("paPER warm", &["Printout paper", "Warm"]));
        assert!(!search_matches("paper zen", &["Printout paper", "Warm"]));
    }

    #[test]
    fn delayed_tools_reset_on_navigation_and_manual_reopen() {
        let ctx = Context::default();
        let mut state = State::default();
        assert!(state.hide_tools(&ctx, true, true));
        assert!(state.hide_tools(&ctx, true, false));
        state.clear_writing();
        assert!(!state.hide_tools(&ctx, true, false));
        assert!(state.hide_tools(&ctx, true, true));
        assert!(!state.hide_tools(&ctx, false, false));
        state.writing_until = Some(Instant::now() - Duration::from_secs(1));
        assert!(!state.hide_tools(&ctx, true, false));
        assert_eq!(SaveState::new(false, true, false, false, false), SaveState::Attention);
        assert_eq!(SaveState::new(false, false, false, true, false), SaveState::Pending);
        assert_eq!(SaveState::new(false, false, false, false, true), SaveState::Temporary);
    }
}
