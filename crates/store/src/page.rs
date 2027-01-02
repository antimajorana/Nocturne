//! Reading and writing the content of a page.

use crate::error::{Result, StoreError};
use crate::tree::{page_file, raw_title, read_node};
use nocturne_formats::{boxes, frontmatter, html};
use nocturne_model::{Container, Dir, PageFormat, container, id::new_id, justify, kv, tablecols, time::iso_now};
use std::fs;
use std::io::Write;
use std::path::Path;

/// Pages larger than this are refused (a guard against hostile or accidental input).
pub const MAX_PAGE_BYTES: usize = 50 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub format: PageFormat,
    /// The title shown for this page: a real title, or `tree::UNTITLED_PAGE` when it has
    /// none. For the window's title area, which is drawn blank rather than showing that
    /// fallback as if it were content, see `has_title`.
    pub title: String,
    /// True when the page carries a title of its own. `false` means `title` is only the
    /// fallback shown in the tree and the page list; the window draws its title area blank
    /// in that case rather than putting `tree::UNTITLED_PAGE` into an editable box, which
    /// would read as content someone had typed.
    pub has_title: bool,
    /// The editable part: the inside of the HTML body, or the Markdown after the front matter.
    pub body: String,
    /// Which way the whole page reads, if the writer said. `None` means each line decides
    /// for itself, from its own first letter.
    pub dir: Option<Dir>,
}

mod versions;
#[cfg(test)]
use versions::version_dir;
pub use versions::{Version, VersionPreview, remove_ink_file, restore_version, version_preview, versions};

pub fn load_page(dir: &Path) -> Result<Page> {
    let _guard = versions::lock()?;
    versions::recover_restore(dir)?;
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let meta = fs::metadata(&file).map_err(|e| StoreError::io("read", &file, e))?;
    if meta.len() > MAX_PAGE_BYTES as u64 {
        return Err(StoreError::invalid("this page is too large to open"));
    }
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    let body = body_of(format, &text);
    let has_title = raw_title(format, &text).is_some();
    let title = read_node(dir).map(|i| i.title).unwrap_or_default();
    Ok(Page { format, title, has_title, body, dir: read_direction(&text, format) })
}

pub(crate) fn with_id(format: PageFormat, text: &str, id: &str) -> String {
    match format {
        PageFormat::Html if html::meta(text, "nocturne:id").as_deref() == Some(id) => text.to_string(),
        PageFormat::Html => html::set_meta(text, "nocturne:id", &html::escape(id)),
        PageFormat::Cmgfm => {
            let (front, body) = frontmatter::split_front(text);
            if frontmatter::value(&front, "id").as_deref() == Some(id) {
                return text.to_string();
            }
            let id = kv::quote(id);
            if front.is_empty() {
                return format!("---\nid: {id}\n---\n\n{body}");
            }
            format!("{}{body}", frontmatter::set_value(&front, "id", &id))
        }
    }
}

/// The editable part of a page's file: the inside of the HTML body, or the Markdown after the
/// front matter.
fn body_of(format: PageFormat, text: &str) -> String {
    match format {
        PageFormat::Html => html::inner(text),
        PageFormat::Cmgfm => frontmatter::split_front(text).1.trim_start_matches('\n').to_string(),
    }
}

/// The name the page direction goes by in both formats.
const DIR_KEY: &str = "dir";
const DIR_META: &str = "nocturne:dir";

/// The direction written in a page's own file, if any.
fn read_direction(text: &str, format: PageFormat) -> Option<Dir> {
    let raw = match format {
        PageFormat::Html => html::meta(text, DIR_META),
        PageFormat::Cmgfm => frontmatter::value(&frontmatter::split_front(text).0, DIR_KEY),
    }?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "rtl" => Some(Dir::Rtl),
        "ltr" => Some(Dir::Ltr),
        _ => None,
    }
}

/// Which way the whole page reads, as written in its file.
pub fn direction(dir: &Path) -> Result<Option<Dir>> {
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    Ok(read_direction(&text, format))
}

/// Writes the page's direction into its own file, so it travels with the folder.
/// `None` takes it out again and lets every line decide for itself.
pub fn set_direction(dir: &Path, want: Option<Dir>) -> Result<()> {
    let _guard = versions::lock()?;
    versions::recover_restore(dir)?;
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    let out = match (format, want) {
        (PageFormat::Html, Some(d)) => html::set_meta(&text, DIR_META, d.id()),
        // An HTML page keeps the meta tag with an empty value rather than losing the line.
        (PageFormat::Html, None) => html::set_meta(&text, DIR_META, ""),
        (PageFormat::Cmgfm, want) => {
            let (front, rest) = frontmatter::split_front(&text);
            let front = match want {
                Some(d) => frontmatter::set_value(&front, DIR_KEY, d.id()),
                None => frontmatter::remove_value(&front, DIR_KEY),
            };
            format!("{front}{rest}")
        }
    };
    write_atomic_locked(&file, &out)
}

/// Where older versions kept the boxes: a line in the head or the front matter. Still read, so
/// an older page keeps its arrangement, and cleared the next time the boxes are written.
const BOXES_KEY: &str = "containers";
const BOXES_META: &str = "nocturne:containers";

/// The containers a page keeps. They are elements in the page's own text
/// ([`nocturne_formats::boxes`]); a page from an older version has them on a line in its head or
/// front matter instead, and that is read when the text has none. An empty list means the page
/// has never been arranged, and is one column of blocks.
pub fn containers(dir: &Path) -> Result<Vec<Container>> {
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    if let (_, Some(in_the_text)) = boxes::read(format, &body_of(format, &text)) {
        return Ok(in_the_text);
    }
    let raw = match format {
        PageFormat::Html => html::meta(&text, BOXES_META),
        PageFormat::Cmgfm => frontmatter::value(&frontmatter::split_front(&text).0, BOXES_KEY),
    };
    Ok(raw.map(|r| container::parse(&r)).unwrap_or_default())
}

