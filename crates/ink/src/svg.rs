//! A drawing as a file, and back again.
//!
//! What is written is ordinary SVG: one filled path per stroke, holding the outline of the
//! ribbon, because SVG has no variable-width stroke of its own and every editor fakes it
//! the same way. Any browser opens the file and draws the handwriting correctly.
//!
//! [`Flavour::Editable`], which is what a page saves, puts the pen's own readings on each
//! path as well, in our namespace (`nc:dabs`). Other programs ignore an attribute in a
//! namespace they do not know, so the file stays ordinary SVG; we read the readings back
//! and have the stroke exactly as it was drawn, which is what makes it possible to erase
//! part of it later, or change its weight, or redraw it at another size. [`Flavour::Plain`]
//! leaves them out, for a drawing that is going somewhere else.
//!
//! Reading is deliberately small and forgiving: it looks for `<path>` elements and reads
//! the attributes it put there. A file it cannot make sense of gives an error, never a
//! panic, and a file with some good strokes and some bad gives the good ones.

use crate::{Dab, Drawing, MAX_STROKES, PressureCurve, Rgb, Stroke, Tool, shape};
use std::fmt::Write;

/// Our namespace for the readings kept beside the drawn outline.
pub const NS: &str = "https://nocturne.org/ns/ink";

/// Limit for SVG files without Nocturne's editable ink marker. Editable
/// drawings are bounded by stroke and sample counts instead: their visible
/// SVG outlines can legitimately exceed this many bytes.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Which of the two a file is written as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flavour {
    /// The outlines, and the pen's readings beside them. What a page saves.
    #[default]
    Editable,
    /// The outlines alone: a picture, for sending somewhere else.
    Plain,
}

/// What went wrong reading a drawing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InkError {
    /// The file is larger than [`MAX_BYTES`].
    TooBig(usize),
    /// There is no `<svg` in it at all.
    NotSvg,
}

impl std::fmt::Display for InkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InkError::TooBig(n) => write!(f, "this drawing is {n} bytes, larger than a drawing may be"),
            InkError::NotSvg => write!(f, "this is not an SVG drawing"),
        }
    }
}

impl std::error::Error for InkError {}

/// A number as short as it can be written without anyone seeing the difference: two
/// decimals on the page is a fortieth of a point, far below a pixel.
fn num(v: f32) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    let mut s = format!("{:.2}", v);
    while s.contains('.') && (s.ends_with('0') || s.ends_with('.')) {
        s.pop();
    }
    if s.is_empty() || s == "-0" { "0".to_string() } else { s }
}

/// Whether this SVG is one of ours: an ink file, not an ordinary picture.
///
/// The namespace says so, not the name. A picture someone dropped into the page's folder
/// and called `ink.svg` is still a picture, and the plain copy written by Save Picture -
/// the same strokes without the pen's readings - is not an ink file either, which is what
/// keeps it from being adopted back as one.
///
/// Only the opening tag is read, so this can be asked of a large file cheaply. The first
/// 4096 bytes are cut at a character's edge: a character across that byte panicked the slice
/// and took down the page that held the file (issue #126).
pub fn is_ink(text: &str) -> bool {
    let head = &text[..text.floor_char_boundary(4096)];
    match find_tag(head, "<svg") {
        Some(open) => open.contains(NS),
        None => false,
    }
}

/// True when `svg` contains at least one visible path outline (`d="..."`).
///
/// Very large clipboard copies from [`write_selection`] omit path outlines past
/// [`CLIPBOARD_OUTLINE_BUDGET`] while keeping `nc:dabs` for Nocturne paste. Platform clipboard
/// writers use this check so SVG-preferring external apps do not receive a blank `image/svg+xml`
/// or `public.svg-image` item and instead fall back to the rendered PNG.
pub fn has_visible_outlines(svg: &str) -> bool {
    svg.contains(" d=\"")
}

/// Tolerance (in page points) used to simplify SVG stroke ribbon edges.
/// 0.08 pt is far below one display pixel while removing redundant collinear samples.
const OUTLINE_SIMPLIFY_TOL: f32 = 0.08;

/// Soft size budget (in bytes) for clipboard SVG outlines. Above this size, clipboard copies
/// omit visible path outlines and keep only `nc:dabs` so large selections stay small and fast;
/// other apps still receive the rasterized PNG/image format on the clipboard.
const CLIPBOARD_OUTLINE_BUDGET: usize = 256 * 1024;

/// A number rounded to one decimal place for compact relative clipboard outlines.
fn num1(v: f32) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    let mut s = format!("{:.1}", v);
    while s.contains('.') && (s.ends_with('0') || s.ends_with('.')) {
        s.pop();
    }
    if s.is_empty() || s == "-0" { "0".to_string() } else { s }
}

