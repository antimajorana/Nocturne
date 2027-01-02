//! Searchable notebook mathematics, outlines, and the links between research pages.
//! This is an index over ordinary page blocks; it never creates a second document model.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use egui::{Context, Id, vec2};
use nocturne_formats::{Block, Span, boxes, equations};
use nocturne_model::{NodeKind, Tag};
use nocturne_store::{links, page, tree};

use super::{Dialog, NocturneApp, Session, pageedit, path_str};
use crate::modal::{ButtonKind, Modal, touch_button};

#[path = "research_explore.rs"]
mod explore;

#[derive(Default)]
pub(super) struct Research {
    pub(super) query: String,
    scope: Scope,
    tab: Tab,
    pages: Vec<ResearchPage>,
    papers: Vec<super::citations::Paper>,
    graph: Option<explore::Node>,
    equation: Option<explore::Node>,
    cache: explore::Cache,
    initialized: bool,
    result_page: usize,
    unreadable: usize,
    index: Option<std::sync::mpsc::Receiver<Option<ResearchPage>>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Scope {
    Page,
    #[default]
    Notebook,
    All,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    All,
    Equations,
    Statements,
    Outline,
    Links,
    Concepts,
    Dependencies,
    Annotations,
    Graph,
}

struct ResearchPage {
    path: PathBuf,
    notebook: PathBuf,
    title: String,
    entries: Vec<Entry>,
    prose: Vec<(usize, String)>,
    citations: Vec<(usize, String)>,
    links: Vec<PageLink>,
}

struct Entry {
    block: usize,
    kind: Kind,
    heading: Option<u8>,
    text: String,
    equation: Option<(usize, String)>,
    math_key: Option<String>,
}

struct PageLink {
    block: usize,
    text: String,
    href: String,
    target: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Equation,
    InlineMath,
    Heading,
    Definition,
    Theorem,
    Lemma,
    Proof,
    Example,
    Result,
}

enum Action {
    Jump(PathBuf, usize),
    Follow(String),
    Pdf(PathBuf, String),
    Dependencies(PathBuf, usize),
    Paper(String),
    Reference(PathBuf, String),
    Copy(String),
    CopyPageLatex,
    Insert(Kind),
    Refresh,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Equation => crate::tl_id!("ui.research.equation"),
            Self::InlineMath => crate::tl_id!("ui.research.inline_math"),
            Self::Heading => crate::tl_id!("ui.research.heading"),
            Self::Definition => crate::tl_id!("ui.research.definition"),
            Self::Theorem => crate::tl_id!("ui.research.theorem"),
            Self::Lemma => crate::tl_id!("ui.research.lemma"),
            Self::Proof => crate::tl_id!("ui.research.proof"),
            Self::Example => crate::tl_id!("ui.research.example"),
            Self::Result => crate::tl_id!("ui.research.result"),
        }
    }

    fn statement(text: &str) -> Option<Self> {
        let text = text.trim_start();
        [
            (Self::Definition, "definition"),
            (Self::Theorem, "theorem"),
            (Self::Lemma, "lemma"),
            (Self::Proof, "proof"),
            (Self::Example, "example"),
            (Self::Result, "result"),
        ]
        .into_iter()
        .find_map(|(kind, english)| {
            [english, kind.label()]
                .into_iter()
                .any(|name| {
                    text.get(..name.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(name))
                        && text.get(name.len()..).is_some_and(|tail| tail.chars().next().is_none_or(|c| !c.is_alphabetic()))
                })
                .then_some(kind)
        })
    }
}

