//! The page preview: blocks from either format, drawn with egui.
//!
//! Bold is shown in a stronger colour because the default egui fonts have no bold
//! face (adding one means adding a font file and its licence). A click on a link is
//! reported by [`show`] for the window to follow. Equations and Mermaid diagrams are drawn;
//! a diagram that cannot be drawn shows its source and says why.

use crate::theme::Tokens;
use egui::text::{LayoutJob, TextFormat};
use egui::{FontId, RichText, Stroke, Ui, vec2};
use nocturne_formats::html;
use nocturne_formats::markdown::{self, Block, Span};
use nocturne_model::Dir;
use nocturne_model::PageFormat;
use nocturne_model::justify::{Justified, Strength};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Blocks to draw for the editable part of a page in `format`.
pub fn blocks_for(format: PageFormat, body: &str) -> Vec<Block> {
    match format {
        PageFormat::Html => markdown::parse(&html::to_markdown(body)),
        PageFormat::Cmgfm => markdown::parse(body),
    }
}

/// A `file://` address egui's file loader can read, for an attachment link like
/// `assets/pic.png` relative to the page folder. Only links under `assets/` are
/// resolved; anything else (a web address, a path that climbs out) gives `None`.
pub fn image_uri(page_dir: &Path, src: &str) -> Option<String> {
    let rel = src.strip_prefix("assets/")?;
    if rel.is_empty() || rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
        return None;
    }
    let full = nocturne_store::tree::display_path(&page_dir.join("assets").join(rel));
    Some(file_uri(&full))
}

/// Load attachment bytes directly. This is deliberately used by the live page renderer:
/// notebooks in the Windows VM are exposed through a UNC path, and the generic file loader
/// cannot reliably open the resulting `file:////server/share/...` URI even when the file is
/// present and valid.
///
/// The bytes are kept in memory and the file is read again only when its size or time
/// changes: the page is drawn many times a second, and reading every picture each time made
/// a page of printouts crawl, worst on a network or cloud folder. The name egui keys its
/// picture by carries the file's full path and that size and time, so two pages' `a.png` stay
/// apart and a replaced picture is drawn anew.
/// A picture's last change, where the platform reports one. The browser build's file shim has no
/// modification time, so there the stamp is the size alone.
fn file_time(path: &Path) -> Option<std::time::SystemTime> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::metadata(path).ok()?.modified().ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        None
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn image_bytes(ctx: &egui::Context, page_dir: &Path, src: &str) -> Option<(String, egui::load::Bytes)> {
    image_bytes_for_mode(ctx, page_dir, src, false)
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum PrintMode {
    Original,
    AutoDark,
    Warm,
    Night,
}

fn image_bytes_for_mode(ctx: &egui::Context, page_dir: &Path, src: &str, dark_page: bool) -> Option<(String, egui::load::Bytes)> {
    let rel = src.strip_prefix("assets/")?;
    if rel.is_empty() || rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
        return None;
    }
    let options = crate::app::folio::options(ctx);
    let mode = if !is_printout_src(src) {
        PrintMode::Original
    } else {
        match options.paper {
            nocturne_engine::folio::Paper::Original => PrintMode::Original,
            nocturne_engine::folio::Paper::Warm => PrintMode::Warm,
            nocturne_engine::folio::Paper::Night => PrintMode::Night,
            nocturne_engine::folio::Paper::Auto if dark_page => PrintMode::AutoDark,
            nocturne_engine::folio::Paper::Auto => PrintMode::Original,
        }
    };
    let path = page_dir.join("assets").join(rel);
    let meta = std::fs::metadata(&path).ok()?;
    let stamp = (meta.len(), file_time(&path));
    let frame = ctx.cumulative_frame_nr();
    let interacting = ctx.input(|input| !input.events.is_empty());
    let cache = ctx.data_mut(|d| d.get_temp_mut_or_default::<PageImages>(egui::Id::new("nocturne-page-images")).clone());
    let mut cache = cache.lock().ok()?;
    cache.tick = cache.tick.saturating_add(1);
    let tick = cache.tick;
    let key = (path.clone(), mode);
    let limit = if options.low_power { PAGE_IMAGES_MAX_BYTES / 4 } else { PAGE_IMAGES_MAX_BYTES };
    if interacting {
        cache.trim_until = frame.saturating_add(3);
    }
    if let Some(entry) = cache.entries.get_mut(&key)
        && entry.stamp == stamp
    {
        entry.used = tick;
        entry.frame = frame;
        let result = (entry.uri.clone(), egui::load::Bytes::Shared(entry.bytes.clone()));
        let forgotten = cache.evict_to(limit, Some(frame.saturating_sub(1)));
        drop(cache);
        for old in forgotten {
            ctx.forget_image(&old);
        }
        return Some(result);
    }
    let raw = std::fs::read(&path).ok()?;
    #[cfg(test)]
    IMAGE_READS.with(|n| n.set(n.get() + 1));
    let dimensions =
        png_dimensions(&raw).or_else(|| image::ImageReader::new(std::io::Cursor::new(&raw)).with_guessed_format().ok()?.into_dimensions().ok());
    let estimate = dimensions.map_or(raw.len(), |(w, h)| (w as usize).saturating_mul(h as usize).saturating_mul(8).saturating_add(raw.len()));
    let adapted = match mode {
        PrintMode::AutoDark => crate::pictures::invert_printout_png_for_dark_mode(&raw).unwrap_or(raw),
        PrintMode::Warm => crate::pictures::adapt_printout_neutral(&raw, false).unwrap_or(raw),
        PrintMode::Night => crate::pictures::adapt_printout_neutral(&raw, true).unwrap_or(raw),
        PrintMode::Original => raw,
    };
    let bytes: Arc<[u8]> = adapted.into();
    let nanos = stamp.1.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let suffix = match mode {
        PrintMode::Original => "",
        PrintMode::AutoDark => "#dark",
        PrintMode::Warm => "#warm",
        PrintMode::Night => "#night",
    };
    let uri = format!("bytes://page-image/{}#{}-{nanos}{suffix}", path.display(), stamp.0);
    let mut forgotten = Vec::new();
    if let Some(old) = cache.entries.remove(&key) {
        forgotten.push(old.uri);
    }
    forgotten.extend(cache.evict_to(limit.saturating_sub(estimate), Some(frame.saturating_sub(1))));
    cache.entries.insert(key, ImageEntry { stamp, uri: uri.clone(), bytes: bytes.clone(), cost: estimate, used: tick, frame });
    let over_budget = cache.held() > limit;
    if over_budget {
        cache.trim_until = frame.saturating_add(3);
    }
    drop(cache);
    if over_budget {
        ctx.request_repaint_after(std::time::Duration::from_millis(32));
    }
    for old in forgotten {
        ctx.forget_image(&old);
    }
    Some((uri, egui::load::Bytes::Shared(bytes)))
}

#[derive(Default)]
struct ImageCache {
    entries: std::collections::HashMap<(PathBuf, PrintMode), ImageEntry>,
    tick: u64,
    trimmed_frame: Option<u64>,
    trim_until: u64,
}
impl ImageCache {
    fn held(&self) -> usize {
        self.entries.values().fold(0_usize, |sum, entry| sum.saturating_add(entry.cost))
    }

    fn evict_to(&mut self, limit: usize, pinned_since: Option<u64>) -> Vec<String> {
        let mut removed = Vec::new();
        let mut held = self.held();
        while held > limit {
            let Some(key) = self
                .entries
                .iter()
                .filter(|(_, entry)| pinned_since.is_none_or(|frame| entry.frame < frame))
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(entry) = self.entries.remove(&key) {
                held = held.saturating_sub(entry.cost);
                removed.push(entry.uri);
            }
        }
        removed
    }
}
struct ImageEntry {
    stamp: (u64, Option<std::time::SystemTime>),
    uri: String,
    bytes: Arc<[u8]>,
    cost: usize,
    used: u64,
    frame: u64,
}
type PageImages = Arc<std::sync::Mutex<ImageCache>>;
const PAGE_IMAGES_MAX_BYTES: usize = 512 * 1024 * 1024;

/// Release over-budget geometry after it has left the visible working set.
pub(crate) fn trim_page_images(ctx: &egui::Context) {
    let frame = ctx.cumulative_frame_nr();
    let interacting = ctx.input(|input| !input.events.is_empty());
    let limit = if crate::app::folio::options(ctx).low_power { PAGE_IMAGES_MAX_BYTES / 4 } else { PAGE_IMAGES_MAX_BYTES };
    let Some(cache) = ctx.data(|d| d.get_temp::<PageImages>(egui::Id::new("nocturne-page-images"))) else { return };
    let Ok(mut cache) = cache.lock() else { return };
    if cache.trimmed_frame == Some(frame) {
        return;
    }
    cache.trimmed_frame = Some(frame);
    if interacting {
        cache.trim_until = frame.saturating_add(3);
    }
    let forgotten = cache.evict_to(limit, Some(frame.saturating_sub(1)));
    let wake = cache.held() > limit && frame < cache.trim_until;
    drop(cache);
    for old in forgotten {
        ctx.forget_image(&old);
    }
    if wake {
        ctx.request_repaint_after(std::time::Duration::from_millis(32));
    }
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..8)? != b"\x89PNG\r\n\x1a\n" || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let h = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

fn printout_size(ctx: &egui::Context, page_dir: &Path, src: &str, width: f32, zoom: f32) -> Option<egui::Vec2> {
    use std::io::Read;
    let rel = src.strip_prefix("assets/")?;
    if rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
        return None;
    }
    let path = page_dir.join("assets").join(rel);
    let meta = std::fs::metadata(&path).ok()?;
    let stamp = (meta.len(), file_time(&path));
    let id = egui::Id::new(("printout-dimensions", &path));
    let cached = ctx.data(|d| d.get_temp::<((u64, Option<std::time::SystemTime>), (u32, u32))>(id));
    let (w, h) = if let Some((had, dimensions)) = cached.filter(|(had, _)| *had == stamp) {
        let _ = had;
        dimensions
    } else {
        let mut header = [0; 24];
        std::fs::File::open(path).ok()?.read_exact(&mut header).ok()?;
        let dimensions = png_dimensions(&header)?;
        ctx.data_mut(|d| d.insert_temp(id, (stamp, dimensions)));
        dimensions
    };
    let shown = (w as f32 * zoom).min(width).max(1.0);
    Some(vec2(shown, shown * h as f32 / w as f32))
}