/// Optional editing metadata travels on the path through saves, sync and
/// clipboard transfers. Plain SVG exports contain only the visual result.
fn editing_attributes(out: &mut String, stroke: &Stroke) {
    if stroke.group != 0 {
        out.push_str(&format!(r#" nc:group="{}""#, stroke.group));
    }
    if stroke.locked {
        out.push_str(r#" nc:locked="1""#);
    }
}

/// The drawing as SVG.
pub fn write(drawing: &Drawing, flavour: Flavour) -> String {
    let mut out = String::with_capacity(1024);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<svg xmlns=\"http://www.w3.org/2000/svg\"");
    if flavour == Flavour::Editable {
        out.push_str(&format!(" xmlns:nc=\"{NS}\""));
    }
    out.push_str(&format!(
        " width=\"{w}\" height=\"{h}\" viewBox=\"{x} {y} {w} {h}\">\n",
        x = num(drawing.view_x),
        y = num(drawing.view_y),
        w = num(drawing.width),
        h = num(drawing.height)
    ));
    out.push_str("  <title>Ink</title>\n");
    if drawing.strokes.iter().any(|stroke| stroke.tool == Tool::Pencil) {
        pencil_grain(&mut out, drawing);
    }
    for stroke in &drawing.strokes {
        let ring = shape::outline_simplified(stroke, OUTLINE_SIMPLIFY_TOL);
        if ring.is_empty() {
            continue;
        }
        let mut d = String::with_capacity(ring.len() * 12);
        for (i, (x, y)) in ring.iter().enumerate() {
            d.push_str(if i == 0 { "M" } else { "L" });
            d.push_str(&num(*x));
            d.push(' ');
            d.push_str(&num(*y));
            d.push(' ');
        }
        d.push('Z');
        out.push_str("  <path");
        if flavour == Flavour::Editable {
            editing_attributes(&mut out, stroke);
            out.push_str(&format!(" nc:tool=\"{}\" nc:width=\"{}\"", stroke.tool.id(), num(stroke.width)));
            if (stroke.gain - 1.0).abs() > 0.001 {
                out.push_str(&format!(" nc:gain=\"{}\"", num(stroke.gain)));
            }
            if stroke.opacity < 1.0 {
                out.push_str(&format!(" nc:opacity=\"{}\"", num(stroke.opacity)));
            }
            if stroke.curve != PressureCurve::Linear {
                out.push_str(&format!(" nc:curve=\"{}\"", stroke.curve.write()));
            }
            out.push_str(&format!(" nc:dabs=\"{}\"", dabs_text(&stroke.dabs)));
        }
        out.push_str(&format!(" fill=\"{}\"", stroke.colour.hex()));
        if stroke.tool == Tool::Pencil {
            out.push_str(" mask=\"url(#nc-pencil-grain)\"");
        }
        let opacity = stroke.tool.opacity() * stroke.opacity;
        if opacity < 1.0 {
            out.push_str(&format!(" fill-opacity=\"{}\"", num(opacity)));
        }
        out.push_str(&format!(" d=\"{}\"/>\n", d.trim_end()));
    }
    out.push_str("</svg>\n");
    out
}

/// Serializes a lasso/picked ink selection for the clipboard.
///
/// Unlike page `ink.svg` files (which stay anchored at the page origin), a copied selection's
/// `viewBox`, `width`, and `height` are cropped tightly to the selection's bounds, and the
/// original top-left is recorded in `nc:origin` for future paste-in-place support. Outlines are
/// simplified and encoded with compact relative path steps; when a very large selection would
/// exceed [`CLIPBOARD_OUTLINE_BUDGET`], visible outlines are omitted because [`read`] rebuilds
/// every stroke from `nc:dabs`.
pub fn write_selection(strokes: &[Stroke]) -> String {
    let mut drawing = Drawing::new(1.0, 1.0);
    for stroke in strokes {
        if !drawing.add(stroke.clone()) {
            break;
        }
    }
    if let Some((x0, y0, x1, y1)) = drawing.bounds() {
        drawing.set_view_box(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0));
    }
    let mut out = String::with_capacity(1024);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:nc=\"{NS}\" nc:origin=\"{x},{y}\" width=\"{w}\" height=\"{h}\" viewBox=\"{x} {y} {w} {h}\">\n",
        x = num(drawing.view_x),
        y = num(drawing.view_y),
        w = num(drawing.width),
        h = num(drawing.height),
    ));
    out.push_str("  <title>Ink</title>\n");
    // Pre-estimate whether including simplified outlines stays comfortably under budget.
    let mut outlines: Vec<String> = Vec::new();
    let mut outline_bytes = 0usize;
    let mut include_outlines = true;
    for stroke in &drawing.strokes {
        let ring = shape::outline_simplified(stroke, OUTLINE_SIMPLIFY_TOL);
        if ring.is_empty() {
            outlines.push(String::new());
            continue;
        }
        let d = relative_path_d(&ring);
        outline_bytes += d.len();
        if outline_bytes > CLIPBOARD_OUTLINE_BUDGET {
            include_outlines = false;
            break;
        }
        outlines.push(d);
    }
    if include_outlines && drawing.strokes.iter().any(|stroke| stroke.tool == Tool::Pencil) {
        pencil_grain(&mut out, &drawing);
    }
    for (i, stroke) in drawing.strokes.iter().enumerate() {
        if stroke.is_empty() {
            continue;
        }
        out.push_str("  <path");
        editing_attributes(&mut out, stroke);
        out.push_str(&format!(" nc:tool=\"{}\" nc:width=\"{}\"", stroke.tool.id(), num(stroke.width)));
        if (stroke.gain - 1.0).abs() > 0.001 {
            out.push_str(&format!(" nc:gain=\"{}\"", num(stroke.gain)));
        }
        if stroke.opacity < 1.0 {
            out.push_str(&format!(" nc:opacity=\"{}\"", num(stroke.opacity)));
        }
        if stroke.curve != PressureCurve::Linear {
            out.push_str(&format!(" nc:curve=\"{}\"", stroke.curve.write()));
        }
        out.push_str(&format!(" nc:dabs=\"{}\"", dabs_text(&stroke.dabs)));
        out.push_str(&format!(" fill=\"{}\"", stroke.colour.hex()));
        let opacity = stroke.tool.opacity() * stroke.opacity;
        if opacity < 1.0 {
            out.push_str(&format!(" fill-opacity=\"{}\"", num(opacity)));
        }
        if include_outlines && let Some(d) = outlines.get(i).filter(|d| !d.is_empty()) {
            if stroke.tool == Tool::Pencil {
                out.push_str(" mask=\"url(#nc-pencil-grain)\"");
            }
            out.push_str(&format!(" d=\"{d}\""));
        }
        out.push_str("/>\n");
    }
    out.push_str("</svg>\n");
    out
}

