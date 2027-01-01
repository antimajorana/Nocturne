//! Miniature page thumbnail extraction, zero-thrash cache, painted card/pill primitives,
//! and notebook tree query helpers for the Tablet Studio two-pane library grid.
//!
//! All disk reads go through `nocturne_store` so browser/wasm builds using the virtual notebook
//! shim work without platform-specific file code here.

use egui::{Pos2, Rect, Vec2, pos2, vec2};
use nocturne_formats::{
    boxes,
    markdown::{Block, Span},
};
use nocturne_ink::{Drawing, Rgb, Tool};
use nocturne_model::{NodeColor, NodeKind};
use nocturne_store::tree::Node;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::SystemTime,
};

#[path = "library_thumbs/widgets.rs"]
mod widgets;
pub(crate) use widgets::{
    PageCardEvent, SidebarIcon, dots_button, draw_page_card, page_dots_id, paint_star, paint_thumb_contents, paint_thumb_strokes, sidebar_pill,
    sidebar_surface,
};

pub const CARD_MIN_WIDTH: f32 = 154.0;
pub const CARD_GAP: f32 = 18.0;
// Even 128 full 240 × 240 printout previews carry over 28 MiB in pixels.
const RETAINED_PREVIEWS: usize = 128;
const MAX_THUMB_LINES: usize = 8;
const MAX_THUMB_STROKES: usize = 200;
const MAX_PTS_PER_STROKE: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportKind {
    Document,
    Picture,
}