fn index_blocks(blocks: &[Block]) -> Vec<Entry> {
    let mut formulas = equations::list(blocks).into_iter().peekable();
    let mut entries: Vec<_> = blocks
        .iter()
        .enumerate()
        .filter_map(|(block, value)| {
            let heading = match value {
                Block::Heading { level, .. } => Some(*level),
                _ => None,
            };
            if let Some(eq) = formulas.next_if(|eq| eq.block == block) {
                return Some(Entry {
                    block,
                    kind: Kind::Equation,
                    heading: None,
                    text: eq.tex.to_owned(),
                    math_key: Some(nocturne_math::search_key(eq.tex)),
                    equation: Some((eq.number, eq.key().to_owned())),
                });
            }
            let spans = pageedit::spans_of(value)?;
            let text = spans.iter().map(|s| s.text.as_str()).collect::<String>();
            if text.trim().is_empty() {
                return None;
            }
            // A named statement must begin a heading or a paragraph/quote with a bold label.
            // Ordinary prose mentioning a theorem is deliberately absent from the navigator.
            let labelled = heading.is_some() || matches!(value, Block::Paragraph(_) | Block::Quote(_)) && spans.first().is_some_and(|s| s.bold);
            let (tag, rest) = Tag::split(&text);
            let tagged_definition = tag == Some(Tag::Definition);
            let kind = if tagged_definition {
                Some(Kind::Definition)
            } else if labelled {
                Kind::statement(&text)
            } else {
                None
            }
            .or(heading.map(|_| Kind::Heading))?;
            let text = if tagged_definition { rest.to_owned() } else { text };
            Some(Entry { block, kind, heading, text, equation: None, math_key: None })
        })
        .collect();
    let mut inline = |block, spans: &[Span]| {
        for span in spans.iter().filter(|s| s.math && !s.text.trim().is_empty()) {
            entries.push(Entry {
                block,
                kind: Kind::InlineMath,
                heading: None,
                text: span.text.clone(),
                equation: None,
                math_key: Some(nocturne_math::search_key(&span.text)),
            });
        }
    };
    for (block, value) in blocks.iter().enumerate() {
        if let Block::Table { head, rows } = value {
            for cell in head.iter().chain(rows.iter().flatten()) {
                inline(block, cell);
            }
        } else if let Some(spans) = pageedit::spans_of(value) {
            inline(block, spans);
        }
    }
    entries.sort_by_key(|entry| entry.block);
    entries
}

fn index_links(blocks: &[Block], roots: &[PathBuf], source: &Path) -> Vec<PageLink> {
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for (block, value) in blocks.iter().enumerate() {
        let spans: Vec<&Span> = match value {
            Block::Table { head, rows } => head.iter().chain(rows.iter().flatten()).flatten().collect(),
            _ => pageedit::spans_of(value).map_or_else(Vec::new, |spans| spans.iter().collect()),
        };
        for span in spans {
            let Some(href) = span.link.as_ref().filter(|href| seen.insert((block, (*href).clone()))) else { continue };
            let target = match links::resolve_in(roots, source, href) {
                links::Link::Node(path) => Some(path),
                links::Link::File(path) if path.file_name().is_some_and(|name| name == "index.html" || name == "index.md") => {
                    path.parent().map(Path::to_path_buf)
                }
                _ => None,
            };
            found.push(PageLink { block, text: span.text.clone(), href: href.clone(), target });
        }
    }
    found
}

impl ResearchPage {
    fn index(path: PathBuf, notebook: PathBuf, title: String, blocks: &[Block], roots: &[PathBuf]) -> Self {
        let prose = blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| {
                let text = match block {
                    Block::MathBlock(tex) => equations::split_label(tex).0.chars().take(4000).collect(),
                    Block::Image { alt, .. } => alt.chars().take(4000).collect(),
                    Block::Table { head, rows } => head
                        .iter()
                        .chain(rows.iter().flatten())
                        .flat_map(|cell| cell.iter().flat_map(|span| span.text.chars()).chain(std::iter::once(' ')))
                        .take(4000)
                        .collect(),
                    _ => pageedit::spans_of(block)?.iter().flat_map(|span| span.text.chars()).take(4000).collect::<String>(),
                };
                (!text.trim().is_empty()).then_some((index, text))
            })
            .collect::<Vec<_>>();
        let citations = explore::citations_from_text(&prose);
        Self { entries: index_blocks(blocks), links: index_links(blocks, roots, &path), path, notebook, title, prose, citations }
    }
}

fn collect_pages(nodes: &[tree::Node], notebook: Option<&Path>, trail: &mut Vec<String>, found: &mut Vec<(PathBuf, PathBuf, String)>) {
    for node in nodes {
        let notebook = if node.info.kind == NodeKind::Notebook { Some(node.path.as_path()) } else { notebook };
        trail.push(node.info.title.clone());
        if node.info.kind == NodeKind::Page {
            found.push((node.path.clone(), notebook.unwrap_or(&node.path).to_path_buf(), trail.join(" / ")));
        }
        collect_pages(&node.children, notebook, trail, found);
        trail.pop();
    }
}

fn matches_query(query: &str, values: &[&str]) -> bool {
    if query.trim().is_empty() {
        return true;
    }
    let haystack = values.join(" ").to_lowercase();
    query.split_whitespace().all(|word| haystack.contains(&word.to_lowercase()))
}

