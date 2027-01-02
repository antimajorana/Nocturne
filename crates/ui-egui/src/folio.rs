//! Per-device presentation. No canvas options or preview state are serialized to a page.
use super::{Dialog, Instant, NocturneApp, path_str, ribbon, workspace};
use crate::{
    modal::{ButtonKind, Modal, touch_button},
    tl_id,
};
use egui::{Context, Id, Ui};
use nocturne_engine::ToolbarDock;
use nocturne_engine::folio::{Corner, FolioOptions, Paper, WorkspaceLayout};
use nocturne_model::PaperColor;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Default)]
pub(super) struct State {
    pub options: FolioOptions,
    pub default_paper: Option<PaperColor>,
    paper_draft: PaperDraft,
    pub active_layout: Option<WorkspaceLayout>,
    pub sync_failure: Option<String>,
    pub pending_before_sync: bool,
    section: Option<Section>,
    query: String,
    profile: Option<WorkspaceLayout>,
    layout_item: LayoutItem,
    writing_until: Option<Instant>,
    quiet_until: Option<Instant>,
    zoom: Option<ZoomTransition>,
}

struct ZoomTransition {
    from: u32,
    to: u32,
    started: Option<f64>,
}

/// Keep the last swatch while the user compares it to the theme.
#[derive(Default)]
struct PaperDraft {
    follow_theme: bool,
    custom: Option<PaperColor>,
}

impl PaperDraft {
    fn colour(&self) -> Option<PaperColor> {
        self.custom.filter(|_| !self.follow_theme)
    }
}