/// Management and import actions emitted by the library grid for `app.rs` to execute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LibraryAction {
    Rename { path: PathBuf, title: String },
    SetColor { path: PathBuf, color: Option<NodeColor> },
    Delete { path: PathBuf, title: String, count: usize },
    NewPage { section: PathBuf },
    NewSection { parent: PathBuf, parent_kind: NodeKind },
    ImportFile { section: PathBuf, kind: ImportKind, file: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbLine {
    pub text: String,
    pub heading: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThumbStroke {
    pub pts: Vec<[f32; 2]>,
    pub colour: Rgb,
    pub width: f32,
    pub highlighter: bool,
    pub opacity: f32,
}

#[derive(Clone, Debug)]
pub struct CachedThumb {
    pub title: String,
    pub paper: Option<String>,
    pub page_colour: Option<nocturne_model::PaperColor>,
    pub aspect: f32,
    pub lines: Vec<ThumbLine>,
    pub strokes: Vec<ThumbStroke>,
    /// A small cached raster of the first printout page, when present.
    pub printout: Option<std::sync::Arc<egui::ColorImage>>,
    /// A fresh identity each time this thumbnail is rebuilt, so texture caches refresh too.
    pub image_revision: u64,
}

type FileStamp = (u64, Option<SystemTime>);

/// Lightweight on-disk `(len, mtime)` stamp for a page file and optional `ink.svg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThumbStamp {
    pub page: FileStamp,
    pub ink: FileStamp,
}

impl ThumbStamp {
    #[must_use]
    pub fn of_page(page_dir: &Path) -> Option<Self> {
        let pm = std::fs::metadata(nocturne_store::tree::page_file(page_dir)?.1).ok()?;
        let ink = std::fs::metadata(page_dir.join("ink.svg")).ok().map_or((0, None), |m| (m.len(), m.modified().ok()));
        Some(Self { page: (pm.len(), pm.modified().ok()), ink })
    }
}

struct ThumbEntry {
    thumb: CachedThumb,
    tree_title: String,
    stamp: Option<ThumbStamp>,
    needs_check: bool,
    last_used: u64,
}

/// In-memory thumbnail cache: zero disk I/O in steady state, stamp-checked on bulk invalidation.
#[derive(Default)]
pub struct ThumbCache {
    entries: HashMap<PathBuf, ThumbEntry>,
    builds: usize,
    clock: u64,
    visible_window: usize,
}

impl ThumbCache {
    /// An unusually tall viewport must fit without evicting its own visible cards.
    pub(crate) fn set_visible_window(&mut self, count: usize) {
        self.visible_window = count;
        self.trim(self.visible_window.max(RETAINED_PREVIEWS));
    }

    fn trim(&mut self, limit: usize) {
        while self.entries.len() > limit {
            let Some((oldest, _)) = self.entries.iter().min_by_key(|(_, entry)| entry.last_used) else { break };
            let oldest = oldest.clone();
            self.entries.remove(&oldest);
        }
    }

    /// A cached preview that can be shown while its next stamp check is deferred.
    pub(crate) fn cached(&mut self, page_dir: &Path) -> Option<&CachedThumb> {
        let entry = self.entries.get_mut(page_dir)?;
        self.clock += 1;
        entry.last_used = self.clock;
        Some(&entry.thumb)
    }
    pub(crate) fn needs_work(&self, page_dir: &Path, title: &str) -> bool {
        self.entries.get(page_dir).is_none_or(|entry| entry.needs_check || entry.tree_title != title)
    }
    pub fn get_or_build(&mut self, page_dir: &Path, tree_title: &str) -> &CachedThumb {
        use std::collections::hash_map::Entry;
        let limit = self.visible_window.max(RETAINED_PREVIEWS);
        if self.entries.len() >= limit && !self.entries.contains_key(page_dir) {
            self.trim(limit - 1);
        }
        self.clock += 1;
        let make = || ThumbEntry {
            thumb: build_thumb(page_dir, tree_title),
            tree_title: tree_title.to_string(),
            stamp: ThumbStamp::of_page(page_dir),
            needs_check: false,
            last_used: self.clock,
        };
        match self.entries.entry(page_dir.to_path_buf()) {
            Entry::Occupied(mut occ) => {
                let e = occ.get_mut();
                let fresh = e.tree_title == tree_title && (!e.needs_check || matches!(ThumbStamp::of_page(page_dir), Some(s) if Some(s) == e.stamp));
                if fresh {
                    e.needs_check = false;
                    e.last_used = self.clock;
                } else {
                    *e = make();
                    self.builds += 1;
                }
                &occ.into_mut().thumb
            }
            Entry::Vacant(vac) => {
                self.builds += 1;
                &vac.insert(make()).thumb
            }
        }
    }
    pub fn invalidate_page(&mut self, page_dir: &Path) {
        self.entries.remove(page_dir);
    }
    pub fn invalidate_all(&mut self) {
        self.entries.values_mut().for_each(|e| e.needs_check = true);
    }
    pub fn drop_prefix(&mut self, prefix: &Path) {
        self.entries.retain(|k, _| !k.starts_with(prefix));
    }
    #[must_use]
    pub fn cached_counts(&self, page_dir: &Path) -> Option<(usize, usize)> {
        self.entries.get(page_dir).map(|e| (e.thumb.lines.len(), e.thumb.strokes.len()))
    }
}

/// Computes `(columns, card_size, preview_height)` for a responsive card grid of width `avail_w`.
#[must_use]
pub fn card_grid_metrics(avail_w: f32) -> (usize, Vec2, f32) {
    let w = avail_w.max(1.0);
    let cols = ((w + CARD_GAP) / (CARD_MIN_WIDTH + CARD_GAP)).floor().clamp(1.0, 5.0) as usize;
    let cell_width = (w - CARD_GAP * (cols.saturating_sub(1) as f32)) / cols as f32;
    let card_w = cell_width.min(208.0);
    let preview_h = (card_w * 0.95).clamp(72.0, 188.0);
    (cols, vec2(card_w, preview_h + 60.0), preview_h)
}

/// Builds a [`CachedThumb`] from a page folder on disk via `nocturne_store::page`.
#[must_use]
pub fn build_thumb(page_dir: &Path, fallback_title: &str) -> CachedThumb {
    let (paper, raw_colour) = nocturne_store::page::appearance(page_dir).ok().unwrap_or((None, None));
    let page_colour = raw_colour.as_deref().and_then(nocturne_model::PaperColor::parse);
    let (mut title, mut lines, mut printout) = (fallback_title.to_string(), Vec::new(), None);
    if let Ok(page) = nocturne_store::page::load_page(page_dir) {
        if !page.title.trim().is_empty() {
            title = page.title;
        }
        let blocks = boxes::read(page.format, &page.body).0;
        lines = extract_body_lines(&blocks);
        printout = blocks.iter().find_map(|block| {
            let Block::Image { src, .. } = block else { return None };
            if !src.contains(".printout-") {
                return None;
            }
            let (_, _, bytes) = crate::imagemenu::validate_and_read_image(page_dir, src).ok()?;
            if bytes.len() > 20 * 1024 * 1024 {
                return None;
            }
            let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(128 * 1024 * 1024);
            reader.limits(limits);
            let decoded = reader.decode().ok()?;
            let image = decoded.thumbnail(decoded.width().min(240), decoded.height().min(240)).to_rgba8();
            Some(std::sync::Arc::new(egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw())))
        });
    }
    let (aspect, strokes) = nocturne_store::page::load_ink_drawing(page_dir).map_or((620.0 / 420.0, Vec::new()), |d| normalize_drawing(&d));
    static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let image_revision = REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    CachedThumb { title, paper, page_colour, aspect, lines, strokes, printout, image_revision }
}