struct SearchTerms(Vec<(String, String)>);

impl SearchTerms {
    fn new(query: &str) -> Self {
        Self(query.split_whitespace().map(|word| (word.to_lowercase(), nocturne_math::search_key(word))).collect())
    }

    fn matches(&self, entry: &Entry, title: &str) -> bool {
        if self.0.is_empty() {
            return true;
        }
        let text = entry.text.to_lowercase();
        let kind = entry.kind.label().to_lowercase();
        let label = entry.equation.as_ref().map(|(_, key)| key.to_lowercase());
        self.0.iter().all(|(term, math)| {
            title.contains(term)
                || text.contains(term)
                || kind.contains(term)
                || entry.math_key.as_ref().is_some_and(|key| !math.is_empty() && key.contains(math))
                || label.as_ref().is_some_and(|label| label.contains(term.strip_prefix("#eq-").unwrap_or(term)))
        })
    }
}

fn template(kind: Kind) -> Vec<Block> {
    vec![
        Block::Heading { level: 3, spans: vec![Span { text: kind.label().to_owned(), ..Default::default() }] },
        Block::Paragraph(vec![Span { text: crate::tl_id!("ui.research.statement_placeholder").to_owned(), ..Default::default() }]),
    ]
}

impl NocturneApp {
    pub(in crate::app) fn copy_page_latex(&mut self, ctx: &Context) -> bool {
        let Some(ed) = self.editor.as_ref().filter(|_| !self.show_source) else { return false };
        let roots = roots_for(&self.session);
        let source = nocturne_formats::latex::document(&ed.blocks, |href| {
            href.starts_with('#') || matches!(links::resolve_in(&roots, &ed.dir, href), links::Link::Node(target) if target == ed.dir)
        });
        ctx.copy_text(source);
        self.say(crate::tl_id!("ui.research.copied"));
        true
    }