impl State {
    pub fn load(settings: &nocturne_store::Settings) -> Self {
        Self { options: FolioOptions::load(settings), default_paper: nocturne_engine::folio::default_paper(settings), ..Self::default() }
    }
    pub(super) fn publish_paper(&self, data: &mut egui::util::IdTypeMap, settings_open: bool) {
        let colour = if settings_open && self.section == Some(Section::DefaultPaper) { self.paper_draft.colour() } else { self.default_paper };
        data.insert_temp(Id::new("folio-default-paper"), colour);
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

pub(super) fn saved_paper(dir: &Path) -> Option<PaperColor> {
    nocturne_store::page::appearance(dir).ok().and_then(|(_, c)| c.as_deref().and_then(PaperColor::parse))
}

/// Resolve at paint time only. Neither an inherited colour nor a live
/// preference preview belongs in the page metadata or thumbnail cache.
pub(crate) fn paper_colour(ctx: &Context, page: Option<PaperColor>) -> Option<PaperColor> {
    page.or_else(|| ctx.data(|d| d.get_temp::<Option<PaperColor>>(Id::new("folio-default-paper"))).flatten())
}

pub(crate) fn options(ctx: &Context) -> FolioOptions {
    ctx.data(|d| d.get_temp(Id::new("folio-options"))).unwrap_or_default()
}

pub(crate) fn surface(ctx: &Context, t: &crate::theme::Tokens) -> egui::Color32 {
    if options(ctx).opaque
        || t.theme.accent == crate::theme::Accent::HighContrast
        || ctx.data(|d| d.get_temp::<bool>(Id::new("folio-busy-paper"))).unwrap_or(true)
    {
        t.surface_elevated
    } else {
        let alpha = if t.theme.accent == crate::theme::Accent::Glass { 0.86 } else { 0.94 };
        t.surface_elevated.gamma_multiply(alpha)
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

fn layout_label(layout: WorkspaceLayout) -> &'static str {
    match layout {
        WorkspaceLayout::Portrait => tl_id!("ui.folio.portrait"),
        WorkspaceLayout::Landscape => tl_id!("ui.folio.landscape"),
        WorkspaceLayout::Split => tl_id!("ui.folio.split_view"),
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
enum LayoutItem {
    #[default]
    Pens,
    Header,
    Map,
}

impl LayoutItem {
    fn label(self) -> &'static str {
        match self {
            Self::Pens => tl_id!("ui.folio.pen_dock"),
            Self::Header => tl_id!("ui.folio.header"),
            Self::Map => tl_id!("ui.minimap"),
        }
    }
}

fn preview(ui: &mut Ui, paper: egui::Color32, draft: FolioOptions, dock: ToolbarDock, t: &crate::theme::Tokens, item: Option<&mut LayoutItem>) {
    let interactive = item.is_some();
    let (page, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), if interactive { 154. } else { 92. }), egui::Sense::hover());
    let p = ui.painter_at(page);
    p.rect(page, 8, paper, (1.0, t.border), egui::StrokeKind::Inside);
    let inner = page.shrink(if interactive { 19. } else { 8. });
    let header = anchor(draft.header);
    let map = anchor(draft.map);
    use crate::icons::{self, Icon};
    use egui::{Color32, Rect, Vec2, vec2};
    let actions = [
        (true, Icon::PageStack),
        (true, Icon::AddPage),
        (true, Icon::Search),
        (draft.quick_undo, Icon::Undo),
        (draft.quick_redo, Icon::Redo),
        (draft.quick_fit, Icon::ExitFullPage),
        (draft.quick_settings, Icon::Settings),
    ];
    let count = actions.iter().filter(|(visible, _)| *visible).count();
    let header_w = (12. * count as f32 + 8.).min(inner.width() * 0.35);
    let header = header.anchor_size(header.pos_in_rect(&inner), vec2(header_w, 15.0));
    // When the header and map share a corner, reserve a separate row for
    // the map. A vertical pencil case on this edge gets the centre slot.
    let same = draft.header == draft.map;
    let map_area = if same && interactive {
        inner.shrink2(vec2(if dock.is_vertical() { 56. } else { 0. }, 48.))
    } else if same {
        inner.shrink2(vec2(0., 19.))
    } else {
        inner
    };
    let map = map.anchor_size(map.pos_in_rect(&map_area), vec2(28.0, 15.0));
    // Give each control the same visual cues as its full-size counterpart.
    let fg = if crate::theme::contrast(paper, Color32::BLACK) > 4.5 { Color32::BLACK } else { Color32::WHITE };
    let ink = crate::theme::mix(paper, fg, 0.36);
    let origin = inner.center() - vec2((inner.width() * 0.18).min(60.), 10.);
    for (i, ratio) in [0.55, 1., 0.78].into_iter().enumerate() {
        let start = origin + vec2(0., 10. * i as f32);
        p.line_segment([start, start + vec2((inner.width() * 0.36).min(120.) * ratio, 0.)], (if i == 0 { 3. } else { 1.5 }, ink));
    }
    let center = match dock {
        ToolbarDock::Top => inner.center_top() + vec2(0., 5.),
        ToolbarDock::Bottom => inner.center_bottom() - vec2(0., 5.),
        ToolbarDock::Left => inner.left_center() + vec2(5., 0.),
        ToolbarDock::Right => inner.right_center() - vec2(5., 0.),
    };
    let pen_size = if dock.is_vertical() { vec2(10., 33.) } else { vec2(54., 10.) };
    let pens = Rect::from_center_size(center, pen_size);
    if let Some(selected) = item {
        for (part, rect) in [(LayoutItem::Pens, pens), (LayoutItem::Header, header), (LayoutItem::Map, map)] {
            let hit = Rect::from_center_size(rect.center(), rect.size().max(Vec2::splat(44.)));
            let response = ui.interact(hit, ui.id().with(part), egui::Sense::click());
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, *selected == part, part.label()));
            if response.gained_focus() {
                response.scroll_to_me(None);
            }
            if response.clicked() {
                *selected = part;
            }
            if *selected == part || response.hovered() || response.has_focus() {
                let colour = if *selected == part { t.accent_text } else { t.muted };
                p.rect(
                    rect.expand(5.),
                    t.radius(9),
                    t.surface_elevated,
                    (if response.has_focus() { 3. } else { 1.8 }, colour),
                    egui::StrokeKind::Inside,
                );
            }
            response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(part.label());
        }
    }
    for rect in [header, map] {
        p.rect(rect, t.radius(5), t.surface_elevated, (1.0, t.border), egui::StrokeKind::Inside);
    }
    let pitch = (header_w - 6.) / count as f32;
    for (i, (_, icon)) in actions.into_iter().filter(|(visible, _)| *visible).enumerate() {
        let at = header.left_center() + vec2(3. + (i as f32 + 0.5) * pitch, 0.);
        icons::paint(&p, Rect::from_center_size(at, Vec2::splat(pitch.min(10.))), icon, t.text);
    }
    p.rect(Rect::from_center_size(map.center(), vec2(13., 7.)), 1, t.row_selected, (1., t.accent_text), egui::StrokeKind::Inside);
    p.rect(pens, 5, t.surface_elevated, (1., t.border), egui::StrokeKind::Inside);
    for (i, colour) in [t.text, t.accent_text, t.link].into_iter().enumerate() {
        let delta = if dock.is_vertical() { vec2(0., 9.) } else { vec2(14., 0.) };
        p.circle_filled(center + delta * (i as f32 - 1.), 2.5, colour);
    }
}

/// Briefly tint the existing title rule on navigation. Neither the text nor the ink
/// moves or dims, and a reload of the same page does not replay the transition.
pub(super) fn title_rule(ctx: &Context, path: &Path, t: &crate::theme::Tokens) -> egui::Color32 {
    let key = Id::new("folio-title-rule");
    let page = Id::new(path);
    let now = ctx.input(|i| i.time);
    let opts = options(ctx);
    let motion = !opts.reduce_motion && !opts.low_power && ctx.global_style().animation_time > 0.;
    let start = ctx.data_mut(|d| {
        let start = match d.get_temp::<(Id, Option<f64>)>(key) {
            Some((previous, _)) if previous != page && motion => Some(now),
            Some((_, start)) if motion => start.filter(|at| now - at < 0.18),
            _ => None,
        };
        d.insert_temp(key, (page, start));
        start
    });
    let Some(at) = start else {
        return t.faint;
    };
    ctx.request_repaint();
    #[allow(clippy::cast_possible_truncation)]
    let remaining = (1. - (now - at) / 0.18).clamp(0., 1.) as f32;
    t.faint.lerp_to_gamma(t.accent_text, 0.55 * remaining * remaining)
}

