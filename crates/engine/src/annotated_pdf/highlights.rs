//! Map reader selections to the same glyphs Hayro used to render the printout.
//! Exact alignment matters for repeated passages. If the two PDF readers disagree,
//! keep the quoted text in a page comment without guessing which words to paint.
use crate::reading::ReadingPage;
use hayro_interpret::font::Glyph;
use hayro_interpret::hayro_syntax::Pdf;
use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterSettings, PageExt, Paint, PathDrawMode, SoftMask, interpret_page,
};
use kurbo::{Affine, BezPath, Rect, Shape};
use lopdf::{Document, Object, ObjectId, Stream, dictionary, text_string};
use std::sync::Arc;

pub(super) fn open(bytes: Vec<u8>) -> Option<Pdf> {
    std::panic::catch_unwind(|| Pdf::new(Arc::new(bytes))).ok()?.ok()
}

#[derive(Clone, Copy)]
struct Band {
    bounds: Rect,
    vertical: bool,
}

struct Glyphs<'t> {
    text: &'t [char],
    next: usize,
    selected: &'t [[usize; 2]],
    bounds: Vec<Option<Band>>,
    clips: Vec<Rect>,
    failed: bool,
}

impl<'a> Device<'a> for Glyphs<'_> {
    fn draw_glyph(&mut self, glyph: &Glyph<'a>, transform: Affine, glyph_transform: Affine, _: &Paint<'a>, _: &GlyphDrawMode) {
        if self.failed {
            return;
        }
        let ch = glyph.as_unicode();
        // lopdf adds synthetic spaces for TJ and newlines for ET.
        if ch.is_some_and(char::is_whitespace) {
            return;
        }
        while self.text.get(self.next).is_some_and(|c| c.is_whitespace()) {
            self.next += 1;
        }
        if ch.is_none() || self.text.get(self.next).copied() != ch {
            self.failed = true;
            return;
        }
        // Walk every codepoint for unambiguous mapping, but only construct
        // expensive contours for the selected characters.
        while self.selected.first().is_some_and(|range| range[1] <= self.next) {
            self.selected = &self.selected[1..];
        }
        if self.selected.first().is_some_and(|range| range[0] <= self.next)
            && let Glyph::Outline(outline) = glyph
        {
            let ink = outline.outline().bounding_box();
            if ink.width() > 0.0 && ink.height() > 0.0 {
                // Outlines use 1000 units per em. Include ascenders and descenders
                // for a continuous highlight even across punctuation and capitals.
                let band = Rect::new(ink.x0 - 35.0, ink.y0.min(-180.0), ink.x1 + 35.0, ink.y1.max(790.0));
                let transform = transform * glyph_transform;
                let [dx, dy, ..] = transform.as_coeffs();
                let mut bounds = transform.transform_rect_bbox(band);
                if let Some(clip) = self.clips.last() {
                    bounds = bounds.intersect(*clip);
                }
                // A strongly diagonal line would cover adjacent words with axis-aligned boxes.
                if bounds.is_finite() && dx.abs().min(dy.abs()) <= dx.abs().max(dy.abs()) * 0.1 {
                    self.bounds[self.next] = Some(Band { bounds, vertical: dy.abs() > dx.abs() });
                }
            }
        }
        self.next += 1;
    }

    fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'a>, _: &PathDrawMode) {}
    fn push_clip_path(&mut self, path: &ClipPath) {
        let clip = path.path.bounding_box();
        self.clips.push(self.clips.last().map_or(clip, |previous| previous.intersect(clip)));
    }
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: Affine) {}
    fn pop_clip_path(&mut self) {
        self.clips.pop();
    }
    fn pop_transparency_group(&mut self) {}
}

fn positions(pdf: &Pdf, reading: &ReadingPage, text: &[char], sheet: Rect) -> Option<Vec<Option<Band>>> {
    let page = pdf.pages().get(reading.number.checked_sub(1)? as usize)?;
    let (width, height) = page.render_dimensions();
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return None;
    }
    let mapping = Affine::translate((sheet.x0, sheet.y0))
        * Affine::scale_non_uniform(sheet.width() / f64::from(width), sheet.height() / f64::from(height))
        * page.initial_transform(false);
    let mut ctx = Context::new(mapping, sheet, page.xref(), InterpreterSettings { render_annotations: false, ..Default::default() });
    let mut glyphs = Glyphs { text, next: 0, selected: &reading.highlights, bounds: vec![None; text.len()], clips: Vec::new(), failed: false };
    interpret_page(page, &mut ctx, &mut glyphs);
    (!glyphs.failed && text[glyphs.next..].iter().all(|c| c.is_whitespace())).then_some(glyphs.bounds)
}