/// Arranges the page's blocks in these boxes, by writing them into the page's own text as
/// elements around the blocks. An empty list takes the boxes out again: one column. The counts
/// must add up to the page's blocks, and a page with markup the block model would drop is
/// refused rather than rewritten.
pub fn set_containers(dir: &Path, arrangement: &[Container]) -> Result<()> {
    let _guard = versions::lock()?;
    versions::recover_restore(dir)?;
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    let body = body_of(format, &text);
    if format == PageFormat::Html && html::unsupported_tag(&body).is_some() {
        return Err(StoreError::invalid("this page has markup the block editor would lose, so its boxes cannot be written"));
    }
    let (blocks, _) = boxes::read(format, &body);
    let wanted = (!arrangement.is_empty()).then_some(arrangement);
    if let Some(wanted) = wanted {
        let counted = wanted
            .iter()
            .try_fold(0usize, |acc, c| acc.checked_add(c.blocks))
            .ok_or_else(|| StoreError::invalid("the boxes hold too many blocks"))?;
        if counted != blocks.len() {
            return Err(StoreError::invalid(format!("the boxes hold {counted} blocks but the page has {}", blocks.len())));
        }
    }
    let body = boxes::write(format, &blocks, wanted);
    check_page_size(&body)?;
    let out = with_body(format, &text, &body, &iso_now(), None)?;
    write_atomic_locked(&file, &without_old_boxes(format, &out))
}

/// The page's file text with the line an older version kept the boxes on taken out of the head
/// or the front matter. Unchanged when there is no such line.
fn without_old_boxes(format: PageFormat, text: &str) -> String {
    match format {
        PageFormat::Html if html::meta(text, BOXES_META).is_some() => html::set_meta(text, BOXES_META, ""),
        PageFormat::Cmgfm => {
            let (front, rest) = frontmatter::split_front(text);
            if frontmatter::value(&front, BOXES_KEY).is_none() {
                return text.to_string();
            }
            format!("{}{rest}", frontmatter::remove_value(&front, BOXES_KEY))
        }
        _ => text.to_string(),
    }
}

/// The page file's head as text: the `<head>` of an HTML page, the front matter of a
/// Markdown one. What the page records about itself, for the code view to show.
pub fn head_text(dir: &Path) -> Result<String> {
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    Ok(match format {
        PageFormat::Html => match text.find("<body") {
            Some(at) => text[..at].to_string(),
            None => text,
        },
        PageFormat::Cmgfm => frontmatter::split_front(&text).0.to_string(),
    })
}

/// The ink files in a page's folder, in name order.
///
/// A file is ink because its SVG carries Nocturne's ink namespace, not because of what
/// it is called: an ordinary picture dropped in the folder is never mistaken for one, and
/// neither is the plain copy that Save Picture writes. Only the first few kilobytes of
/// each file are read.
pub fn ink_files(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.to_ascii_lowercase().ends_with(".svg") || versions::is_conflict_copy_name(&name) || !entry.path().is_file() {
            continue;
        }
        let Ok(head) = read_head(&entry.path(), 4096) else { continue };
        if nocturne_ink::svg::is_ink(&head) {
            found.push(name);
        }
    }
    found.sort();
    found
}

/// Reads and parses the primary editable `ink.svg` drawing of a page folder, if present.
pub fn load_ink_drawing(dir: &Path) -> Option<nocturne_ink::Drawing> {
    let text = fs::read_to_string(dir.join("ink.svg")).ok()?;
    nocturne_ink::svg::read(&text).ok().map(|(drawing, _)| drawing)
}

/// The first `want` bytes of a file, as text. Used to look at a head without reading a
/// drawing that may be megabytes.
fn read_head(path: &Path, want: usize) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut buffer = vec![0u8; want];
    let read = file.read(&mut buffer)?;
    buffer.truncate(read);
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

/// The paper a page is drawn on, and the colour behind it. Both are the page's own, the
/// way OneNote gives a page its rule lines and its page colour, and both live in the head
/// beside the direction.
const PAPER_KEY: &str = "paper";
const PAPER_META: &str = "nocturne:paper";
const COLOUR_KEY: &str = "page-color";
const COLOUR_META: &str = "nocturne:page-color";

/// The paper and the colour a page carries, as they are written: `(paper, colour)`. Either
/// is `None` when the page says nothing and the window's own choice stands.
pub fn appearance(dir: &Path) -> Result<(Option<String>, Option<String>)> {
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    Ok(appearance_from_text(format, &text))
}

fn appearance_from_text(format: PageFormat, text: &str) -> (Option<String>, Option<String>) {
    let read = |meta: &str, key: &str| {
        match format {
            PageFormat::Html => paper_html_head(text).and_then(|(start, end)| html::meta(&text[start..end], meta)),
            PageFormat::Cmgfm => frontmatter::value(&frontmatter::split_front(text).0, key),
        }
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    };
    (read(PAPER_META, PAPER_KEY), read(COLOUR_META, COLOUR_KEY))
}

/// Writes both values; `None` clears the corresponding metadata.
pub fn set_appearance(dir: &Path, paper: Option<&str>, colour: Option<&str>) -> Result<()> {
    update_appearance(dir, Some(paper), Some(colour), None).map(|_| ())
}

/// The contents and closing tag of an HTML head, never a body `<header>`.
fn paper_html_head(text: &str) -> Option<(usize, usize)> {
    let (at, _) = text.match_indices("<head").find(|(i, _)| text.as_bytes().get(i + 5).is_some_and(|b| *b == b'>' || b.is_ascii_whitespace()))?;
    if text.find("<body").is_some_and(|body| body < at) {
        return None;
    }
    let start = at + text[at..].find('>')? + 1;
    let end = start + text[start..].find("</head>")?;
    if text[start..end].contains("<body") {
        return None;
    }
    Some((start, end + "</head>".len()))
}

/// Update a metadata field without touching the page body or a leading BOM.
fn change_paper_metadata(text: &str, format: PageFormat, meta: &str, key: &str, value: Option<&str>) -> Result<String> {
    match format {
        PageFormat::Html => {
            let (start, end) = paper_html_head(text).ok_or_else(|| StoreError::invalid("the page has no writable HTML head"))?;
            let head = &text[start..end];
            let head = match value {
                Some(value) => html::set_meta(head, meta, value),
                None => html::remove_meta(head, meta),
            };
            Ok(format!("{}{head}{}", &text[..start], &text[end..]))
        }
        PageFormat::Cmgfm => {
            let bom = if text.starts_with('\u{feff}') { "\u{feff}" } else { "" };
            let (front, body) = frontmatter::split_front(text);
            if front.is_empty() {
                return Err(StoreError::invalid("the page has no writable Markdown front matter"));
            }
            let front = match value {
                Some(value) if value.starts_with('#') => frontmatter::set_value(&front, key, &nocturne_model::kv::quote(value)),
                Some(value) => frontmatter::set_value(&front, key, value),
                None => frontmatter::remove_value(&front, key),
            };
            Ok(format!("{bom}{front}{body}"))
        }
    }
}