fn relative_path_d(ring: &[(f32, f32)]) -> String {
    let mut d = String::with_capacity(ring.len() * 10);
    let mut prev = (0.0f32, 0.0f32);
    for (i, &(x, y)) in ring.iter().enumerate() {
        let rx = (x * 10.0).round() / 10.0;
        let ry = (y * 10.0).round() / 10.0;
        if i == 0 {
            d.push('M');
            d.push_str(&num1(rx));
            d.push(' ');
            d.push_str(&num1(ry));
            prev = (rx, ry);
        } else {
            let dx = rx - prev.0;
            let dy = ry - prev.1;
            if dx.abs() < 0.05 && dy.abs() < 0.05 {
                continue;
            }
            d.push('l');
            d.push_str(&num1(dx));
            d.push(' ');
            d.push_str(&num1(dy));
            prev = (rx, ry);
        }
    }
    d.push('Z');
    d
}

fn pencil_grain(out: &mut String, drawing: &Drawing) {
    static PATTERN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    out.push_str(PATTERN.get_or_init(|| {
        let cell = shape::PAPER_GRAIN_CELL;
        let tile = f32::from(shape::PAPER_GRAIN_TILE) * cell;
        let mut pattern = format!("  <defs><pattern id=\"nc-paper-grain\" patternUnits=\"userSpaceOnUse\" width=\"{tile}\" height=\"{tile}\">\n");
        for row in 0..shape::PAPER_GRAIN_TILE {
            for col in 0..shape::PAPER_GRAIN_TILE {
                let (x, y) = (f32::from(col) * cell, f32::from(row) * cell);
                let opacity = 0.46 + 0.43 * shape::paper_grain(x + cell * 0.5, y + cell * 0.5);
                let _ = writeln!(
                    pattern,
                    "    <rect x=\"{x:.4}\" y=\"{y:.4}\" width=\"{cell:.4}\" height=\"{cell:.4}\" fill=\"white\" opacity=\"{opacity:.2}\"/>"
                );
            }
        }
        pattern.push_str("  </pattern>\n");
        pattern
    }));
    let region =
        format!("x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"", num(drawing.view_x), num(drawing.view_y), num(drawing.width), num(drawing.height));
    let _ = writeln!(
        out,
        "  <mask id=\"nc-pencil-grain\" maskUnits=\"userSpaceOnUse\" {region}><rect {region} fill=\"url(#nc-paper-grain)\"/></mask></defs>"
    );
}

/// The readings as one attribute: `x,y,p x,y,p ...`.
fn dabs_text(dabs: &[Dab]) -> String {
    let mut out = String::with_capacity(dabs.len() * 12);
    for (i, d) in dabs.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&num(d.x));
        out.push(',');
        out.push_str(&num(d.y));
        out.push(',');
        out.push_str(&num(d.pressure));
    }
    out
}

/// Reads them back.
fn dabs_from(text: &str) -> (Vec<Dab>, bool) {
    let mut readings = text.split_whitespace().filter_map(|piece| {
        let mut parts = piece.split(',');
        let x: f32 = parts.next()?.parse().ok()?;
        let y: f32 = parts.next()?.parse().ok()?;
        let p: f32 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(1.0);
        Some(Dab::new(x, y, p))
    });
    let dabs = readings.by_ref().take(crate::MAX_DABS).collect();
    (dabs, readings.next().is_some())
}

/// Reads a drawing written by [`write`]. Strokes saved without their readings
/// ([`Flavour::Plain`]) cannot be given back as strokes, so they are skipped and the count
/// of them is returned beside the drawing: a caller can then say that the file holds ink it
/// will not be able to edit. Paths omitted or truncated at the limits are also counted, so
/// callers can preserve the original before saving.
pub fn read(text: &str) -> Result<(Drawing, usize), InkError> {
    if text.len() > MAX_BYTES && !is_ink(text) {
        return Err(InkError::TooBig(text.len()));
    }
    let Some(open) = find_tag(text, "<svg") else { return Err(InkError::NotSvg) };
    let dimension =
        |name, default| attr(open, name).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(default);
    let width = dimension("width", 600.0);
    let height = dimension("height", 400.0);
    let view_box = attr(open, "viewBox").as_deref().and_then(parse_view_box).unwrap_or([0.0, 0.0, width, height]);
    let mut drawing = Drawing::new(view_box[2], view_box[3]);
    drawing.set_view_box(view_box[0], view_box[1], view_box[2], view_box[3]);
    let mut flat = 0usize;
    for tag in tags(text, "<path") {
        if drawing.strokes.len() >= MAX_STROKES {
            flat += 1;
            continue;
        }
        let Some(dabs) = attr(tag, "nc:dabs") else {
            flat += 1;
            continue;
        };
        let (dabs, truncated) = dabs_from(&dabs);
        if truncated {
            flat += 1;
        }
        let mut stroke = Stroke {
            tool: attr(tag, "nc:tool").and_then(|v| Tool::parse(&v)).unwrap_or_default(),
            colour: attr(tag, "fill").and_then(|v| Rgb::parse(&v)).unwrap_or(Rgb::BLACK),
            width: attr(tag, "nc:width").and_then(|v| v.trim().parse().ok()).unwrap_or(3.0),
            gain: attr(tag, "nc:gain").and_then(|v| v.trim().parse().ok()).unwrap_or(1.0),
            opacity: attr(tag, "nc:opacity").and_then(|v| v.trim().parse().ok()).unwrap_or(1.0),
            curve: attr(tag, "nc:curve").and_then(|v| PressureCurve::parse(&v)).unwrap_or_default(),
            group: attr(tag, "nc:group").and_then(|v| v.trim().parse().ok()).unwrap_or_default(),
            locked: attr(tag, "nc:locked").is_some_and(|v| matches!(v.trim(), "1" | "true")),
            dabs: dabs.into(),
        }
        .sane();
        if stroke.is_empty() {
            flat += 1;
            continue;
        }
        stroke.dabs.shrink_to_fit();
        drawing.add(stroke);
    }
    Ok((drawing, flat))
}