pub(crate) fn search_matches(query: &str, labels: &[&str]) -> bool {
    let text = labels.join(" ").to_lowercase();
    query.split_whitespace().all(|word| text.contains(&word.to_lowercase()))
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Section {
    Layout,
    Quick,
    Paper,
    Reading,
    Interface,
    DefaultPaper,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::Layout => tl_id!("ui.folio.workspace_layout"),
            Self::Quick => tl_id!("ui.folio.quick_actions"),
            Self::Paper => tl_id!("ui.folio.paper"),
            Self::Reading => tl_id!("ui.folio.reading"),
            Self::DefaultPaper => tl_id!("ui.paper_default"),
            Self::Interface => tl_id!("ui.folio.general_settings"),
        }
    }

    fn switches(self, draft: &mut FolioOptions) -> Vec<(&'static str, &mut bool)> {
        match self {
            Self::Reading => vec![
                (tl_id!("ui.folio.adaptive"), &mut draft.adaptive),
                (tl_id!("ui.folio.zoom"), &mut draft.smart_zoom),
                (tl_id!("ui.folio.links"), &mut draft.peek_links),
                (tl_id!("ui.folio.energy"), &mut draft.low_power),
                (tl_id!("ui.folio.motion"), &mut draft.reduce_motion),
                (tl_id!("ui.folio.opaque"), &mut draft.opaque),
            ],
            Self::Quick => vec![
                (tl_id!("ui.undo"), &mut draft.quick_undo),
                (tl_id!("ui.redo"), &mut draft.quick_redo),
                (tl_id!("ui.fit_all_content"), &mut draft.quick_fit),
                (tl_id!("ui.settings"), &mut draft.quick_settings),
            ],
            _ => Vec::new(),
        }
    }
}

enum Destination {
    Section(Section),
    Action(ribbon::Act),
}

fn settings_index(ui: &mut Ui, query: &mut String, page: bool, t: &crate::theme::Tokens) -> Option<Destination> {
    use crate::{icons::Icon, tablet_chrome::button_row};
    use Destination::Action;
    ui.spacing_mut().interact_size.y = crate::tablet_chrome::STUDIO_TARGET;
    ui.spacing_mut().item_spacing = egui::vec2(4., 0.);
    let search = egui::Frame::NONE.fill(t.faint).corner_radius(t.radius(13)).inner_margin(egui::Margin::symmetric(6, 0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let (icon, _) = ui.allocate_exact_size(egui::vec2(28., 44.), egui::Sense::hover());
            crate::icons::paint(ui.painter(), egui::Rect::from_center_size(icon.center(), egui::vec2(22., 22.)), Icon::Search, t.muted);
            let has_query = !query.is_empty();
            let w = ui.available_width() - if has_query { 48. } else { 0. };
            let edit = ui.add_sized(
                [w.max(44.), 44.],
                egui::TextEdit::singleline(query)
                    .frame(egui::Frame::NONE)
                    .hint_text(tl_id!("ui.folio.search_settings"))
                    .vertical_align(egui::Align::Center),
            );
            ui.ctx().accesskit_node_builder(edit.id, |node| node.set_label(tl_id!("ui.folio.search_settings")));
            if has_query && crate::modal::dismiss_button(ui, tl_id!("ui.library_clear_search"), t).clicked() {
                query.clear();
                edit.request_focus();
            }
            edit.has_focus()
        })
        .inner
    });
    if search.inner {
        ui.painter().rect_stroke(search.response.rect, t.radius(13), egui::Stroke::new(2., t.accent_text), egui::StrokeKind::Inside);
    }
    ui.add_space(8.);
    let mut matched = false;
    let mut destination = None;
    let mut row = |ui: &mut Ui, icon, title: &'static str, keywords: &[&str], target| {
        if !query.is_empty() {
            let mut labels = vec![title];
            labels.extend_from_slice(keywords);
            if !search_matches(query, &labels) {
                return;
            }
        }
        matched = true;
        if ui.push_id(title, |ui| button_row(ui, icon, title, t, true)).inner {
            destination = Some(target);
        }
    };
    row(ui, Icon::Sun, tl_id!("ui.theme"), &[], Action(ribbon::Act::OpenThemes));
    row(
        ui,
        Icon::Page,
        Section::DefaultPaper.title(),
        &[tl_id!("ui.page_colour"), tl_id!("ui.paper_custom_colour"), tl_id!("ui.paper_follow_theme"), "RGB"],
        Destination::Section(Section::DefaultPaper),
    );
    row(
        ui,
        Icon::Map,
        Section::Layout.title(),
        &[
            tl_id!("ui.folio.header"),
            tl_id!("ui.minimap"),
            tl_id!("ui.folio.portrait"),
            tl_id!("ui.folio.landscape"),
            tl_id!("ui.folio.split_view"),
            tl_id!("ui.floating_pencils"),
            tl_id!("ui.folio.pen_dock"),
            tl_id!("ui.tool_bar_position"),
        ],
        Destination::Section(Section::Layout),
    );
    let mut options = FolioOptions::default();
    let mut keywords = |section: Section| section.switches(&mut options).into_iter().map(|(label, _)| label).collect::<Vec<_>>();
    row(ui, Icon::Study, Section::Reading.title(), &keywords(Section::Reading), Destination::Section(Section::Reading));
    // Keep a short index. A specific search opens just the matching controls,
    // including the groups that would otherwise be below the fold on a phone.
    if !query.trim().is_empty() {
        row(ui, Icon::Bars, Section::Quick.title(), &keywords(Section::Quick), Destination::Section(Section::Quick));
        row(ui, Icon::Page, Section::Paper.title(), &paper_options().map(|(_, label)| label), Destination::Section(Section::Paper));
    }
    if page {
        row(ui, Icon::Pen, tl_id!("ui.tool_settings"), &crate::tool_settings::search_labels(), Action(ribbon::Act::ToggleToolSettings));
    }
    if query.trim().is_empty() {
        crate::modal::hairline(ui, t);
    } else {
        row(ui, Icon::Safety, tl_id!("ui.folio.notebook_safety"), &[tl_id!("ui.folio.backup")], Action(ribbon::Act::Recovery));
    }
    row(ui, Icon::Cloud, tl_id!("ui.beta.updates"), &[tl_id!("ui.check_for_updates"), tl_id!("ui.update.auto")], Action(ribbon::Act::BetaUpdates));
    row(
        ui,
        Icon::Settings,
        Section::Interface.title(),
        &[tl_id!("ui.folio.language"), tl_id!("ui.interface_language"), tl_id!("ui.interface_size"), tl_id!("ui.file_options")],
        Destination::Section(Section::Interface),
    );
    row(ui, Icon::Help, tl_id!("ui.beta.help"), &[], Action(ribbon::Act::BetaHelp));
    if !matched {
        ui.label(tl_id!("ui.folio.no_matches"));
    }
    destination
}