/// Atomically update selected appearance fields. An outer `None` preserves a field;
/// `Some(None)` clears it. The lock covers reading as well as writing the page.
pub fn update_appearance(
    dir: &Path,
    paper: Option<Option<&str>>,
    colour: Option<Option<&str>>,
    rules: Option<Option<&str>>,
) -> Result<PageAppearance> {
    let _guard = versions::lock()?;
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    versions::recover_restore(dir)?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    let mut out = text.clone();
    for (meta, key, change) in [(PAPER_META, PAPER_KEY, paper), (COLOUR_META, COLOUR_KEY, colour), (RULES_META, RULES_KEY, rules)] {
        let Some(value) = change else { continue };
        out = change_paper_metadata(&out, format, meta, key, value)?;
    }
    let read = |meta: &str, key: &str| {
        match format {
            PageFormat::Html => paper_html_head(&out).and_then(|(start, end)| html::meta(&out[start..end], meta)),
            PageFormat::Cmgfm => frontmatter::value(&frontmatter::split_front(&out).0, key),
        }
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    };
    let result = (read(PAPER_META, PAPER_KEY), read(COLOUR_META, COLOUR_KEY), read(RULES_META, RULES_KEY));
    if out != text {
        write_atomic_locked(&file, &out)?;
    }
    Ok(result)
}

/// Stored paper pattern, sheet colour and rule colour.
pub type PageAppearance = (Option<String>, Option<String>, Option<String>);

const RULES_KEY: &str = "rule-color";
const RULES_META: &str = "nocturne:rule-color";

const CANVAS_KEY: &str = "canvas-layout";
const CANVAS_META: &str = "nocturne:canvas-layout";

/// The arrangement of paper behind the page's content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CanvasLayout {
    #[default]
    Infinite,
    Portrait,
    Landscape,
    LetterPortrait,
    LetterLandscape,
    A3Portrait,
    A3Landscape,
    Square,
    Widescreen,
}

impl CanvasLayout {
    pub const ALL: [Self; 9] = [
        Self::Infinite,
        Self::Portrait,
        Self::Landscape,
        Self::LetterPortrait,
        Self::LetterLandscape,
        Self::A3Portrait,
        Self::A3Landscape,
        Self::Square,
        Self::Widescreen,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Infinite => "infinite",
            Self::Portrait => "portrait",
            Self::Landscape => "landscape",
            Self::LetterPortrait => "letter-portrait",
            Self::LetterLandscape => "letter-landscape",
            Self::A3Portrait => "a3-portrait",
            Self::A3Landscape => "a3-landscape",
            Self::Square => "square",
            Self::Widescreen => "widescreen",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|layout| layout.id().eq_ignore_ascii_case(value.trim()))
    }
}

pub fn canvas_layout(dir: &Path) -> Result<CanvasLayout> {
    let (format, _) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let head = head_text(dir)?;
    let value = match format {
        PageFormat::Html => paper_html_head(&head).and_then(|(start, end)| html::meta(&head[start..end], CANVAS_META)),
        PageFormat::Cmgfm => frontmatter::value(&head, CANVAS_KEY),
    };
    Ok(value.and_then(|value| CanvasLayout::parse(&value)).unwrap_or_default())
}

pub fn set_canvas_layout(dir: &Path, layout: CanvasLayout) -> Result<()> {
    let _guard = versions::lock()?;
    versions::recover_restore(dir)?;
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    let value = (layout != CanvasLayout::Infinite).then_some(layout.id());
    let out = change_paper_metadata(&text, format, CANVAS_META, CANVAS_KEY, value)?;
    if out == text { Ok(()) } else { write_atomic_locked(&file, &out) }
}

/// The colour a page's rule and grid lines are drawn in (issue #288), as it is written, or
/// `None` when the page says nothing and its lines are the theme's own grey.
pub fn rule_colour(dir: &Path) -> Result<Option<String>> {
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    Ok(match format {
        PageFormat::Html => paper_html_head(&text).and_then(|(start, end)| html::meta(&text[start..end], RULES_META)),
        PageFormat::Cmgfm => frontmatter::value(&frontmatter::split_front(&text).0, RULES_KEY),
    }
    .map(|v| v.trim().to_string())
    .filter(|v| !v.is_empty()))
}

/// Writes it into the page's own file, beside the paper. `None` takes the line out again.
pub fn set_rule_colour(dir: &Path, colour: Option<&str>) -> Result<()> {
    update_appearance(dir, None, None, Some(colour)).map(|_| ())
}

const COLUMNS_KEY: &str = "columns";
const COLUMNS_META: &str = "nocturne:columns";

/// The column widths the page's tables were given. Empty means every table is drawn at
/// the usual width, which is what a page says until a column is dragged.
pub fn table_columns(dir: &Path) -> Result<tablecols::Widths> {
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    let raw = match format {
        PageFormat::Html => html::meta(&text, COLUMNS_META),
        PageFormat::Cmgfm => frontmatter::value(&frontmatter::split_front(&text).0, COLUMNS_KEY),
    };
    Ok(raw.map(|r| tablecols::parse(&r)).unwrap_or_default())
}

/// Writes them into the page's own file, beside the arrangement of its boxes.
pub fn set_table_columns(dir: &Path, widths: &tablecols::Widths) -> Result<()> {
    let _guard = versions::lock()?;
    versions::recover_restore(dir)?;
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    write_atomic_locked(&file, &with_table_columns(format, &text, widths))
}

fn with_table_columns(format: PageFormat, text: &str, widths: &tablecols::Widths) -> String {
    let line = tablecols::write(widths);
    match format {
        PageFormat::Html => html::set_meta(text, COLUMNS_META, &line),
        PageFormat::Cmgfm => {
            let (front, rest) = frontmatter::split_front(text);
            let front =
                if widths.is_empty() { frontmatter::remove_value(&front, COLUMNS_KEY) } else { frontmatter::set_value(&front, COLUMNS_KEY, &line) };
            format!("{front}{rest}")
        }
    }
}