fn parse_view_box(value: &str) -> Option<[f32; 4]> {
    let values: Vec<f32> =
        value.split(|c: char| c.is_ascii_whitespace() || c == ',').filter(|v| !v.is_empty()).map(str::parse).collect::<Result<_, _>>().ok()?;
    let [x, y, width, height] = values.as_slice() else { return None };
    if ![x, y, width, height].into_iter().all(|v| v.is_finite()) || *width <= 0.0 || *height <= 0.0 {
        return None;
    }
    Some([*x, *y, *width, *height])
}

/// The text of the first tag that begins with `open`, without its angle brackets.
fn find_tag<'a>(text: &'a str, open: &'a str) -> Option<&'a str> {
    tags(text, open).next()
}

/// Every tag beginning with `open`, each without its angle brackets.
fn tags<'a>(text: &'a str, open: &'a str) -> impl Iterator<Item = &'a str> {
    let mut from = 0usize;
    std::iter::from_fn(move || {
        loop {
            let rest = text.get(from..)?;
            let at = rest.find(open)?;
            let start = from + at + open.len();
            // `<pathological` is not `<path`: the name has to end here.
            let next = text.get(start..).and_then(|s| s.chars().next());
            let end = text.get(start..).and_then(|s| s.find('>')).map(|e| start + e);
            from = end.map_or(text.len(), |e| e + 1);
            match (next, end) {
                (Some(c), Some(e)) if c.is_whitespace() || c == '/' || c == '>' => return text.get(start..e),
                (_, Some(_)) => continue,
                _ => return None,
            }
        }
    })
}

/// The value of `name="..."` inside a tag's text, with the five XML entities put back.
fn attr(tag: &str, name: &str) -> Option<String> {
    let mut from = 0usize;
    loop {
        let rest = tag.get(from..)?;
        let at = rest.find(name)?;
        let before = tag.get(..from + at).and_then(|s| s.chars().last());
        let after = tag.get(from + at + name.len()..)?;
        from += at + name.len();
        // The name must stand alone, so `width` does not match inside `nc:width`.
        if before.is_some_and(|c| !c.is_whitespace()) {
            continue;
        }
        let value = after.trim_start();
        let Some(value) = value.strip_prefix('=') else { continue };
        let value = value.trim_start();
        let quote = value.chars().next()?;
        if quote != '"' && quote != '\'' {
            continue;
        }
        let value = value.get(1..)?;
        let end = value.find(quote)?;
        return Some(unescape(value.get(..end)?));
    }
}

fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    #[test]
    fn pencil_svg_has_a_shared_grain_mask_without_extra_editable_strokes() {
        use super::*;
        let mut drawing = Drawing::new(400.0, 400.0);
        let mut pencil = Stroke::new(Tool::Pencil, Rgb::BLACK, 6.0);
        pencil.add(Dab::new(-10.0, 20.0, 0.8));
        pencil.add(Dab::new(30.0, 40.0, 0.7));
        drawing.add(pencil);
        let xml = write(&drawing, Flavour::Editable);
        assert!(xml.contains("mask=\"url(#nc-pencil-grain)\""));
        assert_eq!(xml.matches("<pattern ").count(), 1);
        assert_eq!(read(&xml).expect("editable pencil"), (drawing.clone(), 0));
        assert!(write(&drawing, Flavour::Plain).contains("mask=\"url(#nc-pencil-grain)\""));
    }

    #[test]
    fn an_editable_drawing_survives_an_outline_above_the_generic_svg_limit() {
        use super::*;
        let mut xml = format!("<svg xmlns:nc=\"{NS}\"><path nc:dabs=\"10,20,0.7\" d=\"");
        xml.push_str(&"M0 0 ".repeat(MAX_BYTES / 5 + 1));
        xml.push_str("\"/></svg>");
        let (drawing, flat) = read(&xml).expect("large editable drawing");
        assert_eq!(flat, 0);
        assert_eq!(drawing.strokes[0].dabs[0], Dab::new(10.0, 20.0, 0.7));
    }
    #[test]
    fn invalid_svg_dimensions_use_a_finite_fallback() {
        for invalid in ["inf", "NaN", "-10", "0"] {
            let (drawing, _) = super::read(&format!(r#"<svg width="{invalid}" height="50"></svg>"#)).expect("SVG drawing");
            assert_eq!((drawing.width, drawing.height), (600.0, 50.0), "width {invalid}");
        }
        let (drawing, _) = super::read(r#"<svg width="250" height="inf" viewBox="10 20 300 200"></svg>"#).expect("SVG drawing with view box");
        assert_eq!((drawing.view_x, drawing.view_y, drawing.width, drawing.height), (10.0, 20.0, 300.0, 200.0));
    }

    #[test]
    fn an_ink_file_is_known_by_its_namespace_not_its_name() {
        let drawing = {
            let mut d = super::Drawing::new(100.0, 100.0);
            let mut stroke = crate::Stroke::new(crate::Tool::Pen, crate::Rgb::BLACK, 3.0);
            stroke.add(crate::Dab { x: 1.0, y: 1.0, pressure: 0.5 });
            stroke.add(crate::Dab { x: 9.0, y: 9.0, pressure: 0.5 });
            d.add(stroke);
            d
        };
        assert!(super::is_ink(&super::write(&drawing, super::Flavour::Editable)), "ours");
        assert!(!super::is_ink(&super::write(&drawing, super::Flavour::Plain)), "the plain copy is a picture, not ink");
        assert!(!super::is_ink("<svg xmlns=\"http://www.w3.org/2000/svg\"><rect/></svg>"), "someone else's picture");
        assert!(!super::is_ink("not svg at all"));
    }

    /// Issue #126: a character across byte 4096 does not panic the look at the head, whether
    /// the text is whole or a head read lossily, which can end in a replacement character.
    #[test]
    fn a_character_across_byte_4096_is_not_split() {
        let mut svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><!--".to_string();
        svg.push_str(&"a".repeat(4095 - svg.len()));
        svg.push_str("\u{e9}--><rect width=\"1\" height=\"1\"/></svg>");
        assert!(!svg.is_char_boundary(4096));
        assert!(!super::is_ink(&svg));
        let lossy = String::from_utf8_lossy(&svg.as_bytes()[..4096]).into_owned();
        assert!(lossy.ends_with('\u{fffd}') && !lossy.is_char_boundary(4096));
        assert!(!super::is_ink(&lossy));
        let ours = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:nc=\"{}\">{}\u{e9}", super::NS, "a".repeat(4096));
        assert!(super::is_ink(&ours), "ink is still known with long text after its tag");
    }

    use super::*;

    fn sample() -> Drawing {
        let mut d = Drawing::new(300.0, 200.0);
        let mut pen = Stroke::new(Tool::Pen, Rgb(0x20, 0x20, 0x20), 4.0);
        for (x, p) in [(10.0, 0.2), (40.0, 0.6), (70.0, 1.0), (100.0, 0.4)] {
            pen.dabs.push(Dab::new(x, 50.0, p));
        }
        d.add(pen);
        let mut marker = Stroke::with_gain(Tool::Highlighter, Rgb(0xff, 0xe0, 0x30), 14.0, 1.8);
        marker.dabs.push(Dab::new(10.0, 120.0, 1.0));
        marker.dabs.push(Dab::new(180.0, 120.0, 1.0));
        d.add(marker);
        d
    }

    #[test]
    fn a_drawing_written_and_read_is_the_same_drawing() {
        let before = sample();
        let text = write(&before, Flavour::Editable);
        let (after, flat) = read(&text).expect("read it back");
        assert_eq!(flat, 0, "nothing was lost");
        assert_eq!(after.width, before.width);
        assert_eq!(after.height, before.height);
        assert_eq!(after.strokes.len(), before.strokes.len());
        for (a, b) in after.strokes.iter().zip(&before.strokes) {
            assert_eq!(a.tool, b.tool);
            assert!((a.gain - b.gain).abs() < 0.01, "the pen's setting came back too");
            assert_eq!(a.colour, b.colour);
            assert_eq!(a.width, b.width);
            assert_eq!(a.dabs.len(), b.dabs.len());
            for (x, y) in a.dabs.iter().zip(&b.dabs) {
                assert!((x.x - y.x).abs() < 0.01 && (x.y - y.y).abs() < 0.01 && (x.pressure - y.pressure).abs() < 0.01, "{x:?} is {y:?}");
            }
        }
        // Writing it again gives the same file, so saving an unchanged page changes nothing.
        assert_eq!(write(&after, Flavour::Editable), text);
    }

    #[test]
    fn an_unbounded_stroke_expands_and_round_trips_the_svg_view_box() {
        let mut drawing = Drawing::new(820.0, 1100.0);
        let mut stroke = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        stroke.add(Dab::new(-40.0, -60.0, 1.0));
        stroke.add(Dab::new(900.0, 1200.0, 1.0));
        drawing.add(stroke);

        let text = write(&drawing, Flavour::Editable);
        assert!(text.contains("viewBox=\"-42 -62 944 1264\""), "the SVG encloses the whole stroke: {text}");
        let (after, flat) = read(&text).expect("read the expanded drawing");
        assert_eq!(flat, 0);
        assert_eq!((after.view_x, after.view_y, after.width, after.height), (-42.0, -62.0, 944.0, 1264.0));
        assert_eq!(after.strokes, drawing.strokes);
        assert_eq!(write(&after, Flavour::Editable), text, "re-saving does not move or grow the view box");
    }

    #[test]
    fn the_file_is_ordinary_svg_that_anything_can_draw() {
        let text = write(&sample(), Flavour::Editable);
        assert!(text.starts_with("<?xml"), "it says what it is");
        assert!(text.contains("xmlns=\"http://www.w3.org/2000/svg\""), "in the SVG namespace");
        assert!(text.contains("<path"), "with the strokes as paths");
        assert!(text.contains("fill=\"#202020\""), "filled, because SVG has no variable-width stroke");
        assert!(text.contains("fill-opacity"), "and the highlighter is see-through");
        assert!(text.ends_with("</svg>\n"));
        // Every number in a path is a number.
        for piece in text.split("d=\"").skip(1).filter_map(|s| s.split('"').next()) {
            for word in piece.split_whitespace() {
                let word = word.trim_start_matches(['M', 'L']).trim_end_matches('Z');
                assert!(word.is_empty() || word.parse::<f32>().is_ok(), "{word:?} in {piece:?}");
            }
        }
    }

    /// Issue #217: what a saved file paints at the ends of a wide stroke is a whole round
    /// lobe, in both flavours and for the pen and the highlighter alike, and the Editable
    /// file still carries the readings exactly as they were taken.
    #[test]
    fn a_saved_stroke_keeps_whole_round_ends() {
        for tool in [Tool::Pen, Tool::Highlighter] {
            let mut d = Drawing::new(200.0, 80.0);
            let mut s = Stroke::new(tool, Rgb::BLACK, 40.0);
            s.dabs.push(Dab::new(40.0, 40.0, 1.0));
            s.dabs.push(Dab::new(160.0, 40.0, 1.0));
            d.add(s);
            for flavour in [Flavour::Plain, Flavour::Editable] {
                let text = write(&d, flavour);
                let path = tags(&text, "<path").next().expect("one path");
                let ring: Vec<(f32, f32)> = attr(path, "d")
                    .expect("the path has its outline")
                    .split(['M', 'L', 'Z'])
                    .filter_map(|p| {
                        let mut xy = p.split_whitespace().map(str::parse::<f32>);
                        Some((xy.next()?.ok()?, xy.next()?.ok()?))
                    })
                    .collect();
                for (x, y) in [(26.0, 30.0), (26.0, 50.0), (174.0, 30.0), (174.0, 50.0)] {
                    assert!(crate::shape::encloses(&ring, x, y), "{tool:?} {flavour:?}: ({x}, {y}) is painted");
                }
                for (x, y) in [(15.0, 40.0), (185.0, 40.0)] {
                    assert!(!crate::shape::encloses(&ring, x, y), "{tool:?} {flavour:?}: ({x}, {y}) is not");
                }
            }
            let (back, _) = read(&write(&d, Flavour::Editable)).expect("read");
            assert_eq!(back.strokes, d.strokes, "{tool:?}: the readings come back untouched");
        }
    }

    #[test]
    fn the_plain_flavour_keeps_the_picture_and_drops_the_readings() {
        let plain = write(&sample(), Flavour::Plain);
        assert!(!plain.contains("nc:"), "no readings, and no namespace for them:\n{plain}");
        assert!(plain.contains("<path"), "but the drawing is all there");
        assert_eq!(plain.matches("<path").count(), 2, "both strokes");

        // It is still readable, and says honestly that its strokes cannot be edited.
        let (drawing, flat) = read(&plain).expect("read");
        assert!(drawing.is_empty(), "there are no strokes to give back");
        assert_eq!(flat, 2, "and it says how many were only a picture");
    }

    #[test]
    fn reading_junk_gives_an_error_or_nothing_but_never_a_panic() {
        assert_eq!(read("not a drawing"), Err(InkError::NotSvg));
        assert_eq!(read(&"x".repeat(MAX_BYTES + 1)), Err(InkError::TooBig(MAX_BYTES + 1)));

        for junk in [
            "<svg>",
            "<svg><path/></svg>",
            "<svg width=\"nonsense\" height=\"\"><path nc:dabs=\"\"/></svg>",
            "<svg><path nc:dabs=\"1,2,3,4,5 , ,, 6\"/></svg>",
            "<svg><path nc:dabs=\"NaN,inf,-inf\" nc:width=\"NaN\"/></svg>",
            "<svg><path nc:dabs='1,1,1 2,2,1' nc:tool=\"crayon\" fill=\"not a colour\"/></svg>",
            "<svg><pathological nc:dabs=\"1,1,1\"/></svg>",
            "<svg><path nc:dabs=\"1,1,1\"",
            "<svg\u{0}><path nc:dabs=\"1,1,1\"/></svg>",
        ] {
            // Either a drawing that makes sense, or a plain error. Never a panic, and
            // never a drawing with nonsense in it.
            let got = read(junk);
            if let Ok((d, _)) = got {
                assert!(d.width >= 1.0 && d.height >= 1.0, "{junk:?} gave a sheet of a sane size");
                for s in &d.strokes {
                    assert!(s.width >= crate::MIN_WIDTH && s.width <= crate::MAX_WIDTH, "{junk:?} gave width {}", s.width);
                    assert!(s.dabs.iter().all(|p| p.x.is_finite() && p.y.is_finite() && (0.0..=1.0).contains(&p.pressure)), "{junk:?}");
                }
            }
        }
    }

    #[test]
    fn an_attribute_is_read_whole_and_not_mistaken_for_another() {
        // `width` must not be found inside `nc:width`, and the other way round.
        let tag = "path nc:width=\"9\" width=\"3\" fill=\"#010203\"";
        assert_eq!(attr(tag, "nc:width").as_deref(), Some("9"));
        assert_eq!(attr(tag, "width").as_deref(), Some("3"));
        assert_eq!(attr(tag, "fill").as_deref(), Some("#010203"));
        assert_eq!(attr(tag, "height"), None);
        // Both kinds of quote, spaces around the equals, and the entities.
        assert_eq!(attr("path a = 'one two'", "a").as_deref(), Some("one two"));
        assert_eq!(attr("path a=\"&lt;&amp;&gt;\"", "a").as_deref(), Some("<&>"));
    }

    #[test]
    fn a_drawing_with_nothing_in_it_is_still_a_file() {
        let empty = Drawing::new(100.0, 80.0);
        let text = write(&empty, Flavour::Editable);
        let (back, flat) = read(&text).expect("read");
        assert_eq!(flat, 0);
        assert!(back.is_empty());
        assert_eq!((back.width, back.height), (100.0, 80.0), "the sheet is the size it was");
    }

    #[test]
    fn over_limit_paths_and_readings_are_reported_as_incomplete() {
        let path = "<path nc:dabs=\"1,2,1\"/>";
        let xml = format!("<svg>{}</svg>", path.repeat(MAX_STROKES + 2));
        let (drawing, incomplete) = read(&xml).expect("read over-limit paths");
        assert_eq!(drawing.strokes.len(), MAX_STROKES);
        assert_eq!(incomplete, 2);

        let readings = "1,2,1 ".repeat(crate::MAX_DABS + 1);
        let xml = format!("<svg><path nc:dabs=\"{readings}\"/></svg>");
        let (drawing, incomplete) = read(&xml).expect("read over-limit readings");
        assert_eq!(drawing.strokes[0].dabs.len(), crate::MAX_DABS);
        assert_eq!(incomplete, 1);

        let readings = "1,2,1 ".repeat(crate::MAX_DABS);
        let xml = format!("<svg><path nc:dabs=\"{readings}\"/></svg>");
        let (_, incomplete) = read(&xml).expect("read at limit");
        assert_eq!(incomplete, 0);
    }

    #[test]
    fn opacity_survives_editable_and_clipboard_svg() {
        let mut drawing = Drawing::new(100.0, 100.0);
        let mut stroke = Stroke::new(Tool::Pen, Rgb::BLACK, 3.0);
        stroke.opacity = 0.4;
        stroke.add(Dab::new(5.0, 5.0, 1.0));
        stroke.add(Dab::new(20.0, 20.0, 1.0));
        drawing.add(stroke);
        for xml in [write(&drawing, Flavour::Editable), write_selection(&drawing.strokes)] {
            assert!(xml.contains("fill-opacity=\"0.4"));
            let (back, _) = read(&xml).expect("read");
            assert!((back.strokes[0].opacity - 0.4).abs() < 0.001);
        }
    }

    #[test]
    fn pressure_curve_round_trips_and_linear_is_omitted() {
        let mut d = Drawing::new(200.0, 100.0);
        let mut linear = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        linear.add(Dab::new(10.0, 10.0, 0.4));
        linear.add(Dab::new(40.0, 10.0, 0.9));
        d.add(linear);

        let mut soft = Stroke::with_curve(Tool::Pen, Rgb::BLACK, 4.0, 1.2, PressureCurve::Soft);
        soft.add(Dab::new(10.0, 40.0, 0.3));
        soft.add(Dab::new(50.0, 40.0, 0.8));
        d.add(soft);

        let custom_curve = PressureCurve::Custom { x1: 0.2, y1: 0.55, x2: 0.7, y2: 0.9 };
        let mut custom = Stroke::with_curve(Tool::FountainPen, Rgb(10, 20, 30), 6.0, 1.0, custom_curve);
        custom.add(Dab::new(10.0, 70.0, 0.25));
        custom.add(Dab::new(60.0, 70.0, 0.95));
        d.add(custom);

        let xml = write(&d, Flavour::Editable);
        assert_eq!(xml.matches("nc:curve=").count(), 2, "Linear stroke must omit nc:curve: {xml}");
        assert!(xml.contains("nc:curve=\"soft\""), "{xml}");
        assert!(xml.contains("nc:curve=\"custom:0.2000,0.5500,0.7000,0.9000\""), "{xml}");

        let (back, flat) = read(&xml).expect("read back");
        assert_eq!(flat, 0);
        assert_eq!(back.strokes.len(), 3);
        assert_eq!(back.strokes[0].curve, PressureCurve::Linear);
        assert_eq!(back.strokes[1].curve, PressureCurve::Soft);
        assert_eq!(back.strokes[2].curve, custom_curve);
        assert_eq!(write(&back, Flavour::Editable), xml);
    }

    fn legacy_unsimplified_editable_len(drawing: &Drawing) -> usize {
        // Mirrors pre-fix `svg::write(drawing, Flavour::Editable)` using unsimplified `shape::outline`.
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:nc=\"{NS}\" width=\"{w}\" height=\"{h}\" viewBox=\"{x} {y} {w} {h}\">\n",
            x = num(drawing.view_x),
            y = num(drawing.view_y),
            w = num(drawing.width),
            h = num(drawing.height),
        ));
        out.push_str("  <title>Ink</title>\n");
        for stroke in &drawing.strokes {
            let ring = shape::outline(stroke);
            if ring.is_empty() {
                continue;
            }
            let mut d = String::with_capacity(ring.len() * 14);
            for (i, (x, y)) in ring.iter().enumerate() {
                d.push_str(if i == 0 { "M" } else { "L" });
                d.push_str(&num(*x));
                d.push(' ');
                d.push_str(&num(*y));
                d.push(' ');
            }
            d.push('Z');
            out.push_str(&format!(
                "  <path nc:tool=\"{}\" nc:width=\"{}\" nc:dabs=\"{}\" fill=\"{}\" d=\"{}\"/>\n",
                stroke.tool.id(),
                num(stroke.width),
                dabs_text(&stroke.dabs),
                stroke.colour.hex(),
                d.trim_end(),
            ));
        }
        out.push_str("</svg>\n");
        out.len()
    }

    #[test]
    fn write_selection_crops_view_box_records_origin_and_shrinks_payload() {
        // One ~300 pt curved pen stroke far out on the canvas: (4112..4416, 2998..3055).
        let mut stroke = Stroke::new(Tool::Pen, Rgb(0x18, 0x30, 0x90), 3.0);
        for i in 0..150 {
            let t = i as f32 / 149.0;
            let x = 4112.0 + t * 304.0;
            let y = 3025.0 + (t * std::f32::consts::TAU * 2.0).sin() * 26.0;
            let p = 0.35 + 0.55 * (t * std::f32::consts::PI).sin();
            stroke.add(Dab::new(x, y, p));
        }
        let expected_bounds = stroke.bounds().expect("stroke bounds");
        let mut legacy_drawing = Drawing::new(1.0, 1.0);
        legacy_drawing.add(stroke.clone());

        let legacy_one = legacy_unsimplified_editable_len(&legacy_drawing);
        let page_one = write(&legacy_drawing, Flavour::Editable);
        let clip_one = write_selection(std::slice::from_ref(&stroke));

        // D1: viewBox is cropped to selection bounds (not anchored at 0,0) and nc:origin is recorded.
        let open = find_tag(&clip_one, "<svg").expect("svg tag");
        let vb = attr(open, "viewBox").as_deref().and_then(parse_view_box).expect("viewBox");
        assert!((vb[0] - expected_bounds.0).abs() < 0.05, "viewBox x={:?} vs bounds={:?}", vb, expected_bounds);
        assert!((vb[1] - expected_bounds.1).abs() < 0.05, "viewBox y={:?} vs bounds={:?}", vb, expected_bounds);
        assert!((vb[2] - (expected_bounds.2 - expected_bounds.0)).abs() < 0.05, "viewBox w={:?}", vb);
        assert!((vb[3] - (expected_bounds.3 - expected_bounds.1)).abs() < 0.05, "viewBox h={:?}", vb);
        assert!(attr(open, "nc:origin").is_some(), "nc:origin must be present on selection SVG");
        assert!(is_ink(&clip_one));
        assert!(has_visible_outlines(&clip_one), "small selection SVG must carry visible outlines");

        // Round-trip via read() preserves dabs, tool, colour, width.
        let (back, flat) = read(&clip_one).expect("read selection");
        assert_eq!(flat, 0);
        assert_eq!(back.strokes.len(), 1);
        assert_eq!(back.strokes[0].dabs.len(), stroke.dabs.len());
        assert_eq!(back.strokes[0].colour, stroke.colour);
        assert_eq!(back.strokes[0].tool, stroke.tool);
        assert!((back.strokes[0].width - stroke.width).abs() < 0.01);

        // D2: 1-stroke clipboard SVG is drastically smaller than the legacy unsimplified Editable output.
        assert!(clip_one.len() < 8_192, "1-stroke clipboard payload {} should be under 8 KB (legacy was {})", clip_one.len(), legacy_one);
        assert!(clip_one.len() * 4 <= legacy_one, "clipboard {} should be at least 4x smaller than legacy {}", clip_one.len(), legacy_one);
        assert!(page_one.len() * 2 <= legacy_one, "page ink.svg {} should be at least 2x smaller than legacy {}", page_one.len(), legacy_one);

        // 500 strokes far out on a page (near x=4000, y=3000).
        let mut many_strokes = Vec::with_capacity(500);
        let mut many_drawing = Drawing::new(1.0, 1.0);
        for k in 0..500 {
            let mut s = Stroke::new(Tool::Pen, Rgb(0x20, 0x20, 0x20), 3.0);
            let row = (k / 20) as f32;
            let col = (k % 20) as f32;
            let bx = 4000.0 + col * 40.0;
            let by = 3000.0 + row * 25.0;
            for i in 0..30 {
                let t = i as f32 / 29.0;
                s.add(Dab::new(bx + t * 32.0, by + (t * std::f32::consts::TAU).sin() * 8.0, 0.4 + 0.4 * t));
            }
            many_drawing.add(s.clone());
            many_strokes.push(s);
        }
        let legacy_500 = legacy_unsimplified_editable_len(&many_drawing);
        let page_500 = write(&many_drawing, Flavour::Editable);
        let clip_500 = write_selection(&many_strokes);
        let (back_500, flat_500) = read(&clip_500).expect("read 500-stroke selection");
        assert_eq!(flat_500, 0);
        assert_eq!(back_500.strokes.len(), 500);
        assert!(clip_500.len() * 4 <= legacy_500, "500-stroke clip {} vs legacy {}", clip_500.len(), legacy_500);

        // An even larger selection whose outlines exceed CLIPBOARD_OUTLINE_BUDGET omits `d="..."`
        // so clipboard writers skip image/svg+xml and fall back to PNG while read() still round-trips.
        let huge: Vec<Stroke> = (0..200).map(|_| stroke.clone()).collect();
        let clip_huge = write_selection(&huge);
        assert!(!has_visible_outlines(&clip_huge), "over-budget clipboard SVG must omit path outlines");
        let (back_huge, flat_huge) = read(&clip_huge).expect("read over-budget selection");
        assert_eq!(flat_huge, 0);
        assert_eq!(back_huge.strokes.len(), huge.len());
        println!(
            "INK PAYLOAD MEASUREMENTS:\n  1 stroke:    legacy={} B -> page ink.svg={} B -> clipboard={} B\n  500 strokes: legacy={} B -> page ink.svg={} B -> clipboard={} B",
            legacy_one,
            page_one.len(),
            clip_one.len(),
            legacy_500,
            page_500.len(),
            clip_500.len()
        );
    }

    #[test]
    fn outline_simplified_stays_within_tolerance_of_full_outline() {
        let mut stroke = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        for i in 0..80 {
            let t = i as f32 / 79.0;
            stroke.add(Dab::new(100.0 + t * 250.0, 200.0 + (t * 6.0).sin() * 40.0, 0.3 + 0.6 * t));
        }
        let full = shape::outline(&stroke);
        let simple = shape::outline_simplified(&stroke, 0.08);
        assert!(simple.len() < full.len() / 3, "simplified {} should have far fewer vertices than full {}", simple.len(), full.len());
        // Every point of the full outline lies within 0.1 pt of some segment of the simplified polygon.
        let mut max_err = 0.0f32;
        for &p in &full {
            let mut best = f32::MAX;
            for i in 0..simple.len() {
                let a = simple[i];
                let b = simple[(i + 1) % simple.len()];
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let l2 = dx * dx + dy * dy;
                let t = if l2 > f32::EPSILON { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                let d = ((p.0 - (a.0 + t * dx)).powi(2) + (p.1 - (a.1 + t * dy)).powi(2)).sqrt();
                best = best.min(d);
            }
            max_err = max_err.max(best);
        }
        assert!(max_err <= 0.1, "max outline deviation {max_err} exceeded 0.1 pt");
    }
}
