//! Per-device presentation. No canvas options or preview state are serialized to a page.
use super::{Dialog, Instant, NocturneApp, path_str, workspace};
use crate::{
    modal::{ButtonKind, Modal, touch_button},
    tl_id,
};
use egui::{Context, Id, Ui};
use nocturne_engine::folio::{Corner, FolioOptions, Paper};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Default)]
pub(super) struct State {
    pub options: FolioOptions,
    pub sync_failure: Option<String>,
    pub pending_before_sync: bool,
    writing_until: Option<Instant>,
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
    pub fn clear_writing(&mut self) {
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

fn placement(ui: &mut Ui, title: &str, position: &mut Corner) {
    ui.strong(title);
    ui.horizontal_wrapped(|ui| {
        for (c, label) in [
            (Corner::TopLeft, tl_id!("ui.folio.tl")),
            (Corner::TopRight, tl_id!("ui.folio.tr")),
            (Corner::BottomLeft, tl_id!("ui.folio.bl")),
            (Corner::BottomRight, tl_id!("ui.folio.br")),
        ] {
            ui.selectable_value(position, c, label);
        }
    });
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
        let response = Modal::new("canvas-preferences", tl_id!("ui.folio.settings")).width(525.0).max_height_fraction(0.94).show_with_footer(
            ctx,
            &t,
            |ui| {
                ui.spacing_mut().interact_size.y = 44.0;
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 5.0);
                placement(ui, tl_id!("ui.folio.header"), &mut draft.header);
                placement(ui, tl_id!("ui.minimap"), &mut draft.map);
                reset = touch_button(ui, tl_id!("ui.folio.reset"), ButtonKind::Secondary, true, &t).clicked();
                ui.separator();
                ui.strong(tl_id!("ui.folio.paper"));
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
                for (field, label) in [
                    (&mut draft.smart_zoom, tl_id!("ui.folio.zoom")),
                    (&mut draft.peek_links, tl_id!("ui.folio.links")),
                    (&mut draft.low_power, tl_id!("ui.folio.energy")),
                    (&mut draft.reduce_motion, tl_id!("ui.folio.motion")),
                    (&mut draft.opaque, tl_id!("ui.folio.opaque")),
                ] {
                    if crate::tool_settings::switch(ui, label, *field, &t).clicked() {
                        *field = !*field;
                    }
                }
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    cancel = touch_button(ui, tl_id!("ui.cancel"), ButtonKind::Secondary, true, &t).clicked();
                    save = touch_button(ui, tl_id!("ui.save"), ButtonKind::Primary, true, &t).clicked();
                });
            },
        );
        if cancel || response.closed {
            return false;
        }
        if reset {
            draft.header = Corner::TopLeft;
            draft.map = Corner::TopRight;
            let restored = FolioOptions { header: draft.header, map: draft.map, ..self.folio.options };
            if self.run("ui.folio", &restored.params()).is_some() {
                self.folio.options = restored;
                self.session.use_floating_pencils();
                self.say(tl_id!("ui.folio.applied"));
                return false;
            }
        }
        if save && self.run("ui.folio", &draft.params()).is_some() {
            self.folio.options = *draft;
            return false;
        }
        true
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
            let free = crate::minimap::clear_controls(room, Some(header), Some(pen), true, corner);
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