#[cfg(test)]
thread_local! {
    static IMAGE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times [`image_bytes`] has read a picture from disk on this thread.
#[cfg(test)]
fn image_reads() -> usize {
    IMAGE_READS.with(std::cell::Cell::get)
}

/// `file:///C:/dir/a%20b.png` or `file:///home/me/a%20b.png`: the form egui's file
/// loader reads on every platform (three slashes, spaces and symbols percent-encoded).
fn file_uri(path: &str) -> String {
    let p = path.replace('\\', "/");
    let p = if p.starts_with('/') { p } else { format!("/{p}") };
    let mut out = String::from("file://");
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The same formats [`job`] uses, as ranges into the line's own text, for the bidi painter.
fn pieces(ctx: &egui::Context, spans: &[Span], size: f32, color: egui::Color32, tokens: &Tokens) -> Vec<crate::bidi::Piece> {
    let mut out = Vec::new();
    let mut at = 0usize;
    for s in spans {
        if s.image.is_some() {
            continue;
        }
        let text = if s.math { format!("${}$", s.text) } else { s.text.clone() };
        let end = at + text.len();
        out.push((at..end, format_with_family(ctx, s, size, color, tokens)));
        at = end;
    }
    out
}

fn format_with_family(ctx: &egui::Context, span: &Span, size: f32, color: egui::Color32, tokens: &Tokens) -> TextFormat {
    let mut format = format_of(span, size, color, tokens);
    if !span.code
        && !span.math
        && let Some(name) = span.font_family.as_deref()
    {
        let family = crate::fonts::named_family(name);
        if ctx.fonts(|fonts| fonts.definitions().families.contains_key(&family)) {
            format.font_id.family = family;
        }
    }
    format
}

/// How one span is drawn.
fn format_of(s: &Span, size: f32, color: egui::Color32, tokens: &Tokens) -> TextFormat {
    let mono = s.code || s.math;
    let size = s.font_size.map_or(size, |points| size * f32::from(points) / 11.0);
    let size = if s.script.is_some() { size * 0.7 } else { size };
    // Quantize sub-9pt font sizes to half-point buckets so tables, headings, and inline math do not
    // flood egui's glyph atlas with fractional font sizes during continuous pinch-zoom below 50%.
    let size = if size < 9.0 { (size.max(2.0) * 2.0).round() * 0.5 } else { size };
    let c = if s.link.is_some() {
        tokens.link
    } else if s.bold {
        tokens.strong
    } else {
        color
    };
    TextFormat {
        font_id: if mono { FontId::monospace(size * 0.92) } else { FontId::proportional(size) },
        color: c,
        italics: s.italic || s.math,
        underline: if s.link.is_some() || s.underline { Stroke::new(1.0, c) } else { Stroke::NONE },
        strikethrough: if s.strike { Stroke::new(1.0, c) } else { Stroke::NONE },
        valign: if s.script == Some(nocturne_formats::markdown::Script::Superscript) { egui::Align::TOP } else { egui::Align::BOTTOM },
        background: if s.code { tokens.code_bg } else { egui::Color32::TRANSPARENT },
        ..TextFormat::default()
    }
}

pub fn job(ui: &Ui, spans: &[Span], size: f32, color: egui::Color32, tokens: &Tokens, page: Option<Dir>) -> LayoutJob {
    job_at_width(ui.ctx(), spans, size, color, tokens, page, ui.available_width())
}

pub(crate) fn job_at_width(
    ctx: &egui::Context,
    spans: &[Span],
    size: f32,
    color: egui::Color32,
    tokens: &Tokens,
    page: Option<Dir>,
    width: f32,
) -> LayoutJob {
    let mut job = LayoutJob { halign: crate::pagetext::halign(&text_of(spans), page), ..LayoutJob::default() };
    job.wrap.max_width = width;
    for s in spans {
        if s.image.is_some() {
            continue;
        }
        let format = format_with_family(ctx, s, size, color, tokens);
        let text = if s.math { format!("${}$", s.text) } else { s.text.clone() };
        job.append(&text, 0.0, format);
    }
    job
}

/// The rectangles to lay behind a selection inside a galley egui laid out: one to a row,
/// so a paragraph wrapped over three lines gets three bands and not one tall box.
///
/// `a` and `b` are bytes of the galley's own text. A row that the selection does not touch
/// gives nothing; a row it covers end to end gives the whole row.
fn selection_bands(galley: &egui::Galley, a: usize, b: usize) -> Vec<egui::Rect> {
    let text = galley.text();
    // epaint counts in characters, the page counts in bytes.
    let chars_to = |at: usize| text.get(..at.min(text.len())).map(|t| t.chars().count()).unwrap_or(0);
    let (a, b) = (chars_to(a.min(b)), chars_to(a.max(b)));
    if a == b {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut before = 0usize;
    for placed in &galley.rows {
        let mut covered: Option<(f32, f32)> = None;
        for (n, glyph) in placed.row.glyphs.iter().enumerate() {
            let at = before + n;
            if at < a || at >= b {
                continue;
            }
            let (x0, x1) = (glyph.pos.x, glyph.pos.x + glyph.advance_width);
            covered = Some(match covered {
                Some((l, r)) => (l.min(x0), r.max(x1)),
                None => (x0, x1),
            });
        }
        // A row that ends a paragraph swallowed its newline, which still counts as a
        // character of the text; otherwise the next row would start one short.
        before += placed.char_count_including_newline().0;
        if let Some((left, right)) = covered {
            let top = placed.pos.y;
            out.push(egui::Rect::from_min_max(
                egui::pos2(placed.pos.x + left, top),
                egui::pos2(placed.pos.x + right.max(left + 1.0), top + placed.row.size.y),
            ));
        }
    }
    out
}

/// Which way a block's words read, given the direction of the page they are on.
pub fn dir_of(spans: &[Span], page: Option<Dir>) -> Dir {
    nocturne_model::direction_in(&text_of(spans), page)
}

/// Draws spans as wrapped text. A paragraph with inline math flows text and formulas
/// together; one without math is a single label. Right-to-left text hangs from the right
/// edge, which is where a reader of Arabic or Hebrew starts.
///
/// With `justify`, every line of the paragraph but the last is made to reach the column.
/// Which way that is done follows the words. A paragraph that reads right to left is
/// stretched by kashida, the way a scribe lengthens the joins inside the words, so the
/// spaces stay as they were and the page keeps an even colour. A paragraph that reads left
/// to right has no such joins, so it is justified the Latin way, by widening the spaces,
/// which is what egui's own layout does.
#[allow(clippy::too_many_arguments)]
fn draw_spans(
    ui: &mut Ui,
    spans: &[Span],
    size: f32,
    color: egui::Color32,
    tokens: &Tokens,
    page: Option<Dir>,
    justify: Option<Strength>,
    // The bytes of this block's words that are selected, when a selection reaches into it
    // from a drag that crossed more than one paragraph.
    selected: Option<(usize, usize)>,
) {
    // At deep overview zoom (< 30% for 15pt body text -> size < 4.5pt), paint lightweight
    // proportional placeholder bars instead of rasterizing tiny fractional font sizes into egui's
    // glyph atlas on every pinch-zoom frame.
    if size < 4.5 && selected.is_none() {
        let text = text_of(spans);
        let chars = text.chars().count();
        if chars == 0 {
            ui.allocate_exact_size(vec2(ui.available_width().max(4.0), (size * 1.2).max(2.0)), egui::Sense::hover());
            return;
        }
        let avail_w = ui.available_width().max(8.0);
        let char_w = (size * 0.52).max(0.8);
        #[allow(clippy::cast_precision_loss)]
        let total_w = (chars as f32) * char_w;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let lines = (total_w / avail_w).ceil().clamp(1.0, 60.0) as usize;
        let line_h = (size * 1.45).max(2.0);
        let bar_h = (size * 0.65).max(1.0);
        #[allow(clippy::cast_precision_loss)]
        let (rect, _) = ui.allocate_exact_size(vec2(avail_w, lines as f32 * line_h), egui::Sense::hover());
        let bar_color = color.gamma_multiply(0.38);
        for row in 0..lines {
            #[allow(clippy::cast_precision_loss)]
            let rem = (total_w - row as f32 * avail_w).clamp(avail_w * 0.18, avail_w);
            let w = if row + 1 < lines { avail_w * 0.96 } else { rem };
            #[allow(clippy::cast_precision_loss)]
            let y = rect.min.y + row as f32 * line_h + (line_h - bar_h) * 0.5;
            let bar = egui::Rect::from_min_size(egui::pos2(rect.min.x, y), vec2(w, bar_h));
            ui.painter().rect_filled(bar, 0.5, bar_color);
        }
        return;
    }
    if !spans.iter().any(|s| s.math) {
        // A line that mixes the two directions is drawn by egui in the wrong order, and a
        // paragraph that reads right to left is not wrapped by it, so both go through the
        // bidi painter: parley says where each run belongs, egui still draws them, and the
        // marks inside the words are kept.
        let text = text_of(spans);
        if crate::bidi::paints(&text, page) {
            let pieces = pieces(ui.ctx(), spans, size, color, tokens);
            let width = ui.available_width();
            // Kashida is for the joins of Arabic and Persian letters. A line that mixes the
            // two directions and reads left to right has nothing to stretch, and the bidi
            // painter has no way to widen its spaces, so it is drawn ragged; see
            // `docs/gaps.md`.
            let stretch = justify.filter(|_| dir_of(spans, page).is_rtl());
            let sel = selected.map(|range| crate::bidi::Selected { range, color: tokens.selection });
            let rect = crate::bidi::show(ui, &text, &pieces, size, width, page, stretch, sel);
            let _ = rect;
            return;
        }
        let mut job = job(ui, spans, size, color, tokens, page);
        // Latin has no joins to stretch, so a left-to-right paragraph is justified the way
        // egui does it, by widening the spaces. The strength is about kashidas and has
        // nothing to say here.
        job.justify = justify.is_some();
        match selected {
            // Nothing selected here: egui's own label, which is what this has always been.
            None if !dir_of(spans, page).is_rtl() => {
                ui.label(job);
            }
            None => {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| ui.label(job));
            }
            // Something is. The galley is laid out here so the selection can go behind the
            // words rather than over them, which a label gives no way to do.
            Some((a, b)) => {
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                let (rect, resp) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
                let (enabled, said) = (ui.is_enabled(), galley.text().to_string());
                resp.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Label, enabled, &said));
                for band in selection_bands(&galley, a, b) {
                    ui.painter().rect_filled(band.translate(rect.min.to_vec2()), 1.0, tokens.selection);
                }
                ui.painter().galley(rect.min, galley, color);
            }
        }
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut run: Vec<Span> = Vec::new();
        for s in spans {
            if s.math {
                if !run.is_empty() {
                    ui.label(job(ui, &run, size, color, tokens, page));
                    run.clear();
                }
                crate::mathview::inline(ui, &s.text, size * 1.05, color);
            } else {
                run.push(s.clone());
            }
        }
        if !run.is_empty() {
            ui.label(job(ui, &run, size, color, tokens, page));
        }
    });
}