const JUSTIFY_KEY: &str = "justify";
const JUSTIFY_META: &str = "nocturne:justify";

/// Which paragraphs of the page are justified. Empty means every paragraph is drawn ragged
/// at its far edge, which is what a page says until one is asked for.
///
/// The line names the paragraphs by their place among the page's blocks; the words of the
/// page are not touched, so the file reads the same to any other program. See
/// [`nocturne_model::justify`] and `docs/dom_serialization/page-model.md` section 2 for why it is here and
/// not in the markup.
pub fn justified(dir: &Path) -> Result<justify::Justified> {
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    let raw = match format {
        PageFormat::Html => html::meta(&text, JUSTIFY_META),
        PageFormat::Cmgfm => frontmatter::value(&frontmatter::split_front(&text).0, JUSTIFY_KEY),
    };
    Ok(raw.map(|r| justify::parse(&r)).unwrap_or_default())
}

/// Writes them into the page's own file, beside the table column widths.
pub fn set_justified(dir: &Path, marked: &justify::Justified) -> Result<()> {
    let _guard = versions::lock()?;
    versions::recover_restore(dir)?;
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    write_atomic_locked(&file, &with_justified(format, &text, marked))
}

fn with_justified(format: PageFormat, text: &str, marked: &justify::Justified) -> String {
    let line = justify::write(marked);
    match format {
        PageFormat::Html => html::set_meta(text, JUSTIFY_META, &line),
        PageFormat::Cmgfm => {
            let (front, rest) = frontmatter::split_front(text);
            let front =
                if marked.is_empty() { frontmatter::remove_value(&front, JUSTIFY_KEY) } else { frontmatter::set_value(&front, JUSTIFY_KEY, &line) };
            format!("{front}{rest}")
        }
    }
}

/// Saves the editable part of a page, keeping its metadata and updating `updated`.
/// Returns the new `updated` timestamp.
pub fn save_body(dir: &Path, body: &str) -> Result<String> {
    save_body_for_page(dir, body, None)
}

/// Recheck the page ID captured by a queued save, under the writer lock and
/// against the same file used to preserve metadata. A different page may have
/// taken over this folder while the job was waiting for a previous write.
pub fn save_body_for_page(dir: &Path, body: &str, expected_id: Option<&str>) -> Result<String> {
    save_body_checked(dir, body, expected_id, None, None)
}

/// Saves the body and any affected block-indexed layout marks in one atomic write.
pub fn save_body_with_marks(dir: &Path, body: &str, columns: Option<&tablecols::Widths>, justified: Option<&justify::Justified>) -> Result<String> {
    save_body_checked(dir, body, None, columns, justified)
}

fn save_body_checked(
    dir: &Path,
    body: &str,
    expected_id: Option<&str>,
    columns: Option<&tablecols::Widths>,
    justified: Option<&justify::Justified>,
) -> Result<String> {
    let _guard = versions::lock()?;
    versions::recover_restore(dir)?;
    if body.len() > MAX_PAGE_BYTES {
        return Err(StoreError::invalid("this page is too large to save"));
    }
    let (format, file) = page_file(dir).ok_or_else(|| StoreError::NotFound(format!("{} is not a page", dir.display())))?;
    let text = fs::read_to_string(&file).map_err(|e| StoreError::io("read", &file, e))?;
    let now = iso_now();
    let out = with_body(format, &text, body, &now, expected_id)?;
    // A body with its boxes in the text says everything the older line said, so the line goes.
    let mut out = if boxes::read(format, body).1.is_some() { without_old_boxes(format, &out) } else { out };
    if let Some(columns) = columns {
        out = with_table_columns(format, &out, columns);
    }
    if let Some(justified) = justified {
        out = with_justified(format, &out, justified);
    }
    write_atomic_locked(&file, &out)?;
    Ok(now)
}

fn with_body(format: PageFormat, text: &str, body: &str, updated: &str, expected_id: Option<&str>) -> Result<String> {
    let replaced = || StoreError::invalid("the original page moved or was replaced before saving");
    match format {
        PageFormat::Html => {
            if expected_id.is_some() && html::meta(text, "nocturne:id").as_deref() != expected_id {
                return Err(replaced());
            }
            Ok(html::set_meta(&html::replace_inner(text, body), "nocturne:updated", updated))
        }
        PageFormat::Cmgfm => {
            let (front, _) = frontmatter::split_front(text);
            if expected_id.is_some() && frontmatter::value(&front, "id").as_deref() != expected_id {
                return Err(replaced());
            }
            let front = if front.is_empty() { front } else { kv::replace_line(&front, "updated:", &format!("updated: {updated}")) };
            Ok(format!("{front}\n{}", body.trim_start_matches('\n')))
        }
    }
}

/// Writes a file by writing a temporary file next to it and renaming it over the
/// target, so a crash cannot leave half a page.
///
/// A page file larger than [`MAX_PAGE_BYTES`] is refused before anything is written: it could
/// not be opened again, and the page on disk is kept as it was. The limit is on the whole
/// file, head and all, because that is what [`load_page`] measures (issue #113).
pub fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let _guard = versions::lock()?;
    write_atomic_locked(path, text)
}

/// A synced revision can replace the last editable copy on this device.
/// Save the outgoing text and ink even inside the usual autosave interval.
/// Recheck the file under the same writer lock used for autosave, after
/// recovering any interrupted restore. The check must only read the file.
pub fn write_synced_text(path: &Path, text: &str, check_current: impl FnOnce() -> Result<()>) -> Result<()> {
    let _guard = versions::lock()?;
    checkpoint_before_write(path, text, true)?;
    check_current()?;
    write_atomic_file(path, text)
}

fn write_atomic_locked(path: &Path, text: &str) -> Result<()> {
    checkpoint_before_write(path, text, false)?;
    write_atomic_file(path, text)
}

fn checkpoint_before_write(path: &Path, text: &str, force: bool) -> Result<()> {
    if let Some(parent) = path.parent()
        && let Some((_, page)) = crate::tree::page_file(parent)
    {
        versions::recover_restore(parent)?;
        if page == path {
            versions::check_page_write(parent, text)?;
            versions::snapshot_current(parent, force)?;
        } else if versions::is_ink_write(path, text)? {
            versions::check_ink_write(parent, path, text)?;
            versions::snapshot_current(parent, force)?;
        }
    }
    Ok(())
}