// Join only neighbouring glyphs on the same line. A rotated sheet has vertical runs.
fn lines(text: &[char], boxes: &[Option<Band>], sheet: Rect) -> Option<Vec<Rect>> {
    let mut result = Vec::<Rect>::new();
    let mut previous_vertical = false;
    for (&ch, &bounds) in text.iter().zip(boxes) {
        if ch.is_whitespace() {
            continue;
        }
        let band = bounds?;
        let glyph = band.bounds.intersect(sheet);
        if glyph.width() <= 0.0 || glyph.height() <= 0.0 {
            return None;
        }
        if let Some(last) = result.last_mut()
            && previous_vertical == band.vertical
        {
            let union = last.union(glyph);
            let across = (last.center().y - glyph.center().y).abs() <= glyph.height() * 0.25
                && union.width() <= last.width() + glyph.width() + glyph.height() * 0.85;
            let down = (last.center().x - glyph.center().x).abs() <= glyph.width() * 0.25
                && union.height() <= last.height() + glyph.height() + glyph.width() * 0.85;
            if (band.vertical && down) || (!band.vertical && across) {
                *last = union;
                continue;
            }
        }
        previous_vertical = band.vertical;
        result.push(glyph);
    }
    (!result.is_empty()).then_some(result)
}

fn coordinates(bounds: Rect) -> Vec<Object> {
    [bounds.x0, bounds.y0, bounds.x1, bounds.y1].into_iter().map(|n| Object::Real(n as f32)).collect()
}

fn highlight(doc: &mut Document, passage: &str, lines: &[Rect]) -> Option<Object> {
    use std::fmt::Write;
    let bounds = lines.iter().copied().reduce(|a, b| a.union(b))?;
    let mut quads = Vec::<Object>::new();
    let mut appearance = String::from("q /Highlight gs 1 0.88 0.12 rg\n");
    for &Rect { x0, y0, x1, y1 } in lines {
        quads.extend([x0, y1, x1, y1, x0, y0, x1, y0].map(|n| Object::Real(n as f32)));
        writeln!(appearance, "{x0:.4} {y0:.4} {:.4} {:.4} re", x1 - x0, y1 - y0).ok()?;
    }
    appearance.push_str("f Q");
    let stream = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "BBox" => coordinates(bounds),
            "Resources" => dictionary! { "ExtGState" => dictionary! {
                "Highlight" => dictionary! { "Type" => "ExtGState", "ca" => 0.42, "BM" => "Multiply" }
            }}
        },
        appearance.into_bytes(),
    ));
    Some(Object::Reference(doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Highlight", "F" => 4, "Rect" => coordinates(bounds),
        "QuadPoints" => quads, "C" => vec![1.into(), 0.88.into(), 0.12.into()],
        "Contents" => text_string(passage), "AP" => dictionary! { "N" => stream }
    })))
}