fn text_of(spans: &[Span]) -> String {
    spans.iter().filter(|s| s.image.is_none()).map(|s| s.text.as_str()).collect()
}

/// The type size a block's words are drawn at here.
fn size_of_block(block: &Block) -> f32 {
    match block {
        Block::Heading { level, .. } => match level {
            1 => 28.0,
            2 => 22.0,
            3 => 18.0,
            _ => 16.0,
        },
        _ => 14.5,
    }
}

/// The font size for a list item marker (bullet or number), matching the body text size.
pub(crate) fn item_marker_size(spans: &[Span], zoom: f32) -> f32 {
    let base = 14.5 * zoom;
    spans.iter().filter(|s| s.image.is_none()).find_map(|s| s.font_size).map_or(base, |points| base * f32::from(points) / 11.0)
}

/// The link under a point in a block the bidi painter drew, if the point is on one. `at` is
/// measured from the block's top left corner and `width` is the block's width. `None` for a
/// block egui drew (the caller maps those through egui's own layout) and for a point on no
/// link. The lookup goes through parley, the same way the drawing did, so a click on a
/// right-to-left or mixed line lands on the word under the pointer.
pub fn link_at_point(block: &Block, at: egui::Vec2, width: f32, page: Option<Dir>) -> Option<String> {
    link_at_point_zoomed(block, at, width, page, 1.0)
}

/// Like [`link_at_point`], scaled to the page's current `zoom`.
pub fn link_at_point_zoomed(block: &Block, at: egui::Vec2, width: f32, page: Option<Dir>, zoom: f32) -> Option<String> {
    let zoom = zoom.max(0.01);
    let spans = match block {
        Block::Heading { spans, .. } | Block::Paragraph(spans) | Block::Quote(spans) | Block::Item { spans, .. } => spans,
        _ => return None,
    };
    if spans.iter().any(|s| s.math) {
        return None;
    }
    // Attachment cards are rendered as a compact linked image before the
    // label text. The text mapper deliberately skips image spans, so handle
    // the card's own 48x56 hit area before mapping the remaining words.
    if at.x >= 0.0
        && at.x <= 56.0 * zoom
        && at.y >= 0.0
        && at.y <= 64.0 * zoom
        && spans.iter().any(|s| s.image.is_some())
        && let Some(href) = spans.iter().find_map(|s| s.link.clone())
    {
        return Some(href);
    }
    // What is drawn: the words without a tag's marker, beside the mark or the bullet.
    let (spans, mark) = match tagged(spans) {
        Some((_, stripped)) => (stripped, 21.0 * zoom),
        None => (spans.clone(), 0.0),
    };
    let text = text_of(&spans);
    if !crate::bidi::paints(&text, page) {
        return None;
    }
    let lead = mark
        + match block {
            Block::Item { depth, .. } => (8.0 + *depth as f32 * 18.0 + 22.0) * zoom,
            Block::Quote(_) => 18.0 * zoom,
            _ => 0.0,
        };
    // A right-to-left row puts its bullet or mark on the right, so the words start at the
    // left edge; a left-to-right row has them on the left.
    let rtl = dir_of(&spans, page).is_rtl();
    let x = if rtl { at.x } else { at.x - lead };
    let column = (width - lead).max(32.0);
    let byte = crate::bidi::hit(&text, egui::vec2(x, at.y), size_of_block(block) * zoom, column, page);
    let mut start = 0usize;
    for s in &spans {
        if s.image.is_some() {
            continue;
        }
        let end = start + s.text.len();
        if byte >= start && byte < end {
            return s.link.clone();
        }
        start = end;
    }
    None
}

/// The box a picture is fitted into, keeping its shape.
///
/// The height must not come from `ui.available_height()`. A page scrolls, so once the
/// blocks above have filled the view there is no height left, and egui fits a picture into
/// a box of no height: it drew nothing at all, and a picture low on a long page was a gap
/// where a picture should be. Measured on 2026-10-19 on the Arabic showcase page, where the
/// same picture drew at the top of one page and vanished at the bottom of another.
fn picture_box(ui: &Ui, src: &str, zoom: f32) -> egui::Vec2 {
    // Parent columns already carry the page zoom; the picture's height is its own size.
    egui::vec2(ui.available_width(), picture_max_height(src, zoom))
}

/// True when `src` names a rasterized document printout page (`*.printout-NNN.png`).
pub(crate) fn is_printout_src(src: &str) -> bool {
    let name = src.rsplit(['/', '\\']).next().unwrap_or(src);
    name.rsplit_once(".printout-")
        .is_some_and(|(_, page)| page.strip_suffix(".png").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}

/// How tall a picture without a size of its own may be drawn. A printout's page is a sheet of
/// paper, so it fills its box's width however tall that makes it, as a page put on the sheet
/// would; other pictures are kept to 480 points, so one photo does not fill the window.
fn picture_max_height(src: &str, zoom: f32) -> f32 {
    if is_printout_src(src) { f32::INFINITY } else { 480.0 * zoom }
}

fn draw_inline_images(ui: &mut Ui, spans: &[Span], page_dir: &Path, zoom: f32, dark_page: bool, block: usize, object_rect: &mut Option<egui::Rect>) {
    for s in spans {
        if let Some(src) = &s.image {
            match image_bytes_for_mode(ui.ctx(), page_dir, src, dark_page) {
                Some((uri, bytes)) => {
                    // A linked image is the attachment-card form used by Nocturne. Keep its
                    // generated shell icon compact; standalone images still use the picture box.
                    let size = if s.link.is_some() { egui::vec2(48.0 * zoom, 56.0 * zoom) } else { picture_box(ui, src, zoom) };
                    let response = ui.add(egui::Image::from_bytes(uri, bytes).fit_to_exact_size(size).sense(egui::Sense::hover()));
                    *object_rect = Some(response.rect);
                    if s.link.is_none() {
                        record_rendered_image(ui.ctx(), block, response.rect, src);
                    }
                    if response.hovered() {
                        log::debug!("inline image render hover: src={src:?} rect={:?} pointer={:?}", response.rect, ui.ctx().pointer_latest_pos());
                    }
                }
                None => {
                    ui.weak(format!("[image: {} ({src})]", s.text));
                }
            }
        }
    }
}

/// True for a block that is more than styled text: a picture, a table, an equation, a
/// diagram. While the page is written on as text, these are drawn below it.
pub fn is_rich(block: &Block) -> bool {
    matches!(block, Block::Image { .. } | Block::Table { .. } | Block::MathBlock(_) | Block::Code { .. })
        || matches!(block, Block::Paragraph(spans) if spans.iter().any(|s| s.math || s.image.is_some()))
}

/// Draws only the blocks [`is_rich`] picks out. They are picked out of their page, so the
/// page's justification does not follow them here; none of them is a paragraph of words.
pub fn show_rich(ui: &mut Ui, blocks: &[Block], page_dir: &Path, tokens: &Tokens, page: Option<Dir>) {
    let rich: Vec<Block> = blocks.iter().filter(|b| is_rich(b)).cloned().collect();
    let _link = show(ui, &rich, page_dir, tokens, page, &Justified::default());
}

/// What happened in one block this frame.
pub struct BlockResponse {
    /// The area the block took, sensing clicks: this is how the caret lands in it.
    pub response: egui::Response,
    /// A to-do box the user ticked or cleared, and its new state.
    pub task_set: Option<bool>,
}

/// Draws blocks into `ui`. `page_dir` is the page's folder, used to find attachments.
/// Read only: to-do boxes are shown but not ticked (see [`show_block`]). A link is still
/// live: the target of one clicked this frame is returned, as written in the page.
pub fn show(ui: &mut Ui, blocks: &[Block], page_dir: &Path, tokens: &Tokens, page: Option<Dir>, justified: &Justified) -> Option<String> {
    show_zoomed(ui, blocks, page_dir, tokens, page, justified, 1.0)
}

fn reference_caption_id() -> egui::Id {
    egui::Id::new("page-reference-captions")
}

pub(crate) fn record_reference_captions(ui: &Ui, captions: BTreeMap<String, String>) {
    ui.data_mut(|data| data.insert_temp(reference_caption_id(), Arc::new(captions)));
}

/// A caption is projected for reading and hit-testing. Editing and serialization keep the
/// original spans, so another page's changes never dirty this one.
pub(crate) fn project_reference_block<'a>(ui: &Ui, block: &'a Block) -> Cow<'a, Block> {
    let Some(captions) = ui.data(|data| data.get_temp::<Arc<BTreeMap<String, String>>>(reference_caption_id())) else {
        return Cow::Borrowed(block);
    };
    if captions.is_empty() {
        return Cow::Borrowed(block);
    }
    let project = |spans: &[Span]| {
        let caption = |span: &Span| {
            let href = span.link.as_ref()?;
            captions.get(href).filter(|text| **text != span.text && nocturne_formats::equations::has_default_caption(href, &span.text))
        };
        if !spans.iter().any(|span| caption(span).is_some()) {
            return None;
        }
        let mut spans = spans.to_vec();
        for span in &mut spans {
            if let Some(text) = caption(span) {
                span.text.clone_from(text);
            }
        }
        Some(spans)
    };
    let projected = match block {
        Block::Paragraph(spans) => project(spans).map(Block::Paragraph),
        Block::Heading { level, spans } => project(spans).map(|spans| Block::Heading { level: *level, spans }),
        Block::Quote(spans) => project(spans).map(Block::Quote),
        Block::Item { ordered, number, task, depth, spans } => {
            project(spans).map(|spans| Block::Item { ordered: *ordered, number: *number, task: *task, depth: *depth, spans })
        }
        _ => None,
    };
    projected.map_or(Cow::Borrowed(block), Cow::Owned)
}

pub(crate) fn equation_jump_id() -> egui::Id {
    egui::Id::new("notebook-equation-jump")
}

fn equation_numbers_id() -> egui::Id {
    egui::Id::new("page-equation-numbers")
}

pub(crate) fn record_equation_numbers(ui: &Ui, page: &Path, blocks: &[Block]) {
    let mut count = 0;
    let numbers: Arc<[usize]> = blocks
        .iter()
        .map(|block| {
            if matches!(block, Block::MathBlock(_)) {
                count += 1;
                count
            } else {
                0
            }
        })
        .collect();
    ui.data_mut(|data| data.insert_temp(equation_numbers_id(), (page.to_path_buf(), numbers)));
}