fn check_page_size(text: &str) -> Result<()> {
    if text.len() > MAX_PAGE_BYTES {
        return Err(StoreError::invalid("this page is too large to save"));
    }
    Ok(())
}

pub(crate) fn write_atomic_file(path: &Path, text: &str) -> Result<()> {
    let permissions = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Some(meta.permissions()),
        Ok(_) => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(StoreError::io("read permissions", path, e)),
    };
    let tmp = path.with_file_name(format!(".nocturne-{}.tmp-write", new_id()));
    write_new_file(&tmp, text.as_bytes(), permissions)?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        StoreError::io("replace", path, e)
    })?;
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        sync_directory(parent)?;
    }
    Ok(())
}

/// Flush directory entries where the host filesystem supports it. Filesystems
/// without directory flushing retain the file-sync and atomic-rename guarantees.
pub fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        match fs::File::open(path).and_then(|directory| directory.sync_all()) {
            Ok(()) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::Unsupported | std::io::ErrorKind::InvalidInput) => {}
            Err(e) => return Err(StoreError::io("flush folder", path, e)),
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_new_file(path: &Path, bytes: &[u8], permissions: Option<fs::Permissions>) -> Result<()> {
    let mut file = fs::File::create_new(path).map_err(|e| StoreError::io("create", path, e))?;
    let written = (|| -> Result<()> {
        if let Some(permissions) = permissions {
            file.set_permissions(permissions).map_err(|e| StoreError::io("set permissions", path, e))?;
        }
        file.write_all(bytes).map_err(|e| StoreError::io("write", path, e))?;
        // Browser notebooks write directly to the host's virtual filesystem.
        #[cfg(not(target_arch = "wasm32"))]
        file.sync_all().map_err(|e| StoreError::io("flush", path, e))?;
        Ok(())
    })();
    drop(file);
    if written.is_err() {
        let _ = fs::remove_file(path);
    }
    written
}

#[cfg(test)]
mod tests {
    /// Issue #113: a body at the limit was saved, but the page file round it was larger than
    /// the limit, so the page could not be opened again. A save that would make the file too
    /// large is refused and the page is left as it was; one that fits opens again.
    #[test]
    fn every_page_that_saves_opens_again() {
        let t = crate::testing::TempDir::new("page-size-limit");
        let settings = crate::settings::Settings::at(t.path().join("settings.toml"));
        let notebook = crate::ops::create_notebook(t.path(), "Notebook", None, &settings).expect("notebook");
        for format in [nocturne_model::PageFormat::Html, nocturne_model::PageFormat::Cmgfm] {
            let page = crate::ops::create_node(&notebook, &format!("Page {}", format.id()), nocturne_model::NodeKind::Page, Some(format), &settings)
                .expect("page");
            save_body(&page, "kept").expect("a small save");
            let (_, file) = crate::tree::page_file(&page).expect("the page file");
            let before = fs::read_to_string(&file).expect("the page file");

            let full = "a".repeat(MAX_PAGE_BYTES);
            assert!(save_body(&page, &full).is_err(), "{format:?}: a body at the limit leaves no room for the page round it");
            assert_eq!(fs::read_to_string(&file).expect("the page file"), before, "{format:?}: the refused save changed nothing");
            assert_eq!(load_page(&page).expect("the kept page opens").body.trim(), "kept");

            let fits = "a".repeat(MAX_PAGE_BYTES - 64 * 1024);
            save_body(&page, &fits).expect("a body that fits with its head");
            assert_eq!(load_page(&page).expect("the saved page opens again").body.trim().len(), fits.len(), "{format:?}");
        }
    }

    #[test]
    fn page_versions_restore_the_saved_page_file() {
        let t = crate::testing::TempDir::new("page-versions");
        let settings = crate::settings::Settings::at(t.path().join("settings.toml"));
        let notebook = crate::ops::create_notebook(t.path(), "Notebook", None, &settings).expect("notebook");
        let page = crate::ops::create_node(&notebook, "Page", nocturne_model::NodeKind::Page, None, &settings).expect("page");
        let initial = load_page(&page).expect("initial page").body;

        save_body(&page, "first version").expect("first save");
        let saved_versions = versions(&page).expect("versions");
        assert_eq!(saved_versions.len(), 1);
        save_body(&page, "second version").expect("second save");
        restore_version(&page, &saved_versions[0].id).expect("restore");
        assert_eq!(load_page(&page).expect("page").body, initial);
        assert_eq!(versions(&page).expect("versions after restore").len(), 2);
    }

    /// A file is ink because of the namespace inside it, not because of its name.
    #[test]
    fn the_ink_files_of_a_page_are_the_ones_with_our_namespace() {
        let t = crate::testing::TempDir::new("ink-files");
        let s = crate::settings::Settings::at(t.path().join("s.toml"));
        let nb = crate::ops::create_notebook(&t.path().join("nb"), "NB", None, &s).expect("nb");
        let page = crate::ops::create_node(&nb, "P", nocturne_model::NodeKind::Page, None, &s).expect("page");

        let ours = "<?xml version=\"1.0\"?>
<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:nc=\"https://nocturne.org/ns/ink\"><title>Ink</title></svg>";
        fs::write(page.join("ink.svg"), ours).expect("write");
        fs::write(page.join("ink-2.svg"), ours).expect("write");
        // A picture of someone's own, and the plain copy the Draw tab writes: neither is ink.
        fs::write(page.join("plan.svg"), "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect/></svg>").expect("write");
        fs::write(page.join("ink-picture.svg"), "<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M0 0\"/></svg>").expect("write");
        fs::write(page.join("notes.txt"), "words").expect("write");

        assert_eq!(ink_files(&page), vec!["ink-2.svg".to_string(), "ink.svg".to_string()], "named in order, and only ours");
    }