fn paper_options() -> [(Paper, &'static str); 4] {
    [
        (Paper::Auto, tl_id!("ui.folio.auto")),
        (Paper::Original, tl_id!("ui.folio.original")),
        (Paper::Warm, tl_id!("ui.folio.warm")),
        (Paper::Night, tl_id!("ui.folio.night")),
    ]
}

fn layout_profiles(ui: &mut Ui, profile: &mut WorkspaceLayout, t: &crate::theme::Tokens) {
    let profiles = [WorkspaceLayout::Portrait, WorkspaceLayout::Landscape, WorkspaceLayout::Split];
    let count = if ui.available_width() >= 244. { 3 } else { 1 };
    for row in profiles.chunks(count) {
        ui.columns(count, |cells| {
            for (cell, &value) in cells.iter_mut().zip(row) {
                let w = cell.available_width();
                if crate::tool_settings::sized_choice(cell, layout_label(value), *profile == value, Some(w), t) {
                    *profile = value;
                }
            }
        });
    }
    ui.add_space(6.);
}

fn layout_controls(ui: &mut Ui, draft: &mut FolioOptions, profile: WorkspaceLayout, item: LayoutItem, base: ToolbarDock, t: &crate::theme::Tokens) {
    let resolved = draft.resolved(profile);
    let selected = draft.placement_mut(profile);
    ui.columns(2, |columns| {
        let w = columns[0].available_width();
        let position = match item {
            LayoutItem::Pens => crate::tool_settings::edge_label(selected.pens.map(ToolbarDock::from).unwrap_or(base)),
            LayoutItem::Header => corner_label(resolved.header),
            LayoutItem::Map => corner_label(resolved.map),
        };
        let caption = format!("{} · {position}", item.label());
        columns[0].add_sized(egui::vec2(w, 44.), egui::Label::new(egui::RichText::new(caption).color(t.strong).strong().size(14.)).wrap());
        columns[1].allocate_ui_with_layout(egui::vec2(w, 44.), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if touch_button(ui, tl_id!("ui.folio.reset"), ButtonKind::Secondary, true, t).clicked() {
                *selected = Default::default();
            }
        });
    });
    ui.add_space(4.);
    if item == LayoutItem::Pens {
        let edge = selected.pens.map(ToolbarDock::from).unwrap_or(base);
        let edges = [ToolbarDock::Top, ToolbarDock::Bottom, ToolbarDock::Left, ToolbarDock::Right];
        let columns = if ui.available_width() >= 280. { 4 } else { 2 };
        for row in edges.chunks(columns) {
            ui.columns(columns, |cells| {
                for (cell, &choice) in cells.iter_mut().zip(row) {
                    let width = cell.available_width();
                    if crate::tool_settings::sized_choice(cell, crate::tool_settings::edge_label(choice), edge == choice, Some(width), t) {
                        selected.pens = Some(choice.into());
                    }
                }
            });
        }
    } else {
        let (option, current) = if item == LayoutItem::Header { (&mut selected.header, resolved.header) } else { (&mut selected.map, resolved.map) };
        let columns = if ui.available_width() >= 400. { 4 } else { 2 };
        let corners = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];
        for pair in corners.chunks(columns) {
            ui.columns(columns, |cells| {
                for (cell, &corner) in cells.iter_mut().zip(pair) {
                    let width = cell.available_width();
                    if crate::tool_settings::sized_choice(cell, corner_label(corner), current == corner, Some(width), t) {
                        *option = Some(corner);
                    }
                }
            });
        }
    }
}

fn group_heading(ui: &mut Ui, section: Section, t: &crate::theme::Tokens) {
    ui.add_space(6.);
    crate::modal::hairline(ui, t);
    ui.add_space(6.);
    ui.label(egui::RichText::new(section.title()).color(t.strong).strong().size(14.5));
}

fn reset_paper_picker(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<(nocturne_ink::Rgb, String)>(Id::unique("folio-paper-picker").with("hex-state")));
}