    /// Rebuild on opening or explicit refresh. The active page always uses its live blocks.
    pub(super) fn prepare_research(&mut self) {
        let mut paths = Vec::new();
        collect_pages(self.session.tree(), None, &mut Vec::new(), &mut paths);
        let roots: Vec<_> = std::iter::once(self.session.root().to_path_buf()).chain(self.session.opened_elsewhere().iter().cloned()).collect();
        let state = &mut self.workspace.research;
        state.pages.clear();
        state.cache = explore::Cache::default();
        state.papers = super::citations::papers(&self.session.settings);
        state.index = None;
        state.unreadable = 0;
        state.initialized = true;
        state.result_page = 0;
        // The current page is available immediately, including edits that are still
        // in memory. All other pages can arrive as they are read. Closing the panel
        // drops its receiver, which stops a pending scan at the next page.
        if let Some(ed) = self.editor.as_ref().filter(|_| !self.show_source)
            && let Some(i) = paths.iter().position(|(path, _, _)| path == &ed.dir)
        {
            let (path, notebook, title) = paths.remove(i);
            state.pages.push(ResearchPage::index(path, notebook, title, &ed.blocks, &roots));
        }
        if paths.is_empty() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        state.index = Some(rx);
        let work = move || {
            for (path, notebook, title) in paths {
                let page = page::load_page(&path).ok().map(|page| {
                    let blocks = boxes::read(page.format, &page.body).0;
                    ResearchPage::index(path, notebook, title, &blocks, &roots)
                });
                if tx.send(page).is_err() {
                    break;
                }
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        if std::thread::Builder::new().name("research-index".into()).spawn(work).is_err() {
            state.index = None;
            state.unreadable = 1;
        }
        #[cfg(target_arch = "wasm32")]
        work();
    }

    pub(in crate::app) fn open_research_view(&mut self, view: &str) {
        self.open_research_tools(false);
        self.workspace.research.tab = match view {
            "concepts" => Tab::Concepts,
            "dependencies" => Tab::Dependencies,
            "annotations" => Tab::Annotations,
            _ => Tab::Graph,
        };
    }

    pub(super) fn research_panel(&mut self, ctx: &Context) -> bool {
        if !self.workspace.research.initialized {
            self.prepare_research();
        }
        let state = &mut self.workspace.research;
        if let Some(index) = &state.index {
            let mut finished = false;
            for _ in 0..128 {
                match index.try_recv() {
                    Ok(Some(page)) => {
                        state.pages.push(page);
                        state.cache = explore::Cache::default();
                    }
                    Ok(None) => state.unreadable += 1,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        finished = true;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                }
            }
            if finished {
                state.index = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(60));
            }
        }
        let current = self.editor.as_ref().map(|ed| ed.dir.clone());
        let notebook = self.workspace.research.pages.iter().find(|p| Some(&p.path) == current.as_ref()).map(|p| p.notebook.clone());
        let writable = self.page_is_writable() && !self.show_source;
        let tokens = self.tokens;
        let roots = roots_for(&self.session);
        let state = &mut self.workspace.research;
        if notebook.is_none() && state.scope == Scope::Notebook {
            state.scope = Scope::All;
        }
        let can_export = current.is_some() && !self.show_source;
        let mut action = None;
        let response =
            Modal::new("research-navigator", crate::tl_id!("ui.research.title")).width(680.0).max_height_fraction(0.94).show(ctx, &tokens, |ui| {
                ui.spacing_mut().interact_size.y = 44.0;
                ui.spacing_mut().item_spacing = vec2(8.0, 7.0);
                let before = (state.tab, state.scope);
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut state.query)
                            .id(Id::new("research-query"))
                            .hint_text(if state.tab == Tab::Equations {
                                crate::tl_id!("ui.research.math_hint")
                            } else {
                                crate::tl_id!("ui.research.search")
                            })
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    state.result_page = 0;
                    state.graph = None;
                    state.equation = None;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(current.is_some(), |ui| {
                        ui.selectable_value(&mut state.scope, Scope::Page, crate::tl_id!("ui.research.current_page"));
                    });
                    ui.add_enabled_ui(notebook.is_some(), |ui| {
                        ui.selectable_value(&mut state.scope, Scope::Notebook, crate::tl_id!("ui.research.current_notebook"));
                    });
                    ui.selectable_value(&mut state.scope, Scope::All, crate::tl_id!("ui.research.all_notebooks"));
                });
                ui.horizontal_wrapped(|ui| {
                    for (tab, label) in [
                        (Tab::All, crate::tl_id!("ui.research.all")),
                        (Tab::Equations, crate::tl_id!("ui.research.equations")),
                        (Tab::Statements, crate::tl_id!("ui.research.statements")),
                        (Tab::Outline, crate::tl_id!("ui.research.outline")),
                        (Tab::Links, crate::tl_id!("ui.research.related")),
                        (Tab::Concepts, crate::tl_id!("ui.research.concepts")),
                        (Tab::Dependencies, crate::tl_id!("ui.research.dependencies")),
                        (Tab::Annotations, crate::tl_id!("ui.research.annotations")),
                        (Tab::Graph, crate::tl_id!("ui.research.graph")),
                    ] {
                        ui.selectable_value(&mut state.tab, tab, label);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if touch_button(ui, crate::tl_id!("ui.research.refresh"), ButtonKind::Secondary, true, &tokens).clicked() {
                        action = Some(Action::Refresh);
                    }
                    if state.tab == Tab::Equations
                        && touch_button(ui, crate::tl_id!("ui.research.copy_page_latex"), ButtonKind::Secondary, can_export, &tokens).clicked()
                    {
                        action = Some(Action::CopyPageLatex);
                    }
                    if state.index.is_some() {
                        ui.spinner();
                        ui.weak(crate::tl_id!("ui.research.indexing"));
                    }
                    if state.unreadable > 0 {
                        ui.colored_label(tokens.muted, crate::tl_id!("ui.research.unreadable"));
                    }
                });
                ui.collapsing(crate::tl_id!("ui.research.insert"), |ui| {
                    ui.label(crate::tl_id!("ui.research.insert_hint"));
                    ui.horizontal_wrapped(|ui| {
                        for kind in [Kind::Definition, Kind::Theorem, Kind::Lemma, Kind::Proof, Kind::Example, Kind::Result] {
                            if touch_button(ui, kind.label(), ButtonKind::Secondary, writable, &tokens)
                                .on_disabled_hover_text(crate::tl_id!("ui.research.writable_required"))
                                .clicked()
                            {
                                action = Some(Action::Insert(kind));
                            }
                        }
                    });
                });
                ui.separator();
                if matches!(state.tab, Tab::Concepts | Tab::Dependencies | Tab::Annotations | Tab::Graph) {
                    let (shown, chosen) = explore::show(ui, state, current.as_deref(), notebook.as_deref(), &tokens);
                    if chosen.is_some() {
                        action = chosen;
                    }
                    if shown == 0 && state.index.is_none() {
                        ui.label(crate::tl_id!("ui.research.empty"));
                    }
                    return;
                }
                if state.tab == Tab::Statements {
                    ui.colored_label(tokens.muted, crate::tl_id!("ui.research.statement_hint"));
                }
                if before != (state.tab, state.scope) {
                    state.result_page = 0;
                }
                const BATCH: usize = 24;
                let query = SearchTerms::new(&state.query);
                let mut shown = 0;
                for research_page in &state.pages {
                    let in_scope = match state.scope {
                        Scope::Page => current.as_ref() == Some(&research_page.path),
                        Scope::Notebook => notebook.as_ref().is_none_or(|book| *book == research_page.notebook),
                        Scope::All => true,
                    };
                    if !in_scope {
                        continue;
                    }
                    if state.tab == Tab::Links {
                        // Incoming and outgoing links are attached to the active page. Notebook/all
                        // scopes also let the reader inspect links on other matching pages.
                        for link in &research_page.links {
                            if !matches_query(&state.query, &[&research_page.title, &link.text, &link.href]) {
                                continue;
                            }
                            shown += 1;
                            egui::Frame::NONE.fill(tokens.faint).corner_radius(10).inner_margin(10).show(ui, |ui| {
                                ui.label(egui::RichText::new(&research_page.title).color(tokens.muted));
                                ui.label(&link.text);
                                ui.add(egui::Label::new(egui::RichText::new(&link.href).monospace().color(tokens.muted)).wrap());
                                ui.horizontal_wrapped(|ui| {
                                    if touch_button(ui, crate::tl_id!("ui.research.link_source"), ButtonKind::Secondary, true, &tokens).clicked() {
                                        action = Some(Action::Jump(research_page.path.clone(), link.block));
                                    }
                                    // Resolve from this source, even if a different page is open.
                                    if let Some(target) = &link.target
                                        && touch_button(ui, crate::tl_id!("ui.research.open_related"), ButtonKind::Secondary, true, &tokens).clicked()
                                    {
                                        if let Some(label) = equations::fragment(&link.href) {
                                            if let Some(base) = links::page_uri(&roots, target) {
                                                action = Some(Action::Follow(format!("{base}#{}{label}", equations::FRAGMENT_PREFIX)));
                                            }
                                        } else {
                                            action = Some(Action::Jump(target.clone(), 0));
                                        }
                                    }
                                    if touch_button(ui, crate::tl_id!("ui.research.copy_link"), ButtonKind::Secondary, true, &tokens).clicked() {
                                        action = Some(Action::Copy(link.href.clone()));
                                    }
                                });
                            });
                        }
                        continue;
                    }
                    let title_key = research_page.title.to_lowercase();
                    for (entry_id, entry) in research_page.entries.iter().enumerate() {
                        let visible = match state.tab {
                            Tab::All => true,
                            Tab::Equations => entry.math_key.is_some(),
                            Tab::Statements => !matches!(entry.kind, Kind::Equation | Kind::InlineMath | Kind::Heading),
                            Tab::Outline => entry.heading.is_some(),
                            _ => false,
                        };
                        if !visible || !query.matches(entry, &title_key) {
                            continue;
                        }
                        shown += 1;
                        if (shown - 1) / BATCH != state.result_page {
                            continue;
                        }
                        ui.push_id((&research_page.path, entry_id), |ui| {
                            egui::Frame::NONE.fill(tokens.faint).corner_radius(10).inner_margin(10).show(ui, |ui| {
                                ui.label(egui::RichText::new(&research_page.title).color(tokens.muted).size(12.0));
                                let caption = if let Some((number, _)) = &entry.equation {
                                    crate::i18n::format_message_id("ui.equation_reference_number", &[("number", &number.to_string())])
                                } else if let Some(level) = entry.heading.filter(|_| state.tab == Tab::Outline) {
                                    crate::i18n::format_message_id("ui.research.heading_level", &[("level", &level.to_string())])
                                } else {
                                    entry.kind.label().to_owned()
                                };
                                let text = format!("{caption} · {}", excerpt(&entry.text, 220));
                                if ui
                                    .add_sized([ui.available_width(), 44.0], egui::Button::new(text).wrap())
                                    .on_hover_text(crate::tl_id!("ui.research.jump"))
                                    .clicked()
                                {
                                    action = Some(Action::Jump(research_page.path.clone(), entry.block));
                                }
                                if entry.kind == Kind::InlineMath
                                    && touch_button(ui, crate::tl_id!("ui.research.copy_latex"), ButtonKind::Secondary, true, &tokens).clicked()
                                {
                                    action = Some(Action::Copy(entry.text.clone()));
                                }
                                if let Some((_, key)) = &entry.equation {
                                    ui.horizontal_wrapped(|ui| {
                                        if touch_button(ui, crate::tl_id!("ui.research.reference"), ButtonKind::Secondary, writable, &tokens)
                                            .on_disabled_hover_text(crate::tl_id!("ui.research.writable_required"))
                                            .clicked()
                                        {
                                            action = Some(Action::Reference(research_page.path.clone(), key.clone()));
                                        }
                                        if touch_button(ui, crate::tl_id!("ui.research.copy_latex"), ButtonKind::Secondary, true, &tokens).clicked() {
                                            action = Some(Action::Copy(entry.text.clone()));
                                        }
                                        if touch_button(ui, crate::tl_id!("ui.research.dependencies"), ButtonKind::Secondary, true, &tokens).clicked()
                                        {
                                            action = Some(Action::Dependencies(research_page.path.clone(), entry.block));
                                        }
                                    });
                                }
                            });
                        });
                    }
                }
                if state.tab != Tab::Links && shown > BATCH {
                    let before = state.result_page;
                    ui.horizontal_wrapped(|ui| {
                        if touch_button(ui, crate::tl_id!("ui.previous"), ButtonKind::Secondary, before > 0, &tokens).clicked() {
                            state.result_page = before.saturating_sub(1);
                        }
                        ui.label(format!("{}–{} / {shown}", before * BATCH + 1, ((before + 1) * BATCH).min(shown)));
                        if touch_button(ui, crate::tl_id!("ui.next"), ButtonKind::Secondary, (before + 1) * BATCH < shown, &tokens).clicked() {
                            state.result_page = before + 1;
                        }
                    });
                    if state.result_page != before {
                        ui.scroll_to_rect(egui::Rect::from_min_size(ui.min_rect().min, vec2(1., 1.)), Some(egui::Align::TOP));
                    }
                }
                if state.tab == Tab::Links
                    && let Some(current) = &current
                {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(crate::tl_id!("ui.research.backlinks")).strong());
                    for source in &state.pages {
                        if source.path == *current
                            || !source.links.iter().any(|link| link.target.as_ref() == Some(current))
                            || !matches_query(&state.query, &[&source.title])
                        {
                            continue;
                        }
                        shown += 1;
                        if ui.add_sized([ui.available_width(), 44.0], egui::Button::new(&source.title).wrap()).clicked() {
                            let block = source.links.iter().find(|link| link.target.as_ref() == Some(current)).map_or(0, |link| link.block);
                            action = Some(Action::Jump(source.path.clone(), block));
                        }
                    }
                }
                if shown == 0 && state.index.is_none() {
                    ui.label(crate::tl_id!("ui.research.empty"));
                }
            });
        if let Some(action) = action {
            match action {
                Action::Refresh => {
                    self.prepare_research();
                    return true;
                }
                Action::CopyPageLatex => {
                    self.copy_page_latex(ctx);
                    return true;
                }
                Action::Copy(text) => {
                    ctx.copy_text(text);
                    self.say(crate::tl_id!("ui.research.copied"));
                    return true;
                }
                Action::Jump(path, block) => self.jump_research_target(ctx, &path, block),
                Action::Follow(href) => self.follow_link(ctx, &href),
                Action::Pdf(path, href) => {
                    if !self.go_to_pdf_excerpt(&path, &href) {
                        self.complain(crate::tl_id!("ui.research.annotation_missing"));
                        return true;
                    }
                }
                Action::Dependencies(path, block) => {
                    state.tab = Tab::Dependencies;
                    state.equation = Some(explore::Node::Block(path, block));
                    ctx.request_repaint();
                    return true;
                }
                Action::Paper(key) => {
                    self.open_citations();
                    self.workspace.citations.focus_key(key);
                }

                Action::Reference(path, key) => {
                    self.open_equation_references();
                    if let Some(Dialog::PageLinks(super::super::page_links::Picker::Equations { source, insert, .. })) = self.dialog.take() {
                        self.insert_equation_reference(&path_str(&path), &key, &source, insert);
                    }
                }
                Action::Insert(kind) => {
                    if let Some(ed) = self.editor.as_ref().filter(|ed| ed.writable && !self.show_source) {
                        let text = boxes::write(ed.format, &template(kind), None);
                        self.insert_snippet_blocks(&text);
                    }
                }
            }
            self.workspace.research.index = None;
            self.workspace.research.initialized = false;
            return false;
        }
        let keep_open = !response.closed && !response.backdrop_clicked;
        if !keep_open {
            self.workspace.research.index = None;
            self.workspace.research.initialized = false;
        }
        keep_open
    }

    fn jump_research_target(&mut self, ctx: &Context, path: &Path, block: usize) {
        let container = tree::read_node(path).is_some_and(|node| node.kind != NodeKind::Page);
        self.open_path(&path_str(path));
        let Some(ed) = self.editor.as_mut().filter(|ed| ed.dir == path || container && ed.dir.starts_with(path)) else { return };
        ed.caret = None;
        ed.across = None;
        let target = ed.dir.clone();
        ctx.data_mut(|data| data.insert_temp(crate::preview::equation_jump_id(), (target, block)));
        ctx.request_repaint();
    }
}