    /// Issue #126: an ordinary SVG with a character across byte 4096 is read as a picture.
    /// The head the scan reads is cut at 4096 bytes, which split the character, and looking
    /// for the namespace in it panicked while the page was being opened.
    #[test]
    fn a_character_across_the_head_of_an_svg_does_not_stop_the_page_opening() {
        let t = crate::testing::TempDir::new("ink-files-unicode");
        let s = crate::settings::Settings::at(t.path().join("s.toml"));
        let nb = crate::ops::create_notebook(&t.path().join("nb"), "NB", None, &s).expect("nb");
        let page = crate::ops::create_node(&nb, "P", nocturne_model::NodeKind::Page, None, &s).expect("page");
        let mut svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><!--".to_string();
        svg.push_str(&"a".repeat(4095 - svg.len()));
        svg.push_str("\u{e9}--><rect width=\"1\" height=\"1\"/></svg>");
        assert!(!svg.is_char_boundary(4096), "the character crosses byte 4096");
        fs::write(page.join("ordinary.svg"), &svg).expect("write");

        assert!(ink_files(&page).is_empty(), "an ordinary picture, not ink");
        assert!(load_page(&page).is_ok());
    }

    use super::*;
    use crate::ops;
    use crate::settings::Settings;
    use crate::testing::TempDir;
    use nocturne_model::NodeKind;

    fn setup(label: &str, format: PageFormat) -> (TempDir, std::path::PathBuf) {
        let t = TempDir::new(label);
        let s = Settings::at(t.path().join("s.toml"));
        let nb = ops::create_notebook(&t.path().join("nb"), "NB", None, &s).expect("nb");
        let page = ops::create_node(&nb, "Page", NodeKind::Page, Some(format), &s).expect("page");
        (t, page)
    }

    #[test]
    fn sync_cannot_overwrite_a_save_that_completed_while_waiting_for_the_writer() {
        for format in PageFormat::ALL {
            let (_temp, page) = setup("late-save", format);
            let path = page.join(format.file_name());
            let expected = fs::read_to_string(&path).expect("initial page");
            save_body(&page, "Saved locally").expect("newer save");
            let local = fs::read_to_string(&path).expect("saved page");
            let result = write_synced_text(&path, &expected, || {
                if fs::read_to_string(&path).expect("current page") == expected { Ok(()) } else { Err(StoreError::invalid("newer save")) }
            });
            assert!(matches!(result, Err(StoreError::Invalid(reason)) if reason == "newer save"));
            assert_eq!(fs::read_to_string(&path).expect("saved page"), local);
        }
    }

    #[test]
    fn appearance_updates_fields_together_and_preserves_other_page_data() {
        for format in PageFormat::ALL {
            let (_temp, dir) = setup("appearance-update", format);
            save_body(&dir, "Existing note contents").expect("save body");
            set_canvas_layout(&dir, CanvasLayout::Square).expect("set layout");
            let result = update_appearance(&dir, Some(Some("dots")), Some(Some("#02F0AB")), Some(Some("gray"))).expect("update");
            assert_eq!(result, (Some("dots".into()), Some("#02F0AB".into()), Some("gray".into())));
            assert_eq!(appearance(&dir).expect("appearance"), (Some("dots".into()), Some("#02F0AB".into())));
            assert_eq!(rule_colour(&dir).expect("rules").as_deref(), Some("gray"));
            if format == PageFormat::Cmgfm {
                assert!(head_text(&dir).expect("head").contains("page-color: \"#02F0AB\""));
            }
            update_appearance(&dir, None, Some(None), None).expect("clear colour");
            assert_eq!(appearance(&dir).expect("appearance"), (Some("dots".into()), None));
            assert_eq!(rule_colour(&dir).expect("rules").as_deref(), Some("gray"));
            assert_eq!(canvas_layout(&dir).expect("layout"), CanvasLayout::Square);
            assert_eq!(load_page(&dir).expect("body").body, "Existing note contents");
        }
    }

    #[test]
    fn paper_metadata_requires_a_head_and_never_changes_body_text() {
        for (format, source) in [
            (PageFormat::Cmgfm, "\u{feff}# Plain page\n"),
            (PageFormat::Cmgfm, "\u{feff}---\ntitle: unclosed\n"),
            (PageFormat::Html, "<html><body><header>no head</header></body></html>"),
        ] {
            let (_temp, dir) = setup("missing-paper-head", format);
            let (_, file) = page_file(&dir).expect("page file");
            fs::write(&file, source).expect("fixture");
            assert!(update_appearance(&dir, Some(Some("dots")), None, None).is_err());
            assert!(set_canvas_layout(&dir, CanvasLayout::Portrait).is_err());
            assert_eq!(fs::read_to_string(&file).expect("unchanged"), source);
        }
        let (_temp, dir) = setup("paper-bom", PageFormat::Cmgfm);
        let (_, file) = page_file(&dir).expect("page file");
        fs::write(&file, "\u{feff}---\ntitle: Example\n---\nbody\n").expect("fixture");
        update_appearance(&dir, Some(Some("dots")), None, None).expect("appearance");
        set_canvas_layout(&dir, CanvasLayout::Square).expect("layout");
        assert!(fs::read_to_string(&file).expect("read").starts_with("\u{feff}---\n"));

        let (_temp, dir) = setup("paper-body-marker", PageFormat::Html);
        let (_, file) = page_file(&dir).expect("page file");
        let body = "<body><meta name=\"nocturne:paper\" content=\"keep\"><meta name=\"nocturne:canvas-layout\" content=\"keep\"></body>";
        fs::write(&file, format!("<html><head></head>{body}</html>")).expect("fixture");
        update_appearance(&dir, Some(Some("dots")), None, None).expect("appearance");
        set_canvas_layout(&dir, CanvasLayout::Square).expect("layout");
        assert!(fs::read_to_string(&file).expect("read").contains(body));
        update_appearance(&dir, Some(None), None, None).expect("clear paper");
        set_canvas_layout(&dir, CanvasLayout::Infinite).expect("clear layout");
        assert_eq!(appearance(&dir).expect("appearance").0, None);
        assert_eq!(canvas_layout(&dir).expect("layout"), CanvasLayout::Infinite);
        assert!(fs::read_to_string(&file).expect("read").contains(body));
    }

    #[test]
    fn canvas_layout_survives_body_edits_in_both_page_formats() {
        for format in PageFormat::ALL {
            let (_temp, dir) = setup("canvas-layout", format);
            assert_eq!(canvas_layout(&dir).expect("legacy default"), CanvasLayout::Infinite);
            for layout in CanvasLayout::ALL.into_iter().chain([CanvasLayout::Infinite]) {
                set_canvas_layout(&dir, layout).expect("set layout");
                save_body(&dir, "Existing note contents").expect("write body");
                assert_eq!(load_page(&dir).expect("load").body, "Existing note contents");
                assert_eq!(canvas_layout(&dir).expect("read layout"), layout);
                assert_eq!(head_text(&dir).expect("read source").contains(CANVAS_KEY), layout != CanvasLayout::Infinite);
            }
        }
    }