/// Draws blocks at a page zoom while keeping the surrounding window unchanged.
pub fn show_zoomed(
    ui: &mut Ui,
    blocks: &[Block],
    page_dir: &Path,
    tokens: &Tokens,
    page: Option<Dir>,
    justified: &Justified,
    zoom: f32,
) -> Option<String> {
    record_equation_numbers(ui, page_dir, blocks);
    let mut link = None;
    let folds = crate::research_math::ProofFolds::new(ui, page_dir, blocks, 0..blocks.len(), None);
    for (i, block) in blocks.iter().enumerate() {
        if folds.hidden(i) {
            continue;
        }
        let _ = folds.toggle(ui, i);
        let out = show_block_zoomed(ui, block, i, page_dir, tokens, false, page, justified.strength_of(i), None, ui.id().with(("block", i)), zoom);
        let resp = out.response;
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
            && let Some(href) = crate::pageedit::link_under_zoomed(ui, block, &resp, p, tokens, page, zoom)
        {
            link = Some(href);
        } else if resp.hovered()
            && resp.hover_pos().and_then(|p| crate::pageedit::link_under_zoomed(ui, block, &resp, p, tokens, page, zoom)).is_some()
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    link
}

/// Draws one block and reports what happened in it. With `live` the to-do box can be
/// ticked, which is what the page editor passes. With `justified` the block's lines are
/// made to reach the column; the page says which blocks those are, and only a paragraph
/// listens (see `nocturne_model::justify`).
#[allow(clippy::too_many_arguments)]
pub fn show_block(
    ui: &mut Ui,
    block: &Block,
    i: usize,
    page_dir: &Path,
    tokens: &Tokens,
    live: bool,
    page: Option<Dir>,
    justified: Option<Strength>,
    // What of this block's words a selection reaching across paragraphs covers, in bytes.
    selected: Option<(usize, usize)>,
    // The id the block senses under. The page editor passes the one its text box uses for
    // this block, so a drag that begins on the finished block carries straight on into the
    // text box when the caret lands in it on the next frame; egui tracks a drag against the
    // id that started it, and a different id here would drop the drag on the floor.
    id: egui::Id,
) -> BlockResponse {
    show_block_zoomed(ui, block, i, page_dir, tokens, live, page, justified, selected, id, 1.0)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show_block_zoomed(
    ui: &mut Ui,
    block: &Block,
    i: usize,
    page_dir: &Path,
    tokens: &Tokens,
    live: bool,
    page: Option<Dir>,
    justified: Option<Strength>,
    selected: Option<(usize, usize)>,
    id: egui::Id,
    zoom: f32,
) -> BlockResponse {
    let displayed = if selected.is_none() { project_reference_block(ui, block) } else { Cow::Borrowed(block) };
    let block = displayed.as_ref();
    let start = ui.cursor().min;
    let body = ui.style().visuals.text_color();
    let mut task_set = None;
    let dark_page = crate::theme::luminance(tokens.editor) < crate::inkpad::DARK_PAGE;
    // Keep the actual painted bounds for rich-object hit testing.  The block's
    // layout row may be as wide as the page even when an image is narrower.
    let mut rendered_object_rect = None;
    {
        match block {
            Block::Heading { level, spans } => {
                let size = match level {
                    1 => 28.0,
                    2 => 22.0,
                    3 => 18.0,
                    _ => 16.0,
                } * zoom;
                ui.add_space(6.0);
                match tagged(spans) {
                    Some((tag, spans)) => with_tag(ui, tag, tokens, |ui| draw_spans(ui, &spans, size, tokens.strong, tokens, page, None, selected)),
                    None => draw_spans(ui, spans, size, tokens.strong, tokens, page, None, selected),
                }
                ui.add_space(2.0);
            }
            Block::Paragraph(spans) => {
                // A line that starts with a tag marker shows the tag's mark, not the word.
                match tagged(spans) {
                    Some((tag, spans)) => {
                        with_tag(ui, tag, tokens, |ui| {
                            draw_inline_images(ui, &spans, page_dir, zoom, dark_page, i, &mut rendered_object_rect);
                            draw_spans(ui, &spans, 14.5 * zoom, body, tokens, page, justified, selected);
                        });
                        ui.add_space(4.0);
                    }
                    None => {
                        draw_inline_images(ui, spans, page_dir, zoom, dark_page, i, &mut rendered_object_rect);
                        if !text_of(spans).is_empty() || spans.iter().any(|s| s.math) {
                            draw_spans(ui, spans, 14.5 * zoom, body, tokens, page, justified, selected);
                        }
                        ui.add_space(4.0);
                    }
                }
            }
            Block::Item { ordered, number, task, depth, spans } => {
                // A right-to-left item starts at the right: its bullet or box goes there,
                // and the indent of a nested item comes off the right edge too.
                let row = if dir_of(spans, page).is_rtl() {
                    egui::Layout::right_to_left(egui::Align::Min)
                } else {
                    egui::Layout::left_to_right(egui::Align::Min)
                };
                ui.with_layout(row, |ui| {
                    ui.add_space(8.0 + *depth as f32 * 18.0);
                    match task {
                        Some(done) => {
                            let mut v = *done;
                            // On a page the user is writing, the box is theirs to tick.
                            if ui.add_enabled(live, egui::Checkbox::without_text(&mut v)).changed() {
                                task_set = Some(v);
                            }
                        }
                        None => {
                            let marker_size = item_marker_size(spans, zoom);
                            ui.label(
                                // i18n-exempt: This glyph is the visual bullet marker for an unordered list.
                                RichText::new(if *ordered { format!("{number}.") } else { "\u{2022}".to_string() })
                                    .size(marker_size)
                                    .color(tokens.muted),
                            );
                        }
                    }
                    ui.vertical(|ui| match tagged(spans) {
                        Some((tag, spans)) => with_tag(ui, tag, tokens, |ui| {
                            draw_spans(ui, &spans, 14.5 * zoom, body, tokens, page, None, selected);
                            draw_inline_images(ui, &spans, page_dir, zoom, dark_page, i, &mut rendered_object_rect);
                        }),
                        None => {
                            draw_spans(ui, spans, 14.5 * zoom, body, tokens, page, None, selected);
                            draw_inline_images(ui, spans, page_dir, zoom, dark_page, i, &mut rendered_object_rect);
                        }
                    });
                });
            }
            Block::Quote(spans) => {
                egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 4, top: 2, bottom: 2 }).show(ui, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, 18.0)), 1.0, tokens.quote_bar);
                    draw_spans(ui, spans, 14.5 * zoom, tokens.muted, tokens, page, None, selected);
                });
                ui.add_space(4.0);
            }
            // A Mermaid diagram is shown as the drawing, in the page, and a click puts the caret in
            // it, which shows its source to edit. One that cannot be drawn says why and shows its
            // source instead, so nothing the page holds is ever hidden.
            Block::Code { lang, text } if lang == "mermaid" => {
                egui::Frame::new().fill(tokens.editor).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if let crate::diagramview::Shown::Failed(_) = crate::diagramview::show_zoomed(ui, text, tokens, zoom) {
                        ui.label(RichText::new(text).monospace().size(14.5 * zoom));
                    }
                });
                ui.add_space(4.0);
            }
            Block::Code { lang, text } => {
                let (numbered, language) = nocturne_formats::markdown::code_lang(lang);
                egui::Frame::new().fill(tokens.code_bg).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if !language.is_empty() {
                        ui.label(RichText::new(language).size(12.0 * zoom).color(tokens.muted));
                    }
                    if numbered {
                        // Numbers are for reading: the block being written in shows none (pageedit.rs).
                        let lines = text.trim_end_matches('\n').split('\n').count();
                        let numbers = (1..=lines).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
                        ui.horizontal_top(|ui| {
                            ui.label(RichText::new(numbers).monospace().size(14.5 * zoom).color(tokens.muted));
                            ui.label(RichText::new(text.trim_end_matches('\n')).monospace().size(14.5 * zoom));
                        });
                    } else {
                        ui.label(RichText::new(text).monospace().size(14.5 * zoom));
                    }
                });
                ui.add_space(4.0);
            }
            Block::MathBlock(tex) => {
                egui::Frame::new().fill(tokens.code_bg).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let formula = nocturne_formats::equations::split_label(tex).0;
                    let number = ui.data(|data| {
                        data.get_temp::<(PathBuf, Arc<[usize]>)>(equation_numbers_id())
                            .filter(|(dir, _)| dir == page_dir)
                            .and_then(|(_, numbers)| numbers.get(i).copied())
                    });
                    if let Some(number) = number.filter(|number| *number > 0) {
                        ui.horizontal(|ui| {
                            let available = ui.available_width();
                            let label = format!("({number})");
                            let size = 14.5 * zoom;
                            let galley = ui.painter().layout_no_wrap(label.clone(), FontId::proportional(size), tokens.muted);
                            let width = (available - galley.size().x - ui.spacing().item_spacing.x).max(1.0);
                            ui.scope(|ui| {
                                ui.set_width(width);
                                crate::mathview::display(ui, formula, 22.0 * zoom, tokens.strong);
                            });
                            ui.label(RichText::new(label).size(size).color(tokens.muted));
                        });
                    } else {
                        crate::mathview::display(ui, formula, 22.0 * zoom, tokens.strong);
                    }
                });
                ui.add_space(4.0);
            }
            Block::Table { head, rows } => {
                egui::Grid::new(("table", i)).striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
                    for cell in head {
                        ui.label(job(ui, cell, 14.5 * zoom, tokens.strong, tokens, page));
                    }
                    ui.end_row();
                    for row in rows {
                        for cell in row {
                            ui.label(job(ui, cell, 14.5 * zoom, body, tokens, page));
                        }
                        ui.end_row();
                    }
                });
                ui.add_space(6.0);
            }
            Block::Rule => {
                ui.separator();
            }
            // The page names its own ink so that its words say what is on it, but the ink
            // is drawn as a layer over the whole page, not as a picture in the middle of
            // the words. Another program opening the page sees the handwriting; here the
            // line itself takes no room.
            Block::Image { src, .. } if crate::inkpad::is_page_ink(src) => {}
            Block::Image { alt, src, width, height } => {
                let size = if is_printout_src(src) {
                    match (width, height) {
                        (Some(w), Some(h)) => Some(vec2(*w * zoom, *h * zoom)),
                        _ => printout_size(ui.ctx(), page_dir, src, ui.available_width(), zoom),
                    }
                } else {
                    None
                };
                let offscreen = size.is_some_and(|size| !ui.is_rect_visible(egui::Rect::from_min_size(ui.next_widget_position(), size)));
                if offscreen {
                    if let Some(size) = size {
                        let (_, rect) = ui.allocate_space(size);
                        // Export and ink coordinates need every sheet, including those outside
                        // the viewport. The exporter validates source images before writing.
                        record_rendered_image(ui.ctx(), i, rect, src);
                    }
                } else {
                    match image_bytes_for_mode(ui.ctx(), page_dir, src, dark_page) {
                        Some((uri, bytes)) => {
                            let image = egui::Image::from_bytes(uri, bytes).sense(egui::Sense::hover());
                            let image = match (width, height) {
                                _ if size.is_some() => image.fit_to_exact_size(size.unwrap_or_default()).maintain_aspect_ratio(false),
                                (Some(width), Some(height)) => {
                                    image.fit_to_exact_size(vec2(*width * zoom, *height * zoom)).maintain_aspect_ratio(false)
                                }
                                // At most its own size times the zoom, so it grows and shrinks with
                                // the words, and never wider than its column.
                                _ => image.max_width(ui.available_width()).max_height(picture_max_height(src, zoom)).fit_to_original_size(zoom),
                            };
                            // Native image decoding is asynchronous. Check before layout so a decode
                            // finishing mid-frame cannot make egui's loading placeholder an export sheet.
                            let ready = !is_printout_src(src)
                                || matches!(image.load_for_size(ui.ctx(), ui.available_size()), Ok(egui::load::TexturePoll::Ready { .. }));
                            let response = ui.add(image);
                            rendered_object_rect = Some(response.rect);
                            if ready
                                && object_link(&Block::Image { alt: alt.clone(), src: src.clone(), width: *width, height: *height }, page_dir)
                                    .is_none()
                            {
                                record_rendered_image(ui.ctx(), i, response.rect, src);
                            }
                            if response.hovered() {
                                log::debug!(
                                    "image render hover: block={i} src={src:?} rect={:?} pointer={:?}",
                                    response.rect,
                                    ui.ctx().pointer_latest_pos()
                                );
                            }
                        }
                        None => {
                            ui.weak(format!("[image: {alt} ({src})]"));
                        }
                    }
                }
                ui.add_space(4.0);
            }
        }
    }
    // A block with no words in it is still a line the writer can click into. Drawn as nothing it
    // was a few points tall, so clicking the empty box that held it went nowhere and no caret
    // appeared: give it the height of one line, for the eye and for the pointer.
    if is_blank(block) {
        let used = ui.cursor().min.y - start.y;
        let line = match block {
            Block::Heading { level: 1, .. } => 34.0,
            Block::Heading { level: 2, .. } => 28.0,
            Block::Heading { .. } => 24.0,
            _ => 22.0,
        };
        if used < line {
            ui.add_space(line - used);
        }
    }
    // Give rich objects their own real hit target after painting them. The
    // paragraph response remains the fallback for text beside the object, but
    // this response preserves double-clicks on the attachment itself.
    if let Some(object_rect) = rendered_object_rect {
        let object_response = ui.interact(object_rect, id.with("object-hit"), egui::Sense::click());
        if object_response.double_clicked() {
            ui.data_mut(|data| data.insert_temp(object_double_clicked_id(), (i, object_kind(block).unwrap_or("image").to_string())));
        }
    }
    let end = ui.cursor().min;
    let rect = egui::Rect::from_min_max(start, egui::pos2(start.x + ui.available_width().max(1.0), end.y.max(start.y + 1.0)));
    if is_blank(block) {
        log::debug!(
            "empty block rendered: block={} rect=({:.1},{:.1})-({:.1},{:.1}) size=({:.1}x{:.1})",
            i,
            rect.min.x,
            rect.min.y,
            rect.max.x,
            rect.max.y,
            rect.width(),
            rect.height()
        );
    }
    let response = ui.interact(rect, id, egui::Sense::click());
    // Research targets can also point at headings and prose.
    {
        let now = ui.input(|input| input.time);
        let highlight_id = equation_jump_id().with("highlight");
        let (jump, highlight) = ui.data_mut(|data| {
            let jump = data.get_temp::<(PathBuf, usize)>(equation_jump_id()).is_some_and(|(path, index)| path == page_dir && index == i);
            if jump {
                data.remove::<(PathBuf, usize)>(equation_jump_id());
                data.insert_temp(highlight_id, (page_dir.to_path_buf(), i, now + 1.25));
            }
            let highlight =
                data.get_temp::<(PathBuf, usize, f64)>(highlight_id).filter(|(path, index, until)| path == page_dir && *index == i && *until > now);
            (jump, highlight)
        });
        if jump {
            response.scroll_to_me(Some(egui::Align::Center));
        }
        if let Some((_, _, until)) = highlight {
            ui.painter().rect_stroke(response.rect, 6.0, Stroke::new(1.5, tokens.accent), egui::StrokeKind::Inside);
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(until - now));
        }
    }
    if let Some(kind) = object_kind(block) {
        // Read every response flag before `data_mut`: `clicked` and
        // `double_clicked` take the context lock that `data_mut` holds.
        let clicked = response.clicked();
        let double_clicked = response.double_clicked();
        let pointer = response.interact_pointer_pos();
        ui.data_mut(|data| {
            let mut hits = data.get_temp::<Vec<(usize, egui::Rect, String)>>(object_hits_id()).unwrap_or_default();
            hits.push((i, rendered_object_rect.unwrap_or(response.rect), kind.to_string()));
            data.insert_temp(object_hits_id(), hits);
            if clicked {
                data.insert_temp(object_clicked_id(), (i, kind.to_string()));
            }
            if double_clicked {
                data.insert_temp(object_double_clicked_id(), (i, kind.to_string()));
            }
        });
        if clicked {
            log::debug!("embedded object click: block={i} kind={kind} rect={:?} pointer={pointer:?}", response.rect);
        }
    }
    BlockResponse { response, task_set }
}