impl NocturneApp {
    pub(super) fn back_from_settings_section(&mut self) -> bool {
        if let Some(Dialog::CanvasSettings(draft)) = &mut self.dialog
            && self.folio.section.take().is_some()
        {
            *draft = self.folio.options;
            return true;
        }
        false
    }

    fn default_paper_settings(&mut self, ctx: &Context) -> bool {
        let t = self.tokens;
        let profile = layout(ctx);
        let options = self.folio.options.resolved(profile);
        let dock = options.placement(profile).pens.map(Into::into).unwrap_or_else(|| self.base_pencil_edge());
        let draft = &mut self.folio.paper_draft;
        let valid = std::cell::Cell::new(true);
        let response =
            Modal::new("default-paper", Section::DefaultPaper.title()).closable(false).width(416.).max_height_fraction(0.94).show_with_footer(
                ctx,
                &t,
                |ui| {
                    ctx.memory_mut(|m| m.set_modal_layer(ui.layer_id()));
                    ui.spacing_mut().interact_size.y = crate::tablet_chrome::STUDIO_TARGET;
                    ui.label(egui::RichText::new(tl_id!("ui.paper_default_hint")).size(14.).color(t.text));
                    ui.add_space(6.);
                    ui.columns(2, |cols| {
                        for (col, (label, inherit)) in
                            cols.iter_mut().zip([(tl_id!("ui.paper_follow_theme"), true), (tl_id!("ui.paper_custom_colour"), false)])
                        {
                            let same = draft.follow_theme == inherit;
                            let width = col.available_width();
                            if crate::tool_settings::sized_choice(col, label, same, Some(width), &t) && !same {
                                draft.follow_theme = inherit;
                                reset_paper_picker(ctx);
                            }
                        }
                    });
                    ui.add_space(6.);
                    let colour = crate::theme::page_wash(&t, draft.colour());
                    if draft.follow_theme || ui.ctx().content_rect().height() >= 710. {
                        preview(ui, colour, options, dock, &t, None);
                        ui.add_space(6.);
                    }
                    if !draft.follow_theme {
                        let current = nocturne_ink::Rgb(colour.r(), colour.g(), colour.b());
                        let (changed, ok) = crate::ink_color::show_rgb_picker_checked(ui, Id::unique("folio-paper-picker"), current, &t);
                        valid.set(ok);
                        if let Some(c) = changed {
                            draft.custom = Some(PaperColor::Rgb(c.0, c.1, c.2));
                        }
                        if !ok {
                            ui.colored_label(t.warn, tl_id!("ui.paper_invalid_hex"));
                        }
                    }
                },
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let cancel = touch_button(ui, tl_id!("ui.cancel"), ButtonKind::Secondary, true, &t).clicked();
                        let save = touch_button(ui, tl_id!("ui.save"), ButtonKind::Primary, valid.get(), &t).clicked();
                        (cancel, save)
                    })
                    .inner
                },
            );
        let (_, (cancel, save)) = response.inner;
        if cancel || response.closed || response.backdrop_clicked {
            self.folio.section = None;
        } else if save && valid.get() {
            let colour = draft.colour().map_or_else(|| "theme".to_owned(), PaperColor::id);
            if self.run("ui.default_paper", &super::params(&[("colour", &colour)])).is_some() {
                self.folio.default_paper = self.folio.paper_draft.colour();
                return false;
            }
        }
        true
    }

    fn interface_settings(&mut self, ctx: &Context) -> bool {
        use crate::backstage;
        let t = self.tokens;
        let mut actions = Vec::new();
        let response =
            Modal::new("canvas-interface", Section::Interface.title()).closable(false).width(420.).max_height_fraction(0.94).show_with_footer(
                ctx,
                &t,
                |ui| {
                    ctx.memory_mut(|m| m.set_modal_layer(ui.layer_id()));
                    ui.spacing_mut().interact_size.y = crate::tablet_chrome::STUDIO_TARGET;
                    backstage::interface_options(ui, &self.ui_language, &crate::i18n::available_languages(), self.ui_scale, &t, &mut actions);
                    ui.add_space(6.);
                    crate::modal::hairline(ui, &t);
                    crate::tablet_chrome::button_row(ui, crate::icons::Icon::Folder, tl_id!("ui.file_options"), &t, true)
                },
                |ui| touch_button(ui, tl_id!("ui.back"), ButtonKind::Secondary, true, &t).clicked(),
            );
        for action in actions {
            match action {
                backstage::Act::SetUiLanguage(language) => self.set_ui_language(language),
                backstage::Act::SetUiScale(percent) => self.set_ui_scale(percent),
                _ => {}
            }
        }
        let (file, back) = response.inner;
        if file {
            self.backstage = Some("Options");
            return false;
        }
        if back || response.closed || response.backdrop_clicked {
            self.folio.section = None;
        }
        true
    }

    pub(super) fn open_pencil_placement(&mut self) {
        self.open_canvas_settings();
        self.folio.section = Some(Section::Layout);
    }

    pub(super) fn base_pencil_edge(&self) -> ToolbarDock {
        let options = self.session.studio_options();
        if self.session.has_docked_tools() {
            options.toolbar_dock
        } else if options.left_handed {
            ToolbarDock::Left
        } else {
            ToolbarDock::Right
        }
    }

    pub(super) fn open_canvas_settings(&mut self) {
        self.folio.section = None;
        self.folio.query.clear();
        self.folio.profile = None;
        self.folio.layout_item = LayoutItem::Pens;
        self.dialog = Some(Dialog::CanvasSettings(self.folio.options));
    }

    pub(super) fn canvas_settings(&mut self, ctx: &Context, draft: &mut FolioOptions) -> bool {
        let t = self.tokens;
        let Some(section) = self.folio.section else {
            let response = Modal::new("canvas-preferences", tl_id!("ui.settings")).width(460.).max_height_fraction(0.94).show(ctx, &t, |ui| {
                ctx.memory_mut(|m| m.set_modal_layer(ui.layer_id()));
                settings_index(ui, &mut self.folio.query, self.editor.is_some() && !self.show_source, &t)
            });
            if response.closed || response.backdrop_clicked {
                return false;
            }
            return match response.inner {
                None => true,
                Some(Destination::Section(section)) => {
                    if section == Section::DefaultPaper {
                        let base = self.tokens.editor;
                        self.folio.paper_draft = PaperDraft {
                            follow_theme: self.folio.default_paper.is_none(),
                            custom: self.folio.default_paper.or(Some(PaperColor::Rgb(base.r(), base.g(), base.b()))),
                        };
                        reset_paper_picker(ctx);
                    }
                    self.folio.section = Some(section);
                    true
                }
                Some(Destination::Action(action)) => {
                    if matches!(action, ribbon::Act::ToggleToolSettings) {
                        crate::tool_settings::open_search_result(ctx, &self.folio.query);
                    }
                    self.ribbon_act(action);
                    false
                }
            };
        };
        if section == Section::DefaultPaper {
            return self.default_paper_settings(ctx);
        }
        if section == Section::Interface {
            return self.interface_settings(ctx);
        }
        let mut profile = self.folio.profile.unwrap_or_else(|| layout(ctx));
        let base_dock = self.base_pencil_edge();
        let response =
            Modal::new(("canvas-preferences", section), section.title()).width(470.).closable(false).max_height_fraction(0.94).show_with_footer(
                ctx,
                &t,
                |ui| {
                    ctx.memory_mut(|m| m.set_modal_layer(ui.layer_id()));
                    ui.spacing_mut().item_spacing = egui::vec2(4., 2.);
                    if section == Section::Layout {
                        layout_profiles(ui, &mut profile, &t);
                        ui.label(egui::RichText::new(tl_id!("ui.layout_hint")).color(t.muted).size(13.5));
                        ui.add_space(6.);
                    }
                    if section != Section::Reading {
                        let dock = draft.placement(profile).pens.map(Into::into).unwrap_or(base_dock);
                        let fill = if section == Section::Paper {
                            crate::pictures::printout_sample(&t, draft.paper)
                        } else {
                            crate::theme::page_wash(&t, self.folio.default_paper)
                        };
                        preview(ui, fill, draft.resolved(profile), dock, &t, (section == Section::Layout).then_some(&mut self.folio.layout_item));
                        ui.add_space(8.);
                    }
                    if section == Section::Layout {
                        layout_controls(ui, draft, profile, self.folio.layout_item, base_dock, &t);
                    }
                    if section == Section::Quick || (section == Section::Layout && self.folio.layout_item == LayoutItem::Header) {
                        if section == Section::Layout {
                            group_heading(ui, Section::Quick, &t);
                        }
                        let columns = if ui.available_width() >= 288. { 2 } else { 1 };
                        for row in Section::Quick.switches(draft).chunks_mut(columns) {
                            ui.columns(columns, |cols| {
                                for (col, (label, field)) in cols.iter_mut().zip(row) {
                                    if crate::tool_settings::switch(col, label, **field, &t).clicked() {
                                        **field = !**field;
                                    }
                                }
                            });
                        }
                    } else if section != Section::Layout {
                        if section == Section::Reading {
                            for (label, field) in section.switches(draft) {
                                if crate::tool_settings::switch(ui, label, *field, &t).clicked() {
                                    *field = !*field;
                                }
                            }
                            group_heading(ui, Section::Paper, &t);
                        }
                        let columns = if ui.available_width() >= 360. { 4 } else { 2 };
                        for row in paper_options().chunks(columns) {
                            ui.columns(columns, |cols| {
                                for (col, &(value, label)) in cols.iter_mut().zip(row) {
                                    let width = col.available_width();
                                    if crate::tool_settings::sized_choice(col, label, draft.paper == value, Some(width), &t) {
                                        draft.paper = value;
                                    }
                                }
                            });
                        }
                    }
                },
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.;
                        let cancel = touch_button(ui, tl_id!("ui.cancel"), ButtonKind::Secondary, true, &t).clicked();
                        let save = touch_button(ui, tl_id!("ui.save"), ButtonKind::Primary, true, &t).clicked();
                        (cancel, save)
                    })
                    .inner
                },
            );
        self.folio.profile = Some(profile);
        let (_, (cancel, save)) = response.inner;
        if cancel || response.closed || response.backdrop_clicked {
            *draft = self.folio.options;
            self.folio.section = None;
        } else if save && self.run("ui.folio", &draft.params()).is_some() {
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
                        page_colour: saved_paper(dir),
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
                            let t = crate::theme::paper_tokens(&t, paper_colour(ctx, thumb.page_colour));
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
        if !matches!(state, Self::Editing | Self::Syncing) {
            painter.circle_stroke(c, 9.0, line);
        }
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
                crate::icons::paint(painter, rect.shrink(11.), crate::icons::Icon::Pen, fg);
            }
            Self::Syncing => {
                let preferences = options(ui.ctx());
                let phase = if preferences.reduce_motion || preferences.low_power || !ui.is_rect_visible(rect) {
                    0.
                } else {
                    ui.ctx().request_repaint_after(Duration::from_millis(64));
                    ui.input(|i| (i.time * 3.0).rem_euclid(std::f64::consts::TAU) as f32)
                };
                for start in [phase, phase + std::f32::consts::PI] {
                    let end = start + 2.45;
                    let tip = c + egui::Vec2::angled(end) * 8.5;
                    let arc = (0..=14).map(|k| c + egui::Vec2::angled(egui::lerp(start..=end, k as f32 / 14.)) * 8.5);
                    painter.add(egui::Shape::line(arc.collect(), line));
                    let wing = |a| tip + egui::Vec2::angled(end + a) * 4.5;
                    painter.add(egui::Shape::line(vec![wing(-0.7), tip, wing(-2.3)], line));
                }
            }
            Self::Pending => {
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
            let free = crate::minimap::clear_controls(room, Some(header), Some(pen), corner, false);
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
        h.query_by_label("Settings").expect("preferences").click();
        h.run_steps(4);
        assert!(matches!(h.state().dialog, Some(Dialog::CanvasSettings(_))));
        assert!(h.query_by_label("Warm").is_none());
        h.get_by_label("Reading and accessibility").click();
        h.run_steps(4);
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
    fn settings_search_clear_cancel_and_save_work_in_split_view() {
        use egui_kittest::kittest::Queryable;
        let (_tmp, mut app, _) = app("folio-settings-small");
        app.open_canvas_settings();
        let original = app.folio.options;
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(375., 690.))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        h.run_steps(5);
        for label in ["Search settings", "Workspace layout", "Reading and accessibility", "Tool settings", "General settings", "Updates"] {
            let rect = h.get_by_label(label).rect();
            assert!(rect.height() >= 44. && rect.left() >= 0. && rect.right() <= 375., "{label}: {rect:?}");
        }
        h.get_by_label("Search settings").click();
        h.run_steps(3);
        h.input_mut().events.push(egui::Event::Text("motion".into()));
        h.run_steps(4);
        assert!(h.query_by_label("PDF appearance").is_none());
        h.get_by_label("Reading and accessibility").click();
        h.run_steps(4);
        h.get_by_label("Reduce motion").click();
        h.run_steps(4);
        h.get_by_label("Cancel").click();
        h.run_steps(4);
        assert_eq!(h.state().folio.options, original);
        assert_eq!(FolioOptions::load(&h.state().session.settings), original);
        h.get_by_label("Clear search").click();
        h.run_steps(4);
        assert!(h.query_by_label("General settings").is_some());
        assert!(h.query_by_label("PDF appearance").is_none());
        h.get_by_label("Reading and accessibility").click();
        h.run_steps(4);
        h.get_by_label("Reduce motion").click();
        h.run_steps(4);
        h.get_by_label("Save").click();
        h.run_steps(4);
        let expected = FolioOptions { reduce_motion: !original.reduce_motion, ..original };
        assert_eq!(FolioOptions::load(&h.state().session.settings), expected);
        assert_eq!(h.state().folio.options, expected);
        assert!(h.state().dialog.is_none());
    }

    #[test]
    fn source_mode_settings_skip_the_unavailable_pencil_case() {
        use egui_kittest::kittest::Queryable;
        let (_tmp, mut app, _) = app("folio-source-options");
        app.ribbon_act(ribbon::Act::ToggleSource);
        assert!(app.show_source);
        app.open_canvas_settings();
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(1024., 768.))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        h.run_steps(5);
        assert!(h.query_by_label("Theme").is_some());
        assert!(h.query_by_label("Tool settings").is_none());
    }

    #[test]
    fn settings_back_discards_only_the_draft_and_preserves_search() {
        use egui_kittest::kittest::Queryable;
        let (_tmp, mut app, _) = app("folio-back");
        let initial = app.folio.options;
        app.open_canvas_settings();
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(375., 690.))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        h.run_steps(5);
        assert!(h.query_by_label("Header quick actions").is_none());
        for (term, group, control) in [("undo", "Header quick actions", "Undo"), ("warm", "PDF appearance", "Warm")] {
            h.get_by_label("Search settings").click();
            h.run_steps(3);
            h.input_mut().events.push(egui::Event::Text(term.into()));
            h.run_steps(4);
            h.get_by_label(group).click();
            h.run_steps(4);
            h.get_by_label(control).click();
            h.run_steps(4);
            assert!(matches!(h.state().dialog, Some(Dialog::CanvasSettings(draft)) if draft != initial));
            assert!(h.state_mut().system_back());
            h.run_steps(4);
            assert_eq!(h.state().folio.query, term);
            assert!(matches!(h.state().dialog, Some(Dialog::CanvasSettings(draft)) if draft == initial));
            h.get_by_label("Clear search").click();
            h.run_steps(4);
        }
        assert_eq!(FolioOptions::load(&h.state().session.settings), initial);
        assert!(h.state_mut().system_back());
        assert!(h.state().dialog.is_none());
    }

    #[test]
    fn general_settings_change_scale_without_leaving_the_canvas() {
        use egui_kittest::kittest::Queryable;
        let (_tmp, mut app, _) = app("folio-interface");
        let page = app.body().map(str::to_owned);
        app.open_canvas_settings();
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(1024., 768.))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        h.run_steps(5);
        h.get_by_label("General settings").click();
        h.run_steps(5);
        assert!(h.state().backstage.is_none());
        let size = h.query_all_by_role(egui::accesskit::Role::ComboBox).last().expect("scale picker");
        assert!(size.rect().height() >= 44.);
        size.click();
        h.run_steps(4);
        h.get_by_label("125%").click();
        h.run_steps(5);
        assert_eq!(h.state().ui_scale, 125);
        assert_eq!(h.state().session.settings.get(super::super::UI_SCALE_KEY).as_deref(), Some("125"));
        h.get_by_label("Back").click();
        h.run_steps(5);
        h.get_by_label("General settings").click();
        h.run_steps(5);
        h.get_by_label("File options").click();
        h.run_steps(5);
        assert_eq!(h.state().backstage, Some("Options"));
        assert_eq!(h.state().body(), page.as_deref());
    }

    #[test]
    fn search_opens_the_matching_tool_group_and_clears_the_previous_group() {
        use egui_kittest::kittest::Queryable;
        let (_tmp, app, _) = app("folio-tools-search");
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(840., 740.))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        for (query, expected) in
            [("left-handed", "Left-handed layout"), ("pencil case tools", "Move Eraser earlier"), ("draw with finger", "Draw with finger")]
        {
            h.state_mut().open_canvas_settings();
            h.run_steps(4);
            h.get_by_label("Search settings").click();
            h.run_steps(3);
            h.input_mut().events.push(egui::Event::Text(query.into()));
            h.run_steps(4);
            h.get_by_label("Tool settings").click();
            h.run_steps(6);
            assert!(h.query_by_label(expected).is_some(), "{query} should lead to {expected}");
            if query == "draw with finger" {
                assert!(h.query_by_label("Move Eraser earlier").is_none());
            }
            h.key_press(egui::Key::Escape);
            h.run_steps(4);
        }
    }

    #[test]
    fn title_transition_respects_motion_preferences_and_does_not_repeat_on_a_reload() {
        let ctx = egui::Context::default();
        let t = crate::theme::Theme::DEFAULT.tokens();
        let sample = |path: &str, time| {
            let mut rule = t.faint;
            ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| {
                rule = title_rule(ui.ctx(), Path::new(path), &t);
            })
            .textures_delta
            .clear();
            rule
        };
        assert_eq!(sample("one", 0.), t.faint);
        assert_ne!(sample("two", 1.), t.faint);
        assert_eq!(sample("two", 1.3), t.faint);
        assert_eq!(sample("two", 1.4), t.faint);
        for (reduce_motion, low_power, start) in [(true, false, 2.), (false, true, 4.)] {
            ctx.data_mut(|d| d.insert_temp(Id::new("folio-options"), FolioOptions { reduce_motion, low_power, ..Default::default() }));
            assert_eq!(sample("one", start), t.faint);
            assert_eq!(sample("two", start + 1.), t.faint);
        }
    }

    #[test]
    fn settings_search_reaches_floating_pencils_by_keyboard() {
        use egui_kittest::kittest::Queryable;
        let (_tmp, mut app, _) = app("folio-keyboard");
        app.open_canvas_settings();
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(900., 650.))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        h.run_steps(5);
        h.get_by_label("Search settings").click();
        h.run_steps(3);
        h.input_mut().events.push(egui::Event::Text("floating".into()));
        h.run_steps(4);
        h.get_by_label("Workspace layout").focus();
        h.run_steps(3);
        h.key_press(egui::Key::Enter);
        h.run_steps(6);
        assert_eq!(h.state().folio.section, Some(Section::Layout));
        assert!(h.query_by_label("Library view").is_none());
        for edge in ["Top", "Bottom", "Left", "Right"] {
            assert!(h.get_by_label(edge).rect().height() >= 44.);
        }
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert_ne!(h.state().folio.section, Some(Section::Layout));
    }

    #[test]
    fn save_feedback_announces_distinct_states_without_motion() {
        use egui_kittest::kittest::Queryable;
        let t = crate::theme::Theme::DEFAULT.tokens();
        let mut h = egui_kittest::Harness::new_ui(move |ui| {
            let preferences = FolioOptions { reduce_motion: true, ..FolioOptions::default() };
            ui.ctx().data_mut(|d| d.insert_temp(Id::new("folio-options"), preferences));
            for state in [SaveState::Local, SaveState::Pending, SaveState::Syncing, SaveState::Editing, SaveState::Attention] {
                state.button(ui, &t);
            }
        });
        h.run();
        for detail in ["Saved", "Saved locally. Sync pending.", "Syncing", "Unsaved changes", "Review save or sync status"] {
            let name = format!("Save and sync status · {detail}");
            assert!(h.get_by_label(&name).rect().height() >= 44.);
        }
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