/// Extracts up to `MAX_THUMB_LINES` compact text lines from parsed page blocks, omitting `ink.svg` placeholders.
#[must_use]
pub fn extract_body_lines(blocks: &[Block]) -> Vec<ThumbLine> {
    let mut lines = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        if lines.len() >= MAX_THUMB_LINES {
            break;
        }
        if crate::pageedit::is_page_stamp(blocks, index) {
            continue;
        }
        extract_block_lines(block, &mut lines);
    }
    lines
}

/// Normalizes a [`Drawing`] into `(aspect_ratio, strokes)` with coordinates in `0.0..=1.0`.
#[must_use]
pub fn normalize_drawing(drawing: &Drawing) -> (f32, Vec<ThumbStroke>) {
    let mut world = Rect::from_min_size(Pos2::ZERO, vec2(drawing.width.max(620.0), drawing.height.max(420.0)));
    drawing.strokes.iter().flat_map(|s| &s.dabs).filter(|d| d.x.is_finite() && d.y.is_finite()).for_each(|d| world.extend_with(pos2(d.x, d.y)));
    let (ww, wh) = (world.width().max(1.0), world.height().max(1.0));
    let norm = |x: f32, y: f32| [((x - world.min.x) / ww).clamp(0.0, 1.0), ((y - world.min.y) / wh).clamp(0.0, 1.0)];
    let mut strokes = Vec::new();
    for s in drawing.strokes.iter().take(MAX_THUMB_STROKES) {
        let finite = s.dabs.iter().filter(|d| d.x.is_finite() && d.y.is_finite());
        let Some(last) = finite.clone().next_back().map(|d| norm(d.x, d.y)) else { continue };
        let stride = (finite.clone().count() / MAX_PTS_PER_STROKE).max(1);
        let mut pts: Vec<[f32; 2]> = finite.step_by(stride).map(|d| norm(d.x, d.y)).collect();
        if pts.last() != Some(&last) {
            pts.push(last);
        }
        strokes.push(ThumbStroke { pts, colour: s.colour, width: s.width, highlighter: s.tool == Tool::Highlighter, opacity: s.opacity });
    }
    ((ww / wh).clamp(0.5, 2.4), strokes)
}