pub(crate) fn object_kind(block: &Block) -> Option<&'static str> {
    match block {
        Block::Image { .. } => Some("image"),
        Block::Code { lang, .. } if lang == "mermaid" => Some("diagram"),
        Block::Code { .. } => Some("code"),
        Block::MathBlock(_) => Some("math"),
        Block::Table { .. } => Some("table"),
        Block::Paragraph(spans) | Block::Item { spans, .. } | Block::Heading { spans, .. } | Block::Quote(spans)
            if spans.iter().any(|s| s.image.is_some()) =>
        {
            Some("image")
        }
        _ => None,
    }
}

pub(crate) fn object_link(block: &Block, page_dir: &std::path::Path) -> Option<String> {
    match block {
        Block::Paragraph(spans) | Block::Item { spans, .. } | Block::Heading { spans, .. } | Block::Quote(spans) => {
            spans.iter().find_map(|span| span.link.clone())
        }
        // Attachment cards in stored Markdown are represented by the generated
        // file icon as a standalone image in some older/imported pages. The
        // icon's stem is the original attachment name, but only treat it as a
        // file card when that original is actually present beside the icon.
        Block::Image { src, .. } => {
            let name = src.strip_prefix("assets/")?;
            let (source, extension) = name.rsplit_once('.')?;
            if !matches!(extension.to_ascii_lowercase().as_str(), "png" | "svg") {
                return None;
            }
            page_dir.join("assets").join(source).is_file().then(|| format!("assets/{source}"))
        }
        _ => None,
    }
}

pub(crate) fn object_hits_id() -> egui::Id {
    egui::Id::new("embedded-object-hits")
}

pub(crate) fn object_clicked_id() -> egui::Id {
    egui::Id::new("embedded-object-clicked")
}

pub(crate) fn object_double_clicked_id() -> egui::Id {
    egui::Id::new("embedded-object-double-clicked")
}

pub(crate) fn object_click_state_id() -> egui::Id {
    egui::Id::new("embedded-object-click-state")
}

/// A picture rendered in the preview, with its block index, bounds on screen, and source path.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderedImage {
    pub block: usize,
    pub rect: egui::Rect,
    pub src: String,
}

/// Collect text origins during the same layout pass as the printout image frames.
/// The page owns this temporary map only while laying out the main canvas.
pub(crate) type NoteFrames = Vec<(usize, egui::Rect)>;

pub(crate) fn begin_note_layout(ui: &Ui, enabled: bool) {
    ui.data_mut(|d| d.insert_temp(egui::Id::new("printout-notes"), enabled.then(NoteFrames::new)));
}

pub(crate) fn record_note_frame(ui: &Ui, index: usize, rect: egui::Rect) {
    ui.data_mut(|d| {
        if let Some(frames) = d.get_temp_mut_or_default::<Option<NoteFrames>>(egui::Id::new("printout-notes")) {
            frames.push((index, rect));
        }
    });
}

pub(crate) fn finish_note_layout(ui: &Ui) -> NoteFrames {
    ui.data_mut(|d| d.remove_temp::<Option<NoteFrames>>(egui::Id::new("printout-notes"))).flatten().unwrap_or_default()
}

pub fn rendered_images_id() -> egui::Id {
    egui::Id::new("rendered-image-hits")
}

pub fn record_rendered_image(ctx: &egui::Context, block: usize, rect: egui::Rect, src: &str) {
    ctx.data_mut(|data| {
        let mut images = data.get_temp::<Vec<RenderedImage>>(rendered_images_id()).unwrap_or_default();
        images.push(RenderedImage { block, rect, src: src.to_string() });
        data.insert_temp(rendered_images_id(), images);
    });
}

/// A text block with no words, no maths and no picture in it: a blank line.
pub fn is_blank(block: &Block) -> bool {
    match block {
        Block::Paragraph(spans) | Block::Quote(spans) | Block::Heading { spans, .. } | Block::Item { spans, .. } => {
            text_of(spans).is_empty() && !spans.iter().any(|s| s.math || s.image.is_some())
        }
        _ => false,
    }
}

/// The tag at the start of a line, and the words without its marker.
pub fn tagged(spans: &[Span]) -> Option<(nocturne_model::Tag, Vec<Span>)> {
    let (tag, _) = nocturne_model::Tag::split(&text_of(spans));
    let tag = tag?;
    let marker = tag.marker();
    let mut out = spans.to_vec();
    if let Some(first) = out.first_mut() {
        if let Some(rest) = first.text.strip_prefix(&marker) {
            first.text = rest.to_string();
        } else if let Some(rest) = first.text.strip_prefix(marker.trim_end()) {
            first.text = rest.to_string();
        }
    }
    Some((tag, out))
}