    #[test]
    fn saving_a_page_preserves_other_files_with_the_same_stem() {
        for format in PageFormat::ALL {
            let (_t, page) = setup("page-save-sibling", format);
            let sibling = page.join("index.tmp-write");
            fs::write(&sibling, "a separate file").expect("write sibling");

            save_body(&page, "new text").expect("save page");

            assert_eq!(fs::read_to_string(sibling).expect("read sibling"), "a separate file");
            assert_eq!(load_page(&page).expect("load page").body, "new text");
        }
    }

    #[cfg(unix)]
    #[test]
    fn saving_a_page_preserves_its_file_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let (_t, page) = setup("page-save-permissions", PageFormat::Html);
        let (_, file) = page_file(&page).expect("page file");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).expect("read-only mode");

        save_body(&page, "new text").expect("save page");

        assert_eq!(fs::metadata(file).expect("metadata").permissions().mode() & 0o777, 0o400);
        assert_eq!(load_page(&page).expect("load page").body, "new text");
        let saved = versions(&page).expect("versions");
        let snapshot = version_dir(&page).join(&saved[0].id).join(PageFormat::Html.file_name());
        assert_eq!(fs::metadata(snapshot).expect("snapshot metadata").permissions().mode() & 0o777, 0o400);
    }

    #[test]
    fn html_round_trip_keeps_the_head() {
        let (_t, page) = setup("page1", PageFormat::Html);
        let loaded = load_page(&page).expect("load");
        assert_eq!((loaded.format, loaded.title.as_str()), (PageFormat::Html, "Page"));
        // A new page's body is its date stamp; the title is in the head.
        assert!(!loaded.body.contains("<h1>") && loaded.body.contains("page-date"), "{}", loaded.body);
        save_body(&page, "<h1>Page</h1><p>Hello</p>").expect("save");
        let again = load_page(&page).expect("load");
        assert_eq!(again.body, "<h1>Page</h1><p>Hello</p>");
        let raw = fs::read_to_string(page.join("index.html")).expect("raw");
        assert!(raw.contains("<title>Page</title>") && raw.contains("name=\"nocturne:id\""));
        assert!(raw.contains("name=\"nocturne:updated\""));
    }

    #[test]
    fn markdown_round_trip_keeps_the_front_matter() {
        let (_t, page) = setup("page2", PageFormat::Cmgfm);
        let before = fs::read_to_string(page.join("index.md")).expect("raw");
        save_body(&page, "# Page\n\n- [ ] one\n").expect("save");
        let after = fs::read_to_string(page.join("index.md")).expect("raw");
        let (front_before, _) = frontmatter::split_front(&before);
        let (front_after, _) = frontmatter::split_front(&after);
        assert_eq!(frontmatter::value(&front_before, "id"), frontmatter::value(&front_after, "id"), "id is stable");
        assert_eq!(frontmatter::value(&front_before, "created"), frontmatter::value(&front_after, "created"));
        assert_eq!(load_page(&page).expect("load").body, "# Page\n\n- [ ] one\n");
    }

    /// Hidden borders are part of the line the page keeps for its tables, so they are kept
    /// for one table, in both formats, and the words of the page are not touched (issue #161).
    #[test]
    fn hidden_table_borders_survive_a_save_and_a_reopen() {
        for format in [PageFormat::Cmgfm, PageFormat::Html] {
            let (_t, dir) = setup("table-borders", format);
            assert!(table_columns(&dir).expect("read").is_empty(), "{format:?}: a new page has every table's borders");

            let body = match format {
                PageFormat::Html => {
                    "<table><tr><th>A</th></tr><tr><td>one</td></tr></table><p>Between</p><table><tr><th>C</th></tr><tr><td>two</td></tr></table>"
                }
                PageFormat::Cmgfm => "| A |\n|---|\n| one |\n\nBetween\n\n| C |\n|---|\n| two |\n",
            };
            save_body(&dir, body).expect("save");
            let mut layout = table_columns(&dir).expect("read");
            assert!(layout.set_borders(0, true));
            set_table_columns(&dir, &layout).expect("write");

            let back = table_columns(&dir).expect("read");
            assert!(back.borders_hidden(0), "{format:?}: the first table has none");
            assert!(!back.borders_hidden(2), "{format:?}: the second table keeps its own");
            assert_eq!(back, layout, "{format:?}");
            assert_eq!(load_page(&dir).expect("load").body, body, "{format:?}: the body is the same text");

            // An edit of the words elsewhere does not lose it, and showing them again takes
            // the line out.
            save_body(&dir, body).expect("save");
            assert!(table_columns(&dir).expect("read").borders_hidden(0), "{format:?}: an edit does not lose it");
            let mut shown = back;
            assert!(shown.set_borders(0, false));
            set_table_columns(&dir, &shown).expect("write");
            assert!(table_columns(&dir).expect("read").is_empty(), "{format:?}");
        }
    }

    /// A cell's alignment is part of the same line, so it is kept the same way in both formats,
    /// beside widths and hidden borders, and the words of the page are not touched (issue #170).
    #[test]
    fn aligned_table_cells_survive_a_save_and_a_reopen() {
        use nocturne_model::tablecols::Align;
        for format in [PageFormat::Cmgfm, PageFormat::Html] {
            let (_t, dir) = setup("table-align", format);
            let body = match format {
                PageFormat::Html => "<table><tr><th>A</th><th>B</th></tr><tr><td>one</td><td>1</td></tr></table>",
                PageFormat::Cmgfm => "| A | B |\n|---|---|\n| one | 1 |\n",
            };
            save_body(&dir, body).expect("save");
            let mut layout = table_columns(&dir).expect("read");
            layout.set(0, 0, 200.0, &[160.0, 160.0]);
            assert!(layout.set_borders(0, true));
            assert!(layout.set_align(0, &[(0, 1), (1, 1)], Some(Align::Right)));
            assert!(layout.set_align(0, &[(1, 0)], Some(Align::Center)));
            set_table_columns(&dir, &layout).expect("write");

            let back = table_columns(&dir).expect("read");
            assert_eq!(back, layout, "{format:?}");
            assert_eq!(back.align(0, (1, 1)), Some(Align::Right), "{format:?}");
            assert_eq!(back.align(0, (1, 0)), Some(Align::Center), "{format:?}");
            assert_eq!(back.of(0), Some([200.0, 160.0].as_slice()), "{format:?}: the widths are kept beside it");
            assert!(back.borders_hidden(0), "{format:?}");
            assert_eq!(load_page(&dir).expect("load").body, body, "{format:?}: the body is the same text");
            save_body(&dir, body).expect("save");
            assert_eq!(table_columns(&dir).expect("read"), layout, "{format:?}: an edit of the words does not lose it");
        }
    }

    /// A justified paragraph is a line in the page's head, and the words of the page are
    /// not touched by it: a page saved and reopened comes back with the same body and the
    /// same paragraphs justified, in both formats.
    #[test]
    fn a_justified_paragraph_survives_a_save_and_a_reopen() {
        for format in [PageFormat::Cmgfm, PageFormat::Html] {
            let (_t, dir) = setup("justified", format);
            assert!(justified(&dir).expect("read").is_empty(), "{format:?}: a new page has nothing justified");

            let body = match format {
                PageFormat::Html => "<p>One</p><p>Two</p><p>Three</p>",
                PageFormat::Cmgfm => "One\n\nTwo\n\nThree\n",
            };
            save_body(&dir, body).expect("save");
            let mut marked = justify::Justified::default();
            marked.set(1, Some(justify::Strength::High));
            set_justified(&dir, &marked).expect("write");

            assert_eq!(justified(&dir).expect("read"), marked, "{format:?}");
            assert_eq!(justified(&dir).expect("read").strength_of(1), Some(justify::Strength::High), "{format:?}: and the strength with it");
            // The words are untouched: no tatweel, no marker, nothing but what was typed.
            assert_eq!(load_page(&dir).expect("load").body, body, "{format:?}: the body is the same text");

            // Saving the body again keeps the line, because justification is metadata.
            save_body(&dir, body).expect("save");
            assert_eq!(justified(&dir).expect("read"), marked, "{format:?}: an edit elsewhere does not lose it");

            // And taking the mark off takes the line out again.
            marked.set(1, None);
            set_justified(&dir, &marked).expect("write");
            assert!(justified(&dir).expect("read").is_empty(), "{format:?}");
            let raw = fs::read_to_string(page_file(&dir).expect("page").1).expect("raw");
            if format == PageFormat::Cmgfm {
                assert!(!raw.contains("justify:"), "the line is gone, not left empty: {raw}");
            }
        }
    }

    #[test]
    fn saving_a_body_with_boxes_in_it_drops_the_older_line_and_a_plain_one_keeps_it() {
        for format in [PageFormat::Cmgfm, PageFormat::Html] {
            let (_t, dir) = setup("older-boxes", format);
            let file = page_file(&dir).expect("page").1;
            let text = fs::read_to_string(&file).expect("read");
            // An older page: the boxes on a line in the front matter or the head.
            let older = match format {
                PageFormat::Html => html::set_meta(&text, BOXES_META, "0,0,300,1"),
                PageFormat::Cmgfm => text.replacen("\ntitle:", "\ncontainers: 0,0,300,1\ntitle:", 1),
            };
            fs::write(&file, &older).expect("write");
            assert_eq!(containers(&dir).expect("read").len(), 1, "{format:?}: the older line is read");

            // A plain body does not touch it.
            save_body(&dir, "one\n").expect("save plain");
            let kept = fs::read_to_string(&file).expect("read");
            assert!(kept.contains("0,0,300,1"), "{format:?}: a plain save leaves the older line alone:\n{kept}");

            // A body with its boxes in it replaces it.
            let body =
                nocturne_formats::boxes::write(format, &nocturne_formats::markdown::parse("one\n"), Some(&[Container::new(10.0, 10.0, 300.0, 1)]));
            save_body(&dir, &body).expect("save boxed");
            let now = fs::read_to_string(&file).expect("read");
            assert!(!now.contains("0,0,300,1"), "{format:?}: the older line is gone:\n{now}");
            assert_eq!(
                containers(&dir).expect("read"),
                vec![Container::new(10.0, 10.0, 300.0, 1)],
                "{format:?}: the boxes in the text are what is read"
            );
        }
    }

    #[test]
    fn saving_twice_is_stable() {
        let (_t, page) = setup("page3", PageFormat::Cmgfm);
        save_body(&page, "text\n").expect("save");
        let first = fs::read_to_string(page.join("index.md")).expect("raw");
        save_body(&page, "text\n").expect("save");
        let second = fs::read_to_string(page.join("index.md")).expect("raw");
        let strip = |s: &str| s.lines().filter(|l| !l.starts_with("updated:")).collect::<Vec<_>>().join("\n");
        assert_eq!(strip(&first), strip(&second));
    }

    #[test]
    fn no_temp_file_is_left_behind() {
        let (_t, page) = setup("page4", PageFormat::Html);
        save_body(&page, "<p>x</p>").expect("save");
        let names: Vec<String> =
            fs::read_dir(&page).expect("dir").filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| !n.contains("tmp-write")), "{names:?}");
    }

    #[test]
    fn a_folder_that_is_not_a_page_is_an_error() {
        let t = TempDir::new("page5");
        assert!(matches!(load_page(t.path()), Err(StoreError::NotFound(_))));
        assert!(matches!(save_body(t.path(), "x"), Err(StoreError::NotFound(_))));
    }

    #[test]
    fn unusual_text_survives() {
        let (_t, page) = setup("page6", PageFormat::Cmgfm);
        let body = "caf\u{e9} \u{1F600}\r\nline two\n\n    indented\n--- not front matter\n";
        save_body(&page, body).expect("save");
        assert_eq!(load_page(&page).expect("load").body, body);
    }

    #[test]
    fn overflowing_container_block_counts_are_rejected_without_panicking() {
        let (_t, page) = setup("page-container-overflow", PageFormat::Cmgfm);
        save_body(&page, "hello\n").expect("save");
        let overflowing = [Container::new(0.0, 0.0, 300.0, usize::MAX), Container::new(320.0, 0.0, 300.0, 1)];
        let err = set_containers(&page, &overflowing).expect_err("overflowing counts must fail");
        assert!(matches!(err, StoreError::Invalid(_)), "unexpected error: {err:?}");
    }
}