pub(crate) fn page_count(node: &Node) -> usize {
    usize::from(node.info.kind == NodeKind::Page) + node.children.iter().map(page_count).sum::<usize>()
}
pub(crate) fn auto_expand_new_containers(nodes: &[Node], seen: &mut HashSet<PathBuf>, expanded: &mut HashSet<PathBuf>) {
    for n in nodes.iter().filter(|n| n.info.kind != NodeKind::Page) {
        if seen.insert(n.path.clone()) {
            expanded.insert(n.path.clone());
        }
        auto_expand_new_containers(&n.children, seen, expanded);
    }
}
pub(crate) fn first_node_of_kind(nodes: &[Node], want: NodeKind) -> Option<PathBuf> {
    nodes.iter().find_map(|n| if n.info.kind == want { Some(n.path.clone()) } else { first_node_of_kind(&n.children, want) })
}
pub(crate) fn find_node<'a>(nodes: &'a [Node], target: &Path) -> Option<&'a Node> {
    nodes
        .iter()
        .filter(|node| target.starts_with(&node.path))
        .find_map(|node| if node.path == target { Some(node) } else { find_node(&node.children, target) })
}
pub(crate) fn enclosing_container_path(tree: &[Node], target: &Path) -> Option<PathBuf> {
    std::iter::successors(Some(target), |p| p.parent())
        .find_map(|cand| find_node(tree, cand).filter(|n| n.info.kind != NodeKind::Page).map(|n| n.path.clone()))
}
/// Borrow labels until a page is selected. Large sections can contain thousands
/// of off-screen pages that never need an owned path or title in the current frame.
pub(crate) fn collect_pages<'a>(node: &'a Node, out: &mut Vec<(&'a PathBuf, &'a str)>) {
    if node.info.kind == NodeKind::Page {
        out.push((&node.path, &node.info.title));
    }
    node.children.iter().for_each(|c| collect_pages(c, out));
}
pub(crate) fn resolve_recents(root: &Path, tree: &[Node], recents: &[PathBuf]) -> Vec<(PathBuf, String)> {
    if recents.is_empty() {
        return Vec::new();
    }
    let candidates: Vec<_> = recents.iter().map(|raw| if raw.is_relative() { root.join(raw) } else { raw.clone() }).collect();
    let wanted: HashSet<&Path> = candidates.iter().map(PathBuf::as_path).collect();
    let found = matching_open_pages(tree, &wanted);
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter_map(|path| {
            let title = found.get(path.as_path())?;
            seen.insert(path.clone()).then(|| (path, (*title).to_owned()))
        })
        .collect()
}
pub(crate) fn resolve_search_cards(tree: &[Node], hits: &[PathBuf]) -> Vec<(PathBuf, String)> {
    if hits.is_empty() {
        return Vec::new();
    }
    let wanted: HashSet<&Path> = hits.iter().map(PathBuf::as_path).collect();
    let found = matching_open_pages(tree, &wanted);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for hit in hits {
        if seen.contains(hit.as_path()) {
            continue;
        }
        let title = found
            .get(hit.as_path())
            .map(|title| (*title).to_owned())
            .or_else(|| nocturne_store::tree::read_node(hit).filter(|info| info.kind == NodeKind::Page).map(|info| info.title));
        if let Some(title) = title {
            seen.insert(hit.as_path());
            out.push((hit.clone(), title));
        }
    }
    out
}