pub(super) fn annotate(doc: &mut Document, target: ObjectId, reading: &ReadingPage, pdf: Option<&Pdf>, margin: f32) -> Option<()> {
    let media = doc.get_dictionary(target).ok()?.get(b"MediaBox").ok()?.as_array().ok()?;
    let width = f64::from(media.get(2)?.as_float().ok()?);
    let height = f64::from(media.get(3)?.as_float().ok()?);
    let margin = f64::from(margin);
    let inset = width * margin / (1.0 + 2.0 * margin);
    let sheet = Rect::new(inset, 0.0, width - inset, height);
    // Stored ranges are sorted and merged by the reader. Reject overlapping
    // ranges from damaged preferences before processing an unbounded selection.
    if reading.highlights.windows(2).any(|pair| pair[0][1] > pair[1][0]) {
        return None;
    }
    let text: Vec<char> = reading.text.chars().collect();
    let positions =
        pdf.and_then(|pdf| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| positions(pdf, reading, &text, sheet))).ok().flatten());
    let mut annotations = Vec::new();
    let mut comments = Vec::new();
    for &[start, end] in &reading.highlights {
        let selection = text.get(start..end)?;
        let passage: String = selection.iter().collect();
        if let Some(rectangles) = positions.as_ref().and_then(|boxes| lines(selection, &boxes[start..end], sheet)) {
            annotations.push(highlight(doc, &passage, &rectangles)?);
        } else {
            comments.push(passage);
        }
    }
    if !comments.is_empty() {
        let side = 18.0_f64.min(width).min(height);
        let bounds = Rect::new(width - side, height - side, width, height);
        annotations.push(Object::Reference(doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Text", "Name" => "Comment", "Rect" => coordinates(bounds),
            "Contents" => text_string(&comments.join("\n\n")), "C" => vec![1.into(), 0.88.into(), 0.12.into()]
        })));
    }
    doc.get_dictionary_mut(target).ok()?.set("Annots", annotations);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Output, Params, Session, annotated_pdf::Sheet};
    use nocturne_store::{Settings, page, testing::TempDir};
    use sha2::{Digest, Sha256};
    use std::fs;

    #[test]
    fn reordered_long_pdf_places_the_selected_occurrence_on_vector_and_raster_sheets() {
        let temp = TempDir::new("reader-export");
        let mut session = Session::new(&temp.path().join("books"), Settings::at(temp.path().join("settings.toml"))).unwrap();
        let folder = crate::sample::create_sample(&mut session, None).unwrap().md_page;
        let src = folder.join("assets/course.pdf");
        fs::create_dir_all(folder.join("assets")).unwrap();
        let mut doc = Document::with_version("1.6");
        let parent = doc.new_object_id();
        let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let content = doc.add_object(Stream::new(dictionary! {}, b"BT /F1 10 Tf 10 40 Td (alpha alpha) Tj ET".to_vec()));
        let mut kids = Vec::new();
        let mut body = String::new();
        let mut sheets = Vec::new();
        let count: usize = if std::env::var("NOCTURNE_STRESS").as_deref() == Ok("1") { 1000 } else { 128 };
        for n in 1..=count {
            let mut page = dictionary! {
                "Type" => "Page", "Parent" => parent, "Contents" => content,
                "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } }
            };
            if n == count {
                // An existing stamp retains the rendered fallback. The page also
                // has an off-origin crop and a 90° rotation.
                page.set("Annots", vec![Object::Dictionary(dictionary! { "Subtype" => "Stamp" })]);
                page.set("Rotate", 90);
                page.set("CropBox", vec![5.into(), 5.into(), 95.into(), 95.into()]);
            }
            kids.push(Object::Reference(doc.add_object(page)));
            let name = format!("assets/course.pdf.printout-{n:03}.png");
            body.push_str(&format!("![{n}]({name})\n\n"));
            sheets.push(Sheet { src: name, x: 0.0, y: n as f32 * 110.0, width: 100.0, height: 100.0 });
        }
        doc.objects.insert(parent, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count as i64 }));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => parent });
        doc.trailer.set("Root", catalog);
        doc.save(&src).unwrap();
        let original = fs::read(&src).unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(200, 200, image::Rgb([255; 3])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        crate::reading::stamp_printout(png.get_mut(), &Sha256::digest(&original).into());
        for sheet in &sheets {
            fs::write(folder.join(&sheet.src), png.get_ref()).unwrap();
        }
        page::save_body(&folder, &body).unwrap();
        sheets.reverse();
        let mut args: Params = [
            ("path".into(), folder.display().to_string()),
            ("margin".into(), "20".into()),
            ("sheets".into(), serde_json::to_string(&sheets).unwrap()),
            ("start".into(), "6".into()),
            ("end".into(), "11".into()),
        ]
        .into();
        let Output::Json(pages) = session.run("page.pdf_text", &args).unwrap() else { panic!("reader") };
        for index in [0, count - 1] {
            args.insert("key".into(), pages[index]["key"].as_str().unwrap().to_owned());
            session.run("page.pdf_highlight", &args).unwrap();
        }
        let Output::Path(path) = session.run("page.annotated_pdf", &args).unwrap() else { panic!("export") };
        let exported = Document::load(path).unwrap();
        assert_eq!(exported.get_pages().len(), count);
        for (page, id) in exported.get_pages() {
            let annotations = exported.get_page_annotations(id).unwrap();
            if page != 1 && page as usize != count {
                assert!(annotations.is_empty());
                continue;
            }
            assert_eq!(annotations.len(), 1);
            let mark = annotations[0];
            assert_eq!(mark.get(b"Subtype").unwrap().as_name().unwrap(), b"Highlight");
            assert_eq!(lopdf::decode_text_string(mark.get(b"Contents").unwrap()).unwrap(), "alpha");
            assert_eq!(mark.get(b"QuadPoints").unwrap().as_array().unwrap().len(), 8);
            let rect: Vec<_> = mark.get(b"Rect").unwrap().as_array().unwrap().iter().map(|n| n.as_float().unwrap()).collect();
            if page == 1 {
                assert!(rect[1] > 28.0 && rect[3] < 70.0 && rect[2] - rect[0] < 15.0, "rotated second alpha {rect:?}");
            } else {
                assert!(rect[0] > 54.0 && rect[2] < 90.0 && rect[1] < 40.0 && rect[3] > 45.0, "second alpha with margin {rect:?}");
            }
            let appearance = mark.get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
            let stream = exported.get_object(appearance).unwrap().as_stream().unwrap();
            assert!(stream.content.windows(3).any(|s| s == b" re"));
        }
        assert_eq!(fs::read(src).unwrap(), original);
    }

    #[test]
    fn uncertain_mapping_preserves_only_the_selected_unicode_in_a_comment() {
        let mut doc = Document::with_version("1.6");
        let target = doc.add_object(dictionary! { "MediaBox" => vec![0.into(), 0.into(), 100.into(), 50.into()] });
        let reading = ReadingPage {
            src: String::new(),
            key: String::new(),
            number: 1,
            text: "Aβγ xyz 世界.".into(),
            highlights: vec![[1, 3], [8, 10]],
            headings: vec![],
        };
        annotate(&mut doc, target, &reading, None, 0.0).unwrap();
        let notes = doc.get_page_annotations(target).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].get(b"Subtype").unwrap().as_name().unwrap(), b"Text");
        assert_eq!(lopdf::decode_text_string(notes[0].get(b"Contents").unwrap()).unwrap(), "βγ\n\n世界");
    }
}