fn roots_for(session: &Session) -> Vec<PathBuf> {
    std::iter::once(session.root().to_path_buf()).chain(session.opened_elsewhere().iter().cloned()).collect()
}

fn excerpt(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable as _};
    use nocturne_model::PageFormat;
    use nocturne_store::{Settings, testing::TempDir};

    #[test]
    fn indexes_equations_formatted_statements_and_outline_in_both_formats() {
        let blocks = vec![
            Block::Heading { level: 2, spans: vec![Span { text: "Overview".into(), ..Default::default() }] },
            Block::Paragraph(vec![
                Span { text: "Theorem 2. ".into(), bold: true, ..Default::default() },
                Span { text: "An authored statement".into(), ..Default::default() },
            ]),
            Block::Paragraph(vec![Span { text: "Theorem mentions in prose are not labels".into(), ..Default::default() }]),
            Block::MathBlock(equations::with_label("x+y=z", "sum")),
            Block::Paragraph(vec![Span { text: Tag::set("A tagged definition", Some(Tag::Definition)), ..Default::default() }]),
        ];
        for format in PageFormat::ALL {
            let text = boxes::write(format, &blocks, None);
            let entries = index_blocks(&boxes::read(format, &text).0);
            assert_eq!(entries.len(), 4);
            assert_eq!(entries[0].heading, Some(2));
            assert_eq!(entries[1].kind, Kind::Theorem);
            assert_eq!(entries[2].text, "x+y=z");
            assert_eq!(entries[2].equation, Some((1, "sum".into())));
            assert_eq!(entries[2].block, 3);
            assert_eq!(entries[3].kind, Kind::Definition);
            assert_eq!(entries[3].text, "A tagged definition");
        }
        assert_eq!(Kind::statement("Theorematic prose"), None);
        assert_eq!(Kind::statement("Proof."), Some(Kind::Proof));
    }

    #[test]
    fn research_search_matches_inline_and_table_math_without_numbering_them() {
        let inline = |text: &str| Span { text: text.into(), math: true, ..Default::default() };
        let blocks = [
            Block::Paragraph(vec![inline(r"\alpha_{1}"), Span { text: " and ".into(), ..Default::default() }, inline(r"\pi")]),
            Block::MathBlock(equations::with_label(r"\int x\, dx", "area")),
            Block::Table { head: vec![vec![Span { text: "Values".into(), ..Default::default() }]], rows: vec![vec![vec![inline(r"\lambda^2")]]] },
        ];
        for format in PageFormat::ALL {
            let entries = index_blocks(&boxes::read(format, &boxes::write(format, &blocks, None)).0);
            let search = |query: &str| {
                let terms = SearchTerms::new(query);
                entries.iter().filter(|e| terms.matches(e, "analysis")).map(|e| e.block).collect::<Vec<_>>()
            };
            assert_eq!(search("α₁"), vec![0]);
            assert_eq!(search("analysis π"), vec![0]);
            assert_eq!(search("∫x"), vec![1]);
            assert_eq!(search("#eq-area"), vec![1]);
            assert_eq!(search("λ²"), vec![2]);
            assert_eq!(search(r"\lambda^2"), vec![2]);
            assert_eq!(search("λ π"), Vec::<usize>::new());
            assert_eq!(entries.iter().filter_map(|entry| entry.equation.clone()).collect::<Vec<_>>(), vec![(1, "area".into())]);
        }
    }

    #[test]
    fn quick_insert_is_ordinary_content_with_cross_format_parity() {
        for kind in [Kind::Definition, Kind::Theorem, Kind::Lemma, Kind::Proof, Kind::Example, Kind::Result] {
            let blocks = template(kind);
            for format in PageFormat::ALL {
                assert_eq!(boxes::read(format, &boxes::write(format, &blocks, None)).0, blocks);
            }
            assert_eq!(index_blocks(&blocks)[0].kind, kind);
        }
    }

    #[test]
    fn query_matches_all_terms_across_page_and_content_and_handles_unicode() {
        assert!(matches_query("algebra Σ", &["Notebook / Algebra", "Σ x"]));
        assert!(!matches_query("algebra proof", &["Notebook / Algebra", "Σ x"]));
        assert_eq!(excerpt("αβγδ", 3), "αβγ…");
    }

    #[test]
    fn indexes_real_page_links_in_tables_and_live_unsaved_research_content() {
        let temp = TempDir::new("research-live-links");
        let settings = Settings::at(temp.path().join("settings.toml"));
        let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
        let roots = roots_for(&session);
        let uri = links::page_uri(&roots, &sample.html_page).expect("target URI");
        let span = Span { text: "Related result".into(), link: Some(uri), ..Default::default() };
        let blocks = vec![
            Block::Table { head: vec![vec![span.clone()]], rows: vec![vec![vec![span]]] },
            Block::Heading { level: 2, spans: vec![Span { text: "Lemma 1".into(), ..Default::default() }] },
        ];
        let indexed = index_links(&blocks, &roots, &sample.md_page);
        assert_eq!(indexed.len(), 1, "repeated links appear once per source page");
        assert_eq!(indexed[0].target.as_ref(), Some(&sample.html_page));
        assert_eq!(indexed[0].block, 0);
        let mut app = NocturneApp::new(session);
        app.open_page(&sample.md_page);
        app.editor.as_mut().expect("live editor").blocks = blocks;
        app.prepare_research();
        let indexed_page = app.workspace.research.pages.iter().find(|p| p.path == sample.md_page).expect("live research page");
        assert_eq!(indexed_page.entries[0].kind, Kind::Lemma);
        assert_eq!(indexed_page.links[0].target.as_ref(), Some(&sample.html_page));
        assert!(!page::load_page(&sample.md_page).expect("saved page").body.contains("Lemma 1"), "indexing does not save the live editor");
    }

    #[test]
    fn research_controls_fit_a_phone_viewport_with_touch_targets() {
        let temp = TempDir::new("research-phone");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("settings");
        let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
        let mut app = NocturneApp::new(session);
        app.open_page(&sample.md_page);
        app.prepare_research();
        let mut harness = Harness::builder().with_size(vec2(320.0, 760.0)).with_accessibility_check(false).build_ui_state(
            |ui, app: &mut NocturneApp| {
                app.research_panel(ui.ctx());
            },
            app,
        );
        for _ in 0..4 {
            harness.step();
        }
        let refresh = harness.get_by_label("Refresh").rect();
        assert!(refresh.height() >= 43.9);
        assert!(refresh.left() >= 0.0 && refresh.right() <= 320.0);
        harness.get_by_label("Outline").click();
        harness.step();
        assert_eq!(harness.state().workspace.research.tab, Tab::Outline);
    }

    #[test]
    fn research_jumps_highlight_the_opened_page_for_page_and_section_targets() {
        let temp = TempDir::new("research-node-jumps");
        let settings = Settings::at(temp.path().join("settings.toml"));
        let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
        let mut app = NocturneApp::new(session);
        app.open_page(&sample.md_page);
        let ctx = Context::default();
        app.jump_research_target(&ctx, &sample.md_page, 0);
        assert_eq!(ctx.data(|data| data.get_temp::<(PathBuf, usize)>(crate::preview::equation_jump_id())), Some((sample.md_page.clone(), 0)));
        let section = sample.html_page.parent().expect("section");
        app.jump_research_target(&ctx, section, 0);
        let opened = app.editor.as_ref().expect("opened section page").dir.clone();
        assert_ne!(opened, section);
        assert!(opened.starts_with(section));
        assert_eq!(ctx.data(|data| data.get_temp::<(PathBuf, usize)>(crate::preview::equation_jump_id())), Some((opened, 0)));
    }
}