/// Draws a line behind its tag mark.
fn with_tag(ui: &mut Ui, tag: nocturne_model::Tag, tokens: &Tokens, body: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(21.0, 20.0), egui::Sense::hover());
        let mark = crate::ribbon::mark_for(tag);
        crate::ribbon_icons::paint(
            &ui.painter_at(rect),
            egui::Rect::from_center_size(rect.center(), egui::vec2(17.0, 17.0)),
            mark,
            mark.color(tokens.text, tokens.accent),
        );
        resp.on_hover_text(crate::tl!(tag.label()));
        ui.vertical(body);
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbered_equations_render_the_same_in_each_page_format() {
        let blocks = [
            Block::MathBlock(nocturne_formats::equations::with_label(r"\frac{x}{y}=z", "test-equation")),
            Block::Paragraph(vec![Span { text: "See Equation 1".into(), link: Some("#eq-test-equation".into()), ..Default::default() }]),
            Block::MathBlock("x+y=z".into()),
        ];
        let render = |format| {
            let body = nocturne_formats::boxes::write(format, &blocks, None);
            let loaded = nocturne_formats::boxes::read(format, &body).0;
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            let tokens = crate::theme::Theme::DEFAULT.tokens();
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 480.0))), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                ui.set_width(480.0);
                assert!(show(ui, &loaded, Path::new("equation-parity"), &tokens, None, &Justified::default()).is_none());
            });
            output.textures_delta.clear();
            output.shapes
        };
        let html = render(PageFormat::Html);
        let markdown = render(PageFormat::Cmgfm);
        let labels: Vec<_> = html
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"(1)"));
        assert!(labels.contains(&"(2)"));
        assert_eq!(html, markdown);
    }

    #[test]
    fn image_cache_evicts_least_recently_used_instead_of_everything() {
        let mut cache = ImageCache::default();
        for (index, used) in [(0, 1), (1, 3), (2, 2)] {
            cache.entries.insert(
                (PathBuf::from(index.to_string()), PrintMode::Original),
                ImageEntry { stamp: (0, None), uri: index.to_string(), bytes: Arc::from(&b"x"[..]), cost: 10, used, frame: 0 },
            );
        }
        assert_eq!(cache.evict_to(20, None), vec!["0"]);
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.evict_to(10, None), vec!["2"]);
        assert!(cache.entries.contains_key(&(PathBuf::from("1"), PrintMode::Original)));
    }

    #[test]
    fn visible_images_and_oversized_images_survive_budget_pressure_until_offscreen() {
        let mut cache = ImageCache::default();
        for (index, frame, cost) in [(0, 10, 30), (1, 10, 30), (2, 8, 100)] {
            cache.entries.insert(
                (PathBuf::from(index.to_string()), PrintMode::Original),
                ImageEntry { stamp: (0, None), uri: index.to_string(), bytes: Arc::from(&b"x"[..]), cost, used: index + 1, frame },
            );
        }
        assert_eq!(cache.evict_to(20, Some(9)), vec!["2"]);
        assert_eq!(cache.entries.len(), 2, "both visible images remain even above budget");
        assert!(cache.evict_to(20, Some(10)).is_empty(), "the previous frame is retained");
        assert_eq!(cache.evict_to(20, Some(11)).len(), 2, "offscreen images are eventually released");
    }

    #[test]
    fn printout_header_dimensions_validate_png() {
        let mut header = [0_u8; 24];
        header[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        header[12..16].copy_from_slice(b"IHDR");
        header[16..20].copy_from_slice(&400_u32.to_be_bytes());
        header[20..24].copy_from_slice(&600_u32.to_be_bytes());
        assert_eq!(png_dimensions(&header), Some((400, 600)));
        assert_eq!(png_dimensions(&header[..20]), None);
    }

    /// A printout's page is drawn as wide as its box, the way a sheet of paper fills the page
    /// it is put on; other pictures stay no taller than 480 points.
    #[test]
    fn a_printout_page_is_not_held_to_a_picture_height() {
        assert_eq!(super::picture_max_height("assets/Notes_13_Bloch-3l.pdf.printout-001.png", 1.0), f32::INFINITY);
        assert_eq!(super::picture_max_height("assets/a.pdf.printout-012.png", 0.5), f32::INFINITY);
        assert_eq!(super::picture_max_height("assets/photo.png", 1.0), 480.0);
        assert_eq!(super::picture_max_height("assets/photo.png", 0.5), 240.0);
        assert_eq!(super::picture_max_height("assets/printout.png", 1.0), 480.0);
    }

    /// Issue: the page read every picture from disk on every frame (a page of printouts on a
    /// network or cloud folder made the window crawl). A picture is read once, and again only
    /// when the file changes.
    #[test]
    fn an_unchanged_picture_is_read_from_disk_once() {
        let t = nocturne_store::testing::TempDir::new("page-image-once");
        std::fs::create_dir_all(t.path().join("assets")).expect("assets");
        std::fs::write(t.path().join("assets").join("a.png"), b"first picture bytes").expect("picture");
        let ctx = egui::Context::default();
        let before = image_reads();
        let first = image_bytes(&ctx, t.path(), "assets/a.png").expect("the picture");
        for _ in 0..4 {
            let again = image_bytes(&ctx, t.path(), "assets/a.png").expect("the picture");
            assert_eq!(again.0, first.0, "the same name while the file is unchanged");
        }
        assert_eq!(image_reads() - before, 1, "five frames, one read");
        assert_eq!(&*first.1, b"first picture bytes");
    }

    #[test]
    fn a_changed_picture_is_read_again_under_a_new_name() {
        let t = nocturne_store::testing::TempDir::new("page-image-changed");
        std::fs::create_dir_all(t.path().join("assets")).expect("assets");
        let file = t.path().join("assets").join("a.png");
        std::fs::write(&file, b"first").expect("picture");
        let ctx = egui::Context::default();
        let before = image_reads();
        let first = image_bytes(&ctx, t.path(), "assets/a.png").expect("the picture");
        std::fs::write(&file, b"a different, longer picture").expect("replaced");
        let second = image_bytes(&ctx, t.path(), "assets/a.png").expect("the picture");
        assert_eq!(image_reads() - before, 2, "read again once it changed");
        assert_ne!(first.0, second.0, "a new name, so egui does not keep showing the old picture");
        assert_eq!(&*second.1, b"a different, longer picture");
    }

    #[test]
    fn pictures_with_the_same_name_on_two_pages_are_kept_apart() {
        let t = nocturne_store::testing::TempDir::new("page-image-two-pages");
        for (page, bytes) in [("one", b"page one's picture".as_slice()), ("two", b"page two's picture".as_slice())] {
            std::fs::create_dir_all(t.path().join(page).join("assets")).expect("assets");
            std::fs::write(t.path().join(page).join("assets").join("a.png"), bytes).expect("picture");
        }
        let ctx = egui::Context::default();
        let one = image_bytes(&ctx, &t.path().join("one"), "assets/a.png").expect("page one's");
        let two = image_bytes(&ctx, &t.path().join("two"), "assets/a.png").expect("page two's");
        assert_ne!(one.0, two.0, "each page's picture has a name of its own");
        assert_eq!(&*two.1, b"page two's picture");
    }

    #[test]
    fn dark_mode_adapts_only_printout_images_and_keys_uri_separately() {
        let t = nocturne_store::testing::TempDir::new("page-image-dark-printout");
        std::fs::create_dir_all(t.path().join("assets")).expect("assets");

        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut png, image::ImageFormat::Png).expect("png");
        let raw_png = png.into_inner();

        std::fs::write(t.path().join("assets").join("doc.printout-001.png"), &raw_png).expect("printout");
        std::fs::write(t.path().join("assets").join("photo.png"), &raw_png).expect("photo");

        let ctx = egui::Context::default();
        let light_printout = image_bytes_for_mode(&ctx, t.path(), "assets/doc.printout-001.png", false).expect("light printout");
        let dark_printout = image_bytes_for_mode(&ctx, t.path(), "assets/doc.printout-001.png", true).expect("dark printout");
        assert_ne!(light_printout.0, dark_printout.0);
        assert!(dark_printout.0.ends_with("#dark"));
        assert_eq!(&*light_printout.1, raw_png.as_slice());
        assert_ne!(&*dark_printout.1, raw_png.as_slice());

        let decoded = image::load_from_memory(&dark_printout.1).expect("decode dark printout").into_rgba8();
        assert!(decoded.get_pixel(0, 0).0[0] <= 32, "dark printout paper must be darkened");

        // Regular photos stay untouched even in dark mode.
        let light_photo = image_bytes_for_mode(&ctx, t.path(), "assets/photo.png", false).expect("light photo");
        let dark_photo = image_bytes_for_mode(&ctx, t.path(), "assets/photo.png", true).expect("dark photo");
        assert_eq!(light_photo.0, dark_photo.0);
        assert_eq!(&*dark_photo.1, raw_png.as_slice());
    }

    use super::*;

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn preview_uses_an_installed_named_family_for_ltr_and_bidi() {
        let mut database = fontdb::Database::new();
        database.load_font_data(crate::fonts::BUNDLED[0].1.to_vec());
        let catalog = crate::fonts::system::Catalog::from_database(database);
        let family = catalog.families().first().expect("fixture family");
        let mut definitions = crate::fonts::definitions();
        let key = catalog.install(family, &mut definitions).expect("install the fixture family");
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions);
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let span = Span { text: "Hello مرحبا".into(), font_family: Some(family.clone()), ..Span::default() };
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let job = job(ui, std::slice::from_ref(&span), 14.0, tokens.text, &tokens, None);
            assert_eq!(job.sections[0].format.font_id.family, key);
            let bidi = pieces(ui.ctx(), std::slice::from_ref(&span), 14.0, tokens.text, &tokens);
            assert_eq!(bidi[0].1.font_id.family, key);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn inline_font_size_scales_the_span_without_changing_the_base_size() {
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let span = Span { text: "larger".into(), font_size: Some(18), ..Span::default() };
        let format = format_of(&span, 11.0, tokens.text, &tokens);
        assert_eq!(format.font_id.size, 18.0);
    }

    #[test]
    fn underline_and_scripts_change_preview_text_format() {
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let underline = Span { underline: true, ..Span::default() };
        assert_ne!(format_of(&underline, 20.0, tokens.text, &tokens).underline, Stroke::NONE);
        for (script, alignment) in [
            (nocturne_formats::markdown::Script::Subscript, egui::Align::BOTTOM),
            (nocturne_formats::markdown::Script::Superscript, egui::Align::TOP),
        ] {
            let span = Span { script: Some(script), ..Span::default() };
            let format = format_of(&span, 20.0, tokens.text, &tokens);
            assert_eq!(format.font_id.size, 14.0);
            assert_eq!(format.valign, alignment);
        }
    }

    #[test]
    fn a_blank_line_is_a_line_tall_so_it_can_be_clicked() {
        use nocturne_formats::markdown::Block;
        let t = crate::theme::Theme::DEFAULT.tokens();
        let ctx = egui::Context::default();
        let mut heights = Vec::new();
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::fonts::install_once(ui.ctx());
            for block in [Block::Paragraph(Vec::new()), Block::Heading { level: 1, spans: Vec::new() }, Block::Quote(Vec::new())] {
                let out =
                    show_block(ui, &block, 0, std::path::Path::new("."), &t, true, Some(nocturne_model::Dir::Ltr), None, None, ui.id().with("block"));
                heights.push(out.response.rect.height());
            }
        });
        frame.textures_delta.clear();
        assert!(heights.iter().all(|h| *h >= 20.0), "an empty line has the height of a line, not a sliver: {heights:?}");
        assert!(is_blank(&Block::Paragraph(Vec::new())) && !is_blank(&Block::Rule));
    }

    #[test]
    fn both_formats_give_the_same_blocks_for_the_same_content() {
        let md = blocks_for(PageFormat::Cmgfm, "# Title\n\n- a\n- b\n");
        let html = blocks_for(PageFormat::Html, "<h1>Title</h1><ul><li>a</li><li>b</li></ul>");
        assert_eq!(md.len(), html.len());
        assert!(matches!(&html[0], Block::Heading { level: 1, .. }));
    }

    #[test]
    fn image_uris_only_for_attachments() {
        let dir = Path::new("/notes/nb/page");
        assert_eq!(image_uri(dir, "assets/a.png").as_deref(), Some("file:///notes/nb/page/assets/a.png"));
        assert_eq!(image_uri(Path::new("C:\\n\\p"), "assets/a b.png").as_deref(), Some("file:///C:/n/p/assets/a%20b.png"));
        assert_eq!(image_uri(Path::new(r"\\?\C:\n\p"), "assets/a.png").as_deref(), Some("file:///C:/n/p/assets/a.png"), "no verbatim prefix");
        assert_eq!(
            image_uri(Path::new(r"\\?\UNC\VBoxSvr\C_DRIVE\p"), "assets/a.png").as_deref(),
            Some("file:////VBoxSvr/C_DRIVE/p/assets/a.png"),
            "a network share keeps its two leading slashes, not a UNC folder"
        );
        assert_eq!(image_uri(dir, "https://x.test/a.png"), None);
        assert_eq!(image_uri(dir, "assets/../../secret.png"), None);
        assert_eq!(image_uri(dir, "assets/"), None);
        assert_eq!(image_uri(dir, "assets/a\\b.png"), None);
        assert_eq!(image_uri(dir, "../assets/a.png"), None);
    }

    #[test]
    fn html_attachment_cards_reach_the_preview_as_linked_images() {
        let blocks = blocks_for(
            PageFormat::Html,
            r#"<p><a href="assets/brief.docx"><img src="assets/brief.docx.png" alt="" width="48"><br>brief.docx</a></p>"#,
        );
        let Block::Paragraph(spans) = &blocks[0] else { panic!("attachment card was not a paragraph") };
        let image = spans.iter().find(|span| span.image.as_deref() == Some("assets/brief.docx.png")).expect("attachment icon");
        assert_eq!(image.link.as_deref(), Some("assets/brief.docx"));
    }

    #[test]
    fn an_attachment_card_hit_follows_its_file_link() {
        let blocks = blocks_for(
            PageFormat::Html,
            r#"<p><a href="assets/brief.docx"><img src="assets/brief.docx.png" alt="" width="48"><br>brief.docx</a></p>"#,
        );
        assert_eq!(link_at_point(&blocks[0], egui::vec2(24.0, 28.0), 400.0, Some(Dir::Ltr)).as_deref(), Some("assets/brief.docx"));
    }

    #[test]
    fn rich_blocks_share_object_selection_kinds() {
        assert_eq!(object_kind(&Block::Image { alt: "a".into(), src: "assets/a.png".into(), width: None, height: None }), Some("image"));
        assert_eq!(object_kind(&Block::Code { lang: "mermaid".into(), text: "graph TD;".into() }), Some("diagram"));
        assert_eq!(object_kind(&Block::Code { lang: "rust".into(), text: "fn main() {}".into() }), Some("code"));
        assert_eq!(object_kind(&Block::MathBlock("x^2".into())), Some("math"));
        assert_eq!(object_kind(&Block::Table { head: vec![], rows: vec![] }), Some("table"));
        assert_eq!(object_kind(&Block::Paragraph(vec![Span { image: Some("assets/a.png".into()), ..Span::default() }])), Some("image"));
        assert_eq!(object_kind(&Block::Paragraph(vec![Span { text: "plain".into(), ..Span::default() }])), None);
    }

    /// An attachment link must resolve to something egui can actually load.
    #[test]
    fn attachment_images_load_through_the_file_loader() {
        use nocturne_store::testing::TempDir;
        let t = TempDir::new("preview-img");
        let page = t.path().join("page");
        std::fs::create_dir_all(page.join("assets")).expect("assets");
        std::fs::write(page.join("assets").join("logo.png"), crate::LOGO_PNG).expect("png");
        let uri = image_uri(&page, "assets/logo.png").expect("uri");
        let ctx = egui::Context::default();
        crate::pictures::install(&ctx);
        let mut last = String::new();
        for _ in 0..100 {
            match ctx.try_load_image(&uri, egui::SizeHint::default()) {
                Ok(egui::load::ImagePoll::Ready { image }) => {
                    assert_eq!(image.size, [256, 256]);
                    return;
                }
                Ok(egui::load::ImagePoll::Pending { .. }) => last = "pending".into(),
                Err(e) => panic!("{uri}: {e}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("never ready: {last}");
    }

    /// A link in an Arabic line is found under the pointer through parley, and the words
    /// around it are not links.
    #[test]
    fn a_link_in_a_right_to_left_line_is_found_under_the_pointer() {
        let blocks = blocks_for(PageFormat::Cmgfm, "مرحبا بالعالم [هذه صفحة](../page-b/) والباقي كلام عادي\n");
        let block = blocks.first().expect("a paragraph");
        let hits: Vec<(i32, Option<String>)> =
            (0..400).step_by(8).map(|x| (x, link_at_point(block, egui::vec2(x as f32, 8.0), 400.0, Some(Dir::Ltr)))).collect();
        let on: Vec<i32> = hits.iter().filter(|(_, h)| h.is_some()).map(|(x, _)| *x).collect();
        assert!(!on.is_empty(), "the link is somewhere on the line: {hits:?}");
        assert!(hits.iter().all(|(_, h)| h.is_none() || h.as_deref() == Some("../page-b/")));
        // The line hangs from the right edge: the first words sit at the far right and are
        // not the link, and the link is left of them.
        assert!(hits.last().is_some_and(|(_, h)| h.is_none()), "the right edge is the first word, not the link");
        let (first_on, last_on) = (*on.first().unwrap_or(&0), *on.last().unwrap_or(&0));
        assert!(last_on < 392 && last_on - first_on > 30, "a contiguous stretch: {first_on}..{last_on}");
        // A left-to-right paragraph is not this painter's; the caller uses egui's layout.
        let ltr = blocks_for(PageFormat::Cmgfm, "Hello [there](../x/) world\n");
        assert_eq!(link_at_point(&ltr[0], egui::vec2(50.0, 8.0), 400.0, Some(Dir::Ltr)), None);
    }

    /// A picture is drawn at its full size even when the layout has no height left.
    ///
    /// This is the defect the Arabic showcase page found: the same picture drew at the top
    /// of one page and came out nothing at all low down another, because egui fits an image
    /// into the space the layout has left and a scrolling page has none once the blocks
    /// above have filled the view.
    #[test]
    fn a_picture_low_on_a_page_is_still_drawn() {
        use nocturne_store::testing::TempDir;
        let t = TempDir::new("preview-low");
        let page = t.path().join("page");
        std::fs::create_dir_all(page.join("assets")).expect("assets");
        std::fs::write(page.join("assets").join("logo.png"), crate::LOGO_PNG).expect("png");
        let blocks = blocks_for(
            PageFormat::Cmgfm,
            "![logo](assets/logo.png)
",
        );
        let ctx = egui::Context::default();
        crate::pictures::install(&ctx);
        let tokens = crate::theme::Theme { mode: crate::theme::Mode::Dark, accent: crate::theme::Accent::Default }.tokens();
        let mut tall = 0.0;
        for _ in 0..100 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                // The blocks above have taken the whole view: nothing is left below.
                let left = ui.available_height();
                ui.allocate_space(egui::vec2(0.0, left));
                let before = ui.cursor().min.y;
                show(ui, &blocks, &page, &tokens, Some(Dir::Ltr), &Justified::default());
                tall = ui.cursor().min.y - before;
            });
            out.textures_delta.clear();
            if tall > 100.0 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the picture came out {tall} points tall");
    }

    /// A picture grows with the page's zoom, also past its own pixel size: zoomed in on a printout,
    /// its page grows with the words, rather than stopping at the size of the picture's pixels.
    #[test]
    fn a_picture_grows_with_the_zoom_past_its_own_size() {
        let t = nocturne_store::testing::TempDir::new("picture-zoom");
        let page = t.path().to_path_buf();
        std::fs::create_dir_all(page.join("assets")).expect("assets");
        std::fs::write(page.join("assets").join("logo.png"), crate::LOGO_PNG).expect("png");
        let blocks = blocks_for(PageFormat::Cmgfm, "![logo](assets/logo.png)\n");
        let ctx = egui::Context::default();
        crate::pictures::install(&ctx);
        let tokens = crate::theme::Theme { mode: crate::theme::Mode::Light, accent: crate::theme::Accent::Default }.tokens();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(8000.0, 8000.0));
        let tall_at = |zoom: f32| {
            let mut tall = 0.0;
            for _ in 0..100 {
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let before = ui.cursor().min.y;
                    let id = ui.id().with("zoomed");
                    show_block_zoomed(ui, &blocks[0], 0, &page, &tokens, false, Some(Dir::Ltr), None, None, id, zoom);
                    tall = ui.cursor().min.y - before;
                });
                out.textures_delta.clear();
                if tall > 40.0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            tall
        };
        let (one, three) = (tall_at(1.0), tall_at(3.0));
        assert!(one > 40.0, "the picture is drawn: {one}");
        assert!(three > one * 2.5, "at 300% the picture is about three times as tall as at 100%: {one} -> {three}");
    }

    #[test]
    fn drawing_every_block_kind_does_not_panic() {
        let md = "# H\n\npara **b** *i* ~~s~~ `c` [l](https://x) $m$ ![a](assets/a.png)\n\n- [ ] t\n- [x] d\n1. n\n\n> q\n\n```mermaid\ngraph TD;\n```\n\n$$\nE\n$$\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n\n![alt](assets/x.png)\n";
        let blocks = blocks_for(PageFormat::Cmgfm, md);
        let ctx = egui::Context::default();
        crate::pictures::install(&ctx);
        let tokens = crate::theme::Theme { mode: crate::theme::Mode::Dark, accent: crate::theme::Accent::Default }.tokens();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            show(ui, &blocks, Path::new("."), &tokens, Some(Dir::Ltr), &Justified::default());
        });
        out.textures_delta.clear();
    }

    #[test]
    fn list_marker_size_follows_effective_body_font_size_and_zoom() {
        let empty: [Span; 0] = [];
        let default_span = [Span { text: "default".into(), ..Span::default() }];
        let larger_span = [Span { text: "larger".into(), font_size: Some(18), ..Span::default() }];
        let huge_span = [Span { text: "huge".into(), font_size: Some(24), ..Span::default() }];

        // Default size at 100% zoom matches base preview body size (14.5).
        assert_eq!(item_marker_size(&empty, 1.0), 14.5);
        assert_eq!(item_marker_size(&default_span, 1.0), 14.5);

        // Larger sizes scale proportionally with font size in points relative to 11 pt.
        assert_eq!(item_marker_size(&larger_span, 1.0), 14.5 * 18.0 / 11.0);
        assert_eq!(item_marker_size(&huge_span, 1.0), 14.5 * 24.0 / 11.0);

        // Zoom scales proportionally for both default and custom font sizes.
        assert_eq!(item_marker_size(&default_span, 1.5), 14.5 * 1.5);
        assert_eq!(item_marker_size(&larger_span, 2.0), 14.5 * 2.0 * 18.0 / 11.0);

        // An inline image before the text does not prevent finding the text font size.
        let with_image =
            [Span { image: Some("assets/icon.png".into()), ..Span::default() }, Span { text: "item".into(), font_size: Some(20), ..Span::default() }];
        assert_eq!(item_marker_size(&with_image, 1.0), 14.5 * 20.0 / 11.0);
    }

    #[test]
    fn list_items_render_with_marker_scaled_for_ordered_and_unordered() {
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let ctx = egui::Context::default();
        crate::fonts::install_once(&ctx);

        let make_item = |ordered: bool, font_size: Option<u8>| Block::Item {
            ordered,
            number: 1,
            task: None,
            depth: 0,
            spans: vec![Span { text: "Item text".into(), font_size, ..Span::default() }],
        };

        let height_of = |block: &Block, zoom: f32| {
            let mut height = 0.0;
            let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
                let out =
                    show_block_zoomed(ui, block, 0, Path::new("."), &tokens, false, Some(Dir::Ltr), None, None, ui.id().with("item_test"), zoom);
                height = out.response.rect.height();
            });
            frame.textures_delta.clear();
            height
        };

        // Unordered list: default size vs larger size.
        let bullet_default = height_of(&make_item(false, None), 1.0);
        let bullet_large = height_of(&make_item(false, Some(24)), 1.0);
        assert!(bullet_default > 10.0, "default bullet item renders: {bullet_default}");
        assert!(bullet_large > bullet_default * 1.3, "larger bullet item is taller: {bullet_default} -> {bullet_large}");

        // Ordered list: default size vs larger size.
        let number_default = height_of(&make_item(true, None), 1.0);
        let number_large = height_of(&make_item(true, Some(24)), 1.0);
        assert!(number_default > 10.0, "default numbered item renders: {number_default}");
        assert!(number_large > number_default * 1.3, "larger numbered item is taller: {number_default} -> {number_large}");

        // Zoom scaling increases rendered height.
        let bullet_zoomed = height_of(&make_item(false, Some(24)), 2.0);
        assert!(bullet_zoomed > bullet_large * 1.6, "zooming scales item height: {bullet_large} -> {bullet_zoomed}");

        // Nested and RTL items render without panicking.
        let rtl_nested = Block::Item {
            ordered: false,
            number: 1,
            task: None,
            depth: 2,
            spans: vec![Span { text: "مرحبا".into(), font_size: Some(18), ..Span::default() }],
        };
        let rtl_height = height_of(&rtl_nested, 1.0);
        assert!(rtl_height > 10.0, "rtl nested item renders: {rtl_height}");
    }

    #[test]
    fn zoomed_printout_reserves_the_same_sheet_for_visible_and_offscreen_annotation() {
        let t = nocturne_store::testing::TempDir::new("printout-visible-geometry");
        std::fs::create_dir_all(t.path().join("assets")).expect("assets");
        let src = "assets/page.pdf.printout-001.png";
        image::RgbaImage::from_pixel(100, 200, image::Rgba([255, 255, 255, 255])).save(t.path().join(src)).expect("png");
        let ctx = egui::Context::default();
        crate::pictures::install(&ctx);
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let block = Block::Image { alt: "Sheet".into(), src: src.into(), width: None, height: None };
        let draw = |visible: bool| {
            let mut observed = None;
            for _ in 0..100 {
                ctx.data_mut(|d| d.remove::<Vec<RenderedImage>>(rendered_images_id()));
                let input =
                    egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 600.0))), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    ui.set_width(500.0);
                    if !visible {
                        ui.set_clip_rect(egui::Rect::from_min_size(egui::pos2(0.0, 1000.0), vec2(500.0, 100.0)));
                    }
                    let id = ui.id().with("printout-geometry");
                    show_block_zoomed(ui, &block, 0, t.path(), &tokens, false, Some(Dir::Ltr), None, None, id, 1.5);
                });
                output.textures_delta.clear();
                observed = ctx.data(|d| d.get_temp::<Vec<RenderedImage>>(rendered_images_id())).and_then(|v| v.first().cloned());
                if observed.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            observed.expect("sheet geometry")
        };
        let offscreen = draw(false);
        let visible = draw(true);
        for sheet in [&visible, &offscreen] {
            assert!((sheet.rect.width() - 150.0).abs() < 0.1);
            assert!((sheet.rect.height() - 300.0).abs() < 0.1);
            assert_eq!(sheet.src, src);
        }
        assert_eq!(visible.rect, offscreen.rect);
    }

    #[test]
    fn reading_colors_leave_export_source_bytes_untouched() {
        let t = nocturne_store::testing::TempDir::new("printout-original-export");
        std::fs::create_dir_all(t.path().join("assets")).expect("assets");
        let src = "assets/page.pdf.printout-001.png";
        let path = t.path().join(src);
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255])).save(&path).expect("png");
        let original = std::fs::read(&path).expect("source");
        let ctx = egui::Context::default();
        for paper in [nocturne_engine::folio::Paper::Warm, nocturne_engine::folio::Paper::Night] {
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("folio-options"), nocturne_engine::folio::FolioOptions { paper, ..Default::default() }));
            let (_, screen) = image_bytes_for_mode(&ctx, t.path(), src, false).expect("screen image");
            assert_ne!(&*screen, original.as_slice());
            assert_eq!(std::fs::read(&path).expect("export source"), original);
        }
    }

    #[test]
    fn rendered_images_are_recorded_for_standalone_and_inline_images() {
        let t = nocturne_store::testing::TempDir::new("preview-img-hits");
        let page_dir = t.path();
        let assets_dir = page_dir.join("assets");
        std::fs::create_dir_all(&assets_dir).expect("assets");
        let png_bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRtest";
        std::fs::write(assets_dir.join("pic.png"), png_bytes).expect("write pic.png");
        std::fs::write(assets_dir.join("inline.png"), png_bytes).expect("write inline.png");

        let ctx = egui::Context::default();
        crate::fonts::install_once(&ctx);
        let tokens = crate::theme::Theme::DEFAULT.tokens();

        let blocks = [
            Block::Image { alt: "Test picture".into(), src: "assets/pic.png".into(), width: Some(100.0), height: Some(80.0) },
            Block::Paragraph(vec![
                Span { text: "Some text ".into(), ..Span::default() },
                Span { image: Some("assets/inline.png".into()), ..Span::default() },
            ]),
        ];

        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            for (i, block) in blocks.iter().enumerate() {
                let id = ui.id().with(("block", i));
                let _ = show_block_zoomed(ui, block, i, page_dir, &tokens, false, Some(Dir::Ltr), None, None, id, 1.0);
            }
        });
        frame.textures_delta.clear();

        let images = ctx.data(|d| d.get_temp::<Vec<RenderedImage>>(rendered_images_id())).unwrap_or_default();
        assert_eq!(images.len(), 2, "both standalone and inline image are recorded");
        assert_eq!(images[0].block, 0);
        assert_eq!(images[0].src, "assets/pic.png");
        assert!(images[0].rect.width() > 0.0 && images[0].rect.height() > 0.0);
        assert_eq!(images[1].block, 1);
        assert_eq!(images[1].src, "assets/inline.png");
        assert!(images[1].rect.width() > 0.0 && images[1].rect.height() > 0.0);
    }

    #[test]
    fn link_at_point_zoomed_scales_bidi_and_attachment_hit_targets() {
        let cards = blocks_for(
            PageFormat::Html,
            r#"<p><a href="assets/brief.docx"><img src="assets/brief.docx.png" alt="" width="48"><br>brief.docx</a></p>"#,
        );
        // At zoom=2.0 the attachment card hit box doubles (112x128); at zoom=0.5 it halves (28x32).
        assert_eq!(link_at_point_zoomed(&cards[0], egui::vec2(80.0, 80.0), 800.0, Some(Dir::Ltr), 1.0), None);
        assert_eq!(link_at_point_zoomed(&cards[0], egui::vec2(80.0, 80.0), 800.0, Some(Dir::Ltr), 2.0).as_deref(), Some("assets/brief.docx"));
        assert_eq!(link_at_point_zoomed(&cards[0], egui::vec2(40.0, 40.0), 200.0, Some(Dir::Ltr), 0.5), None);
        assert_eq!(link_at_point_zoomed(&cards[0], egui::vec2(12.0, 14.0), 200.0, Some(Dir::Ltr), 0.5).as_deref(), Some("assets/brief.docx"));

        // For an RTL/Arabic line, doubling width and zoom doubles the screen x span of the link.
        let rtl = blocks_for(PageFormat::Cmgfm, "مرحبا بالعالم [هذه صفحة](../page-b/) والباقي كلام عادي\n");
        let block = rtl.first().expect("arabic paragraph");
        let span_for = |zoom: f32| {
            let width = 400.0 * zoom;
            let on: Vec<f32> = (0..(width as i32))
                .step_by(4)
                .filter_map(|x| {
                    let xf = x as f32;
                    link_at_point_zoomed(block, egui::vec2(xf, 8.0 * zoom), width, Some(Dir::Ltr), zoom).map(|_| xf)
                })
                .collect();
            (*on.first().expect("start"), *on.last().expect("end"))
        };
        let (a1, b1) = span_for(1.0);
        let (a2, b2) = span_for(2.0);
        let w1 = b1 - a1;
        let w2 = b2 - a2;
        assert!(w1 > 20.0 && w2 > w1 * 1.6, "2x zoomed bidi link hit width should scale up: 1x=({a1}..{b1}, w={w1}), 2x=({a2}..{b2}, w={w2})");
        // Clicking the 1x link midpoint scaled by 2x must still hit the link at 2x zoom.
        let mid_1x = (a1 + b1) * 0.5;
        assert_eq!(link_at_point_zoomed(block, egui::vec2(mid_1x * 2.0, 16.0), 800.0, Some(Dir::Ltr), 2.0).as_deref(), Some("../page-b/"));
    }
}