// Only retain requested pages and borrow their titles. In particular, rendering an empty
// recent list must not allocate a copy of the entire open library on every frame.
fn matching_open_pages<'a>(tree: &'a [Node], wanted: &HashSet<&Path>) -> HashMap<&'a Path, &'a str> {
    fn visit<'a>(nodes: &'a [Node], wanted: &HashSet<&Path>, found: &mut HashMap<&'a Path, &'a str>) {
        for node in nodes {
            if node.info.kind == NodeKind::Page && wanted.contains(node.path.as_path()) {
                found.entry(node.path.as_path()).or_insert(node.info.title.as_str());
            }
            visit(&node.children, wanted, found);
        }
    }
    let mut found = HashMap::new();
    visit(tree, wanted, &mut found);
    found
}
pub(crate) fn dedup_paths(paths: &mut Vec<PathBuf>) {
    let mut seen = HashSet::new();
    paths.retain(|p| seen.insert(p.clone()));
}
pub(crate) fn rewrite_prefix(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rel = path.strip_prefix(from).ok()?;
    Some(if rel.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rel) })
}
pub(crate) fn target_section_for_path(tree: &[Node], scope_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(n) = scope_path.and_then(|p| find_node(tree, p)) {
        if n.info.kind == NodeKind::Section {
            return Some(n.path.clone());
        }
        return first_node_of_kind(&n.children, NodeKind::Section).or_else(|| (n.info.kind != NodeKind::Page).then(|| n.path.clone()));
    }
    first_node_of_kind(tree, NodeKind::Section).or_else(|| first_node_of_kind(tree, NodeKind::Notebook))
}
pub(crate) fn resolve_section_parent_for_path(tree: &[Node], scope_path: Option<&Path>) -> Option<(PathBuf, NodeKind)> {
    scope_path
        .and_then(|path| {
            std::iter::successors(Some(path), |p| p.parent()).find_map(|c| {
                find_node(tree, c)
                    .filter(|n| matches!(n.info.kind, NodeKind::Notebook | NodeKind::SectionGroup))
                    .map(|n| (n.path.clone(), n.info.kind))
            })
        })
        .or_else(|| tree.first().map(|nb| (nb.path.clone(), nb.info.kind)))
}
fn extract_block_lines(block: &Block, out: &mut Vec<ThumbLine>) {
    let push = |raw: &str, heading: bool, dst: &mut Vec<ThumbLine>| {
        for part in raw.lines() {
            if dst.len() >= MAX_THUMB_LINES {
                break;
            }
            let trimmed = part.split_whitespace().collect::<Vec<_>>().join(" ");
            if !trimmed.is_empty() {
                dst.push(ThumbLine { text: trimmed.chars().take(64).collect(), heading });
            }
        }
    };
    let spans = |s: &[Span]| {
        s.iter().filter(|sp| !sp.image.as_deref().is_some_and(|i| i.eq_ignore_ascii_case("ink.svg"))).map(|sp| sp.text.as_str()).collect::<String>()
    };
    match block {
        Block::Heading { spans: s, .. } => push(&spans(s), true, out),
        Block::Paragraph(s) | Block::Quote(s) | Block::Item { spans: s, .. } => push(&spans(s), false, out),
        Block::Code { text, .. } => push(text, false, out),
        Block::MathBlock(tex) => push(nocturne_formats::equations::split_label(tex).0, false, out),
        Block::Table { head, rows } => {
            push(&head.iter().map(|c| spans(c)).collect::<Vec<_>>().join(" | "), true, out);
            rows.iter().take(3).for_each(|r| push(&r.iter().map(|c| spans(c)).collect::<Vec<_>>().join(" | "), false, out));
        }
        Block::Image { alt, src, .. } if !src.eq_ignore_ascii_case("ink.svg") => push(alt, false, out),
        Block::Image { .. } | Block::Rule => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_ink::{Dab, Stroke as InkStroke, svg::Flavour};
    use nocturne_store::{testing::TempDir, tree::NodeInfo};

    fn sample_node(path: &str, kind: NodeKind, title: &str, children: Vec<Node>) -> Node {
        Node {
            path: PathBuf::from(path),
            info: NodeInfo { kind, title: title.into(), color: None, format: None, id: String::new(), order: 0 },
            children,
        }
    }

    #[test]
    fn library_grid_and_thumbs_modules_stay_under_600_lines() {
        let (grid_lines, thumb_lines) = (include_str!("library_grid.rs").lines().count(), include_str!("library_thumbs.rs").lines().count());
        assert!((50..600).contains(&grid_lines), "library_grid.rs must stay under 600 lines (got {grid_lines})");
        assert!((50..600).contains(&thumb_lines), "library_thumbs.rs must stay under 600 lines (got {thumb_lines})");
    }

    #[test]
    fn recent_and_search_cards_preserve_order_and_deduplicate_large_libraries() {
        let pages: Vec<_> =
            (0..5_000).map(|i| sample_node(&format!("/notes/section/page-{i}"), NodeKind::Page, &format!("Page {i}"), Vec::new())).collect();
        let tree = vec![sample_node("/notes/section", NodeKind::Section, "Section", pages)];
        let hits = vec![
            PathBuf::from("/notes/section/page-4999"),
            PathBuf::from("/notes/section/page-1"),
            PathBuf::from("/notes/section/page-4999"),
            PathBuf::from("/missing"),
        ];
        let expected = vec![(hits[0].clone(), "Page 4999".to_owned()), (hits[1].clone(), "Page 1".to_owned())];
        assert_eq!(resolve_search_cards(&tree, &hits), expected);
        let recents = vec![PathBuf::from("section/page-4999"), hits[1].clone(), hits[0].clone(), PathBuf::from("missing")];
        assert_eq!(resolve_recents(Path::new("/notes"), &tree, &recents), expected);
        assert!(resolve_recents(Path::new("/notes"), &tree, &[]).is_empty());
        assert!(resolve_search_cards(&tree, &[]).is_empty());
    }

    #[test]
    fn page_count_and_card_grid_metrics() {
        let p1 = sample_node("/nb/atlas/lectures/p1", NodeKind::Page, "Wave Packet Derivation", Vec::new());
        let p2 = sample_node("/nb/atlas/lectures/p2", NodeKind::Page, "Spring Schedule Overview", Vec::new());
        let sec = sample_node("/nb/atlas/lectures", NodeKind::Section, "Lecture Notes", vec![p1, p2]);
        let tree = sample_node("/nb/atlas", NodeKind::Notebook, "Studio Atlas", vec![sec]);
        assert_eq!((page_count(&tree), page_count(&tree.children[0])), (2, 2));
        let ((lc, ls, _), (pc, ps, _)) = (card_grid_metrics(884.0), card_grid_metrics(480.0));
        assert_eq!((lc, pc), (5, 2));
        assert!(ls.x >= CARD_MIN_WIDTH && ps.x >= CARD_MIN_WIDTH);
    }

    #[test]
    fn cards_fit_the_available_width_down_to_a_single_compact_column() {
        for width in [84.0, 164.0, 276.0, 359.0, 360.0, 540.0, 884.0, 2_500.0] {
            let (columns, size, preview_height) = card_grid_metrics(width);
            let row_width = columns as f32 * size.x + columns.saturating_sub(1) as f32 * CARD_GAP;
            assert!(row_width <= width + 0.01, "{columns} cards exceed {width} points");
            assert!(size.y >= preview_height + 44.0, "title and management control stay below the preview");
        }
    }

    #[test]
    fn preview_cache_bounds_memory_and_keeps_recently_viewed_pages() {
        let tmp = TempDir::new("library-preview-cache");
        let mut cache = ThumbCache::default();
        for i in 0..=RETAINED_PREVIEWS {
            let page = tmp.path().join(i.to_string());
            std::fs::create_dir(&page).expect("folder");
            std::fs::write(page.join("index.md"), "---\ntitle: Printed\n---\n\nPage").expect("page");
            if i == RETAINED_PREVIEWS {
                assert!(cache.cached(&tmp.path().join("0")).is_some());
            }
            cache.get_or_build(&page, "Printed");
        }
        assert_eq!(cache.entries.len(), RETAINED_PREVIEWS);
        assert!(cache.cached(&tmp.path().join("0")).is_some());
        assert!(cache.cached(&tmp.path().join("1")).is_none());
        let rebuilt = cache.get_or_build(&tmp.path().join("1"), "Printed");
        assert_eq!(rebuilt.title, "Printed");
        assert_eq!(cache.builds, RETAINED_PREVIEWS + 2);
    }

    #[test]
    fn printout_thumbnail_uses_the_real_page_image() {
        let tmp = TempDir::new("library-printout-thumb");
        let page = tmp.path().join("page");
        std::fs::create_dir_all(page.join("assets")).expect("create assets");
        std::fs::write(page.join("index.md"), "---\ntitle: Printed\n---\n\n![Printout page 1](assets/test.pdf.printout-001.png)\n")
            .expect("write page");
        image::RgbaImage::from_pixel(100, 160, image::Rgba([25, 75, 120, 255]))
            .save(page.join("assets/test.pdf.printout-001.png"))
            .expect("write image");
        let thumb = build_thumb(&page, "Printed");
        let image = thumb.printout.expect("printout image");
        assert_eq!(image.size, [100, 160]);
        assert_eq!(image.pixels[0], egui::Color32::from_rgb(25, 75, 120));
    }

    #[test]
    fn build_thumb_and_cache_avoid_disk_thrashing_across_frames_and_bulk_invalidation() {
        let tmp = TempDir::new("library-thumbs-build");
        let page_dir = tmp.path().join("wave-packet-derivation");
        std::fs::create_dir_all(&page_dir).expect("create page dir");
        let md = "---\ntitle: Wave Packet Derivation\npage-color: blue\npaper: grid-medium\n---\n\n# Group Velocity\n\nSaturday, 17 October 2026, 18:29\n\nDispersion relation notes\n\n![Ink](ink.svg)\n";
        std::fs::write(page_dir.join("index.md"), md).expect("write index.md");
        let mut drawing = Drawing::new(620.0, 420.0);
        for (tool, col, w, y) in [(Tool::Pen, Rgb(0x1a, 0x5f, 0xd0), 3.0, 80.0), (Tool::Highlighter, Rgb(0xf2, 0xc9, 0x4c), 14.0, 200.0)] {
            let mut s = InkStroke::new(tool, col, w);
            s.add(Dab::new(50.0, y, 0.7));
            s.add(Dab::new(280.0, y + 40.0, 0.8));
            drawing.add(s);
        }
        std::fs::write(page_dir.join("ink.svg"), nocturne_ink::svg::write(&drawing, Flavour::Editable)).expect("write ink.svg");
        let mut cache = ThumbCache::default();
        let thumb = cache.get_or_build(&page_dir, "Fallback Title").clone();
        let next = build_thumb(&page_dir, "Fallback Title");
        assert_ne!(thumb.image_revision, next.image_revision, "rebuilt previews get a new texture identity");
        assert_eq!(
            (thumb.title.as_str(), thumb.page_colour, thumb.paper.as_deref(), thumb.strokes.len()),
            ("Wave Packet Derivation", Some(nocturne_model::PaperColor::Named(NodeColor::Blue)), Some("grid-medium"), 2)
        );
        assert_eq!(
            thumb.lines,
            vec![ThumbLine { text: "Group Velocity".into(), heading: true }, ThumbLine { text: "Dispersion relation notes".into(), heading: false }]
        );
        assert!(!thumb.strokes[0].highlighter && thumb.strokes[1].highlighter);
        assert!(thumb.strokes.iter().all(|st| st.pts.iter().all(|[x, y]| (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y))));
        for _ in 0..5 {
            let _ = cache.get_or_build(&page_dir, "Fallback Title");
        }
        assert_eq!(cache.builds, 1, "steady-state frames must reuse cache without rebuilding");
        cache.invalidate_all();
        let _ = cache.get_or_build(&page_dir, "Fallback Title");
        assert_eq!(cache.builds, 1, "invalidate_all skips rebuild when on-disk stamp is unchanged");
        std::fs::write(page_dir.join("index.md"), format!("{md}\nUpdated line\n")).expect("update index.md");
        cache.invalidate_all();
        assert_eq!((cache.get_or_build(&page_dir, "Fallback Title").lines.len(), cache.builds), (3, 2));
    }
}
