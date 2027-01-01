//! Export a page's printouts with their ink. The original, rendered images and editable
//! strokes are never changed. The UI supplies the actual printout frames in page points,
//! independent of viewport pan, scrolling, interface scale and page zoom.
mod highlights;
mod vector;

use crate::{EngineError, Output, Params, Session, commands::req};
use flate2::{Compression, write::ZlibEncoder};
use nocturne_formats::Block;
use nocturne_ink::Stroke;
use nocturne_store::{StoreError, page};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sheet {
    pub src: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Deserialize)]
struct Note {
    x: f32,
    y: f32,
    text: String,
    size: f32,
    width: f32,
    png: Option<String>,
    height: Option<f32>,
}

impl Note {
    fn valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.x.abs() <= 1.0e6
            && self.y.abs() <= 1.0e6
            && (1.0..=1000.0).contains(&self.size)
            && (1.0..=1.0e5).contains(&self.width)
            && self.text.len() <= 100_000
            && self.png.as_ref().is_none_or(|png| png.len() <= 8 * 1024 * 1024 && png.len() % 2 == 0)
            && self.height.is_none_or(|height| (0.1..=1.0e5).contains(&height))
            && self.png.is_some() == self.height.is_some()
            && (self.text.is_ascii() || self.png.is_some())
    }
}

impl Sheet {
    fn valid(&self) -> bool {
        self.x.abs() <= 1.0e6 && self.y.abs() <= 1.0e6 && (1.0..=1.0e5).contains(&self.width) && (1.0..=1.0e5).contains(&self.height)
    }
}

/// Limit each asset to a printout PNG linked on the selected page.
fn printout_name(src: &str) -> bool {
    src.rsplit_once(".printout-")
        .is_some_and(|(_, tail)| tail.strip_suffix(".png").is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())))
}

fn asset(folder: &Path, src: &str) -> Result<PathBuf, EngineError> {
    let Some(name) = src.strip_prefix("assets/").filter(|name| !name.contains(['/', '\\', ':']) && printout_name(name)) else {
        return Err(EngineError::BadParam("invalid printout name".into()));
    };
    let assets = folder.join("assets");
    let file = assets.join(name);
    if file.canonicalize().ok().as_deref() != Some(&file) {
        return Err(EngineError::BadParam("missing or redirected printout".into()));
    }
    Ok(file)
}

pub(crate) fn export(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let folder = s.resolve(req(p, "path")?)?;
    let sheet_json = req(p, "sheets")?;
    if sheet_json.len() > 4 * 1024 * 1024 || p.get("notes").is_some_and(|json| json.len() > 36 * 1024 * 1024) {
        return Err(EngineError::BadParam("export layout is too large".into()));
    }
    let sheets: Vec<Sheet> = serde_json::from_str(sheet_json).map_err(|e| EngineError::BadParam(e.to_string()))?;
    let notes: Vec<Note> = p
        .get("notes")
        .map_or(Ok(Vec::new()), |value| serde_json::from_str(value))
        .map_err(|e| EngineError::BadParam(format!("invalid notes: {e}")))?;
    if notes.len() > 10_000
        || notes.iter().any(|note| !note.valid())
        || notes.iter().map(|note| note.png.as_ref().map_or(0, String::len)).sum::<usize>() > 32 * 1024 * 1024
    {
        return Err(EngineError::BadParam("invalid note layout".into()));
    }
    let margin = p
        .get("margin")
        .map_or("20", String::as_str)
        .parse::<u16>()
        .ok()
        .filter(|n| *n <= 100)
        .ok_or_else(|| EngineError::BadParam("margin must be 0–100 percent".into()))?;
    let page = page::load_page(&folder)?;
    let blocks = nocturne_formats::boxes::read(page.format, &page.body).0;
    let mut names: Vec<_> = blocks
        .iter()
        .filter_map(|b| match b {
            Block::Image { src, .. } if printout_name(src) => Some(src.as_str()),
            _ => None,
        })
        .collect();
    let mut provided: Vec<_> = sheets.iter().map(|sheet| sheet.src.as_str()).collect();
    names.sort_unstable();
    provided.sort_unstable();
    if sheets.is_empty() || sheets.iter().any(|sheet| !sheet.valid()) || names != provided {
        return Err(EngineError::BadParam("printout layout is incomplete or out of date".into()));
    }
    let ink = folder.join("ink.svg");
    if ink.is_symlink() {
        return Err(EngineError::BadParam("redirected drawing file".into()));
    }
    let strokes = match fs::read_to_string(&ink) {
        Ok(svg) => match nocturne_ink::svg::read(&svg) {
            Ok((drawing, 0)) => drawing.strokes,
            _ => return Err(EngineError::BadParam("could not read all the editable ink".into())),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(StoreError::io("read", &ink, e).into()),
    };
    let assets = sheets.iter().map(|sh| asset(&folder, &sh.src)).collect::<Result<Vec<_>, _>>()?;
    let marks = crate::reading::marked_pages(s, p)?;
    let margin = f32::from(margin) / 100.0;
    // The local notebooks folder is visible from Files on iOS. Only create a new file.
    let (path, mut file) = create_output(s.root())?;
    let result = (|| -> io::Result<()> {
        use std::io::Seek;
        write_pdf(&mut file, &sheets, &assets, &strokes, &notes, margin)?;
        // Preserve the raster for inserted pages and unsupported originals.
        // A successful export must still account for every reader selection.
        file.rewind()?;
        if let Some(mut doc) = vector::replace(&file, &folder, &sheets, &marks, margin) {
            // Stream the final PDF to the same exclusive handle instead of
            // keeping both complete versions in memory during serialization.
            file.rewind()?;
            {
                let mut out = io::BufWriter::new(&mut file);
                doc.save_to(&mut out)?;
                out.flush()?;
            }
            let len = file.stream_position()?;
            file.set_len(len)?;
        } else if !marks.is_empty() {
            return Err(io::Error::other("could not export all PDF highlights, check the original document"));
        }
        file.sync_all()
    })();
    if let Err(e) = result {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(StoreError::io("export", &path, e).into());
    }
    Ok(Output::Path(path))
}

fn create_output(root: &Path) -> Result<(PathBuf, File), EngineError> {
    for index in 1..=9999 {
        let path = root.join(format!("Annotated-{index:03}.pdf"));
        match File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(StoreError::io("create", &path, e).into()),
        }
    }
    Err(EngineError::BadParam("choose a new export folder or move older exports".into()))
}

/// Each page uses a lossless image overlaid by filled vector outlines. The PDF coordinate
/// system starts at bottom left, the note at top left. The media box clips crossing ink.
fn content(sh: &Sheet, strokes: &[Stroke], notes: &[Note], margin: f32, scale: f32) -> io::Result<(Vec<u8>, String)> {
    let mut opacities = std::collections::BTreeSet::new();
    let extra = sh.width * margin;
    let mut out = ZlibEncoder::new(Vec::new(), Compression::fast());
    writeln!(out, "q {:.4} 0 0 {:.4} {:.4} 0 cm /Print Do Q", sh.width * scale, sh.height * scale, extra * scale)?;
    for stroke in strokes {
        let Some((x0, y0, x1, y1)) = stroke.bounds() else { continue };
        if x1 < sh.x - extra || x0 > sh.x + sh.width + extra || y1 < sh.y || y0 > sh.y + sh.height {
            continue;
        }
        let ring = nocturne_ink::shape::outline(stroke);
        if ring.len() < 3 {
            continue;
        }
        let nocturne_ink::Rgb(r, g, b) = stroke.colour;
        // Combine the pen preset with the tool's normal opacity. Define a state
        // only for each distinct alpha actually painted on this sheet.
        let alpha = (stroke.tool.opacity() * stroke.opacity * 1000.0).round() as u16;
        write!(out, "q ")?;
        if alpha < 1000 {
            opacities.insert(alpha);
            write!(out, "/Ink{alpha} gs ")?;
        }
        writeln!(out, "{:.4} {:.4} {:.4} rg", f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)?;
        for (index, (x, y)) in ring.into_iter().enumerate() {
            writeln!(out, "{:.3} {:.3} {}", (x - sh.x + extra) * scale, (sh.height - y + sh.y) * scale, if index == 0 { "m" } else { "l" })?;
        }
        writeln!(out, "h f Q")?;
    }
    for (index, note) in notes.iter().enumerate() {
        if note.x + note.width < sh.x - extra || note.x > sh.x + sh.width + extra || note.y > sh.y + sh.height {
            continue;
        }
        if note.png.is_some() {
            let Some(height) = note.height else { continue };
            if note.y + height <= sh.y {
                continue;
            }
            let actual: String = note.text.encode_utf16().map(|unit| format!("{unit:04X}")).collect();
            writeln!(
                out,
                "q /Span << /ActualText <FEFF{actual}> >> BDC BT /NoteFont {:.4} Tf 3 Tr {:.4} {:.4} Td (.) Tj ET EMC {:.4} 0 0 {:.4} {:.4} {:.4} cm /Note{} Do Q",
                note.size * scale,
                (note.x - sh.x + extra) * scale,
                (sh.height - note.y + sh.y - note.size) * scale,
                note.width * scale,
                height * scale,
                (note.x - sh.x + extra) * scale,
                (sh.height - note.y + sh.y - height) * scale,
                index
            )?;
            continue;
        }
        let max_chars = ((note.width / (note.size * 0.55)).floor() as usize).max(1);
        let mut line = String::new();
        let mut row = 0usize;
        for ch in note.text.chars().chain(std::iter::once('\n')) {
            if ch == '\n' || line.len() >= max_chars {
                let y = (sh.height - note.y + sh.y - note.size * (1.0 + row as f32 * 1.2)) * scale;
                writeln!(out, "BT /NoteFont {:.3} Tf {:.3} {:.3} Td ({}) Tj ET", note.size * scale, (note.x - sh.x + extra) * scale, y, line)?;
                line.clear();
                row += 1;
                if ch == '\n' {
                    continue;
                }
            }
            match ch {
                '(' | ')' | '\\' => {
                    line.push('\\');
                    line.push(ch);
                }
                ' '..='~' => line.push(ch),
                _ => line.push('?'),
            }
        }
    }
    let states = opacities.into_iter().map(|alpha| format!("/Ink{alpha} << /Type /ExtGState /ca {:.3} >> ", f32::from(alpha) / 1000.0)).collect();
    Ok((out.finish()?, states))
}

fn write_pdf(file: &mut File, sheets: &[Sheet], paths: &[PathBuf], strokes: &[Stroke], notes: &[Note], margin: f32) -> io::Result<()> {
    use std::io::Seek;
    let mut masks = Vec::with_capacity(notes.len());
    let mut total_pixels = 0usize;
    for note in notes {
        let Some(hex) = &note.png else {
            masks.push(None);
            continue;
        };
        let bytes = hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let digit = |b: u8| match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                };
                Some(digit(pair[0])? * 16 + digit(pair[1])?)
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| io::Error::other("invalid note image"))?;
        let mut reader = image::ImageReader::new(io::Cursor::new(bytes));
        reader.set_format(image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(32 * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().map_err(io::Error::other)?.into_luma8();
        total_pixels = total_pixels.saturating_add(image.as_raw().len());
        if total_pixels > 64 * 1024 * 1024 {
            return Err(io::Error::other("note images too large"));
        }
        let alpha: Vec<u8> = image.as_raw().iter().map(|value| 255 - value).collect();
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&alpha)?;
        masks.push(Some((image.width(), image.height(), encoder.finish()?)));
    }
    let mut out = io::BufWriter::new(file);
    let mut offsets = vec![];
    macro_rules! object {
        () => {{
            offsets.push(out.stream_position()?);
            writeln!(out, "{} 0 obj", offsets.len())?;
        }};
    }
    out.write_all(b"%PDF-1.6\n%\xe2\xe3\xcf\xd3\n")?;
    object!();
    writeln!(out, "<< /Type /Catalog /Pages 2 0 R >>\nendobj")?;
    object!();
    write!(out, "<< /Type /Pages /Count {} /Kids [", sheets.len())?;
    for index in 0..sheets.len() {
        write!(out, "{} 0 R ", 3 + index * 3)?;
    }
    writeln!(out, "] >>\nendobj")?;
    let mut note_ids = Vec::with_capacity(notes.len());
    let mut next_id = 3 + sheets.len() * 3;
    for mask in &masks {
        if mask.is_some() {
            note_ids.push(Some(next_id));
            next_id += 2;
        } else {
            note_ids.push(None);
        }
    }
    for (sheet, path) in sheets.iter().zip(paths) {
        let mut reader = image::ImageReader::open(path)?;
        reader.set_format(image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16_384);
        limits.max_image_height = Some(16_384);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let img = reader.decode().map_err(io::Error::other)?.into_rgb8();
        let scale = (img.width() as f32 * 0.5 / sheet.width).min(14_400.0 / (sheet.width * (1.0 + 2.0 * margin)).max(sheet.height));
        let (body, states) = content(sheet, strokes, notes, margin, scale)?;
        object!();
        let id = offsets.len();
        let note_resources: String = note_ids.iter().enumerate().filter_map(|(i, id)| id.map(|id| format!("/Note{i} {id} 0 R "))).collect();
        writeln!(
            out,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] /Resources << /Font << /NoteFont << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /XObject << /Print {} 0 R {note_resources} >> /ExtGState << {states} >> >> /Contents {} 0 R >>\nendobj",
            sheet.width * (1.0 + 2.0 * margin) * scale,
            sheet.height * scale,
            id + 1,
            id + 2
        )?;
        object!();
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(img.as_raw())?;
        let data = z.finish()?;
        writeln!(
            out,
            "<< /Type /XObject /Subtype /Image /ColorSpace /DeviceRGB /Width {} /Height {} /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream",
            img.width(),
            img.height(),
            data.len()
        )?;
        out.write_all(&data)?;
        writeln!(out, "\nendstream\nendobj")?;
        object!();
        writeln!(out, "<< /Length {} /Filter /FlateDecode >>\nstream", body.len())?;
        out.write_all(&body)?;
        writeln!(out, "\nendstream\nendobj")?;
    }
    for (width, height, alpha) in masks.into_iter().flatten() {
        object!();
        let id = offsets.len();
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        let count = width as usize * height as usize;
        encoder.write_all(&vec![0; count])?;
        let black = encoder.finish()?;
        writeln!(
            out,
            "<< /Type /XObject /Subtype /Image /ColorSpace /DeviceGray /Width {width} /Height {height} /BitsPerComponent 8 /SMask {} 0 R /Filter /FlateDecode /Length {} >>\nstream",
            id + 1,
            black.len()
        )?;
        out.write_all(&black)?;
        writeln!(out, "\nendstream\nendobj")?;
        object!();
        writeln!(
            out,
            "<< /Type /XObject /Subtype /Image /ColorSpace /DeviceGray /Width {width} /Height {height} /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream",
            alpha.len()
        )?;
        out.write_all(&alpha)?;
        writeln!(out, "\nendstream\nendobj")?;
    }
    let start = out.stream_position()?;
    let size = offsets.len() + 1;
    writeln!(out, "xref\n0 {size}\n0000000000 65535 f ")?;
    for offset in offsets {
        writeln!(out, "{offset:010} 00000 n ")?;
    }
    writeln!(out, "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF")?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{Settings, testing::TempDir};
    use serde_json::json;

    #[test]
    fn exported_ink_composes_preset_and_highlighter_opacity_once_per_sheet() {
        use nocturne_ink::{Dab, Rgb, Tool};
        use std::io::Read;
        let sheet = Sheet { src: "assets/test.printout-001.png".into(), x: 0.0, y: 0.0, width: 100.0, height: 100.0 };
        let mut stroke = Stroke::new(Tool::Highlighter, Rgb::BLACK, 3.0);
        stroke.opacity = 0.5;
        stroke.add(Dab::new(1.0, 1.0, 1.0));
        stroke.add(Dab::new(32.0, 24.0, 1.0));
        let mut pen = stroke.clone();
        pen.tool = Tool::Pen;
        let (body, states) = content(&sheet, &[stroke.clone(), stroke, pen], &[], 0.0, 1.0).expect("content");
        let mut stream = String::new();
        flate2::read::ZlibDecoder::new(body.as_slice()).read_to_string(&mut stream).expect("inflate");
        assert_eq!(stream.matches("/Ink200 gs").count(), 2);
        assert!(stream.contains("/Ink500 gs"));
        assert_eq!(states.matches("/ca 0.200").count(), 1);
        assert!(states.contains("/ca 0.500"));
    }

    #[test]
    fn typed_notes_are_escaped_and_included_in_page_content() {
        use std::io::Read;
        let sheet = Sheet { src: "assets/test.printout-001.png".into(), x: 10.0, y: 20.0, width: 100.0, height: 100.0 };
        let note = Note { x: 20.0, y: 30.0, text: "Note (one)".into(), size: 12.0, width: 100.0, png: None, height: None };
        assert!(note.valid());
        let (compressed, _) = content(&sheet, &[], &[note], 0.2, 1.0).expect("content");
        let mut decoded = String::new();
        flate2::read::ZlibDecoder::new(compressed.as_slice()).read_to_string(&mut decoded).expect("inflate");
        assert!(decoded.contains(r"Note \(one\)"));
        assert!(decoded.contains("/NoteFont"));
    }

    #[test]
    fn unicode_note_uses_soft_mask_and_actual_text() {
        use image::ImageEncoder;
        let t = TempDir::new("pdf-note");
        let image_path = t.path().join("page.png");
        image::RgbImage::from_pixel(100, 100, image::Rgb([255, 255, 255])).save(&image_path).expect("page image");
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png).write_image(&[0, 255], 2, 1, image::ExtendedColorType::L8).expect("note png");
        let hex: String = png.iter().map(|b| format!("{b:02x}")).collect();
        let note = Note { x: 5.0, y: 5.0, width: 20.0, height: Some(10.0), text: "é".into(), size: 12.0, png: Some(hex) };
        assert!(note.valid());
        let sheet = Sheet { src: "assets/test.printout-001.png".into(), x: 0.0, y: 0.0, width: 100.0, height: 100.0 };
        let path = t.path().join("result.pdf");
        write_pdf(&mut File::create(&path).expect("file"), &[sheet], &[image_path], &[], &[note], 0.0).expect("pdf");
        let doc = lopdf::Document::load(&path).expect("load");
        let page = *doc.get_pages().get(&1).expect("page");
        let stream = doc.get_page_content(page).expect("content");
        assert!(stream.windows(12).any(|s| s == b"FEFF00E9> >>"));
        assert!(doc.objects.values().any(|o| o.as_stream().is_ok_and(|s| s.dict.get(b"SMask").is_ok())));
    }

    #[test]
    fn vector_import_keeps_original_content_and_raster_fallback() {
        use lopdf::{Document, Object, Stream, dictionary};
        let t = TempDir::new("pdf-vector");
        let folder = t.path();
        fs::create_dir_all(folder.join("assets")).expect("assets");
        let source_path = folder.join("assets/original.pdf");
        let image_path = folder.join("assets/original.pdf.printout-001.png");

        let mut original = Document::with_version("1.6");
        let pages = original.new_object_id();
        let content = original.add_object(Stream::new(dictionary! {}, b"0 0 20 20 re f BT /F1 12 Tf (searchable original) Tj ET".to_vec()));
        let page_id = original.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()], "CropBox" => vec![10.into(), 20.into(), 90.into(), 80.into()], "Rotate" => 90, "Contents" => content, "Resources" => dictionary! { "Font" => dictionary! { "F1" => dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" } } } });
        original.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }));
        let catalog = original.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        original.trailer.set("Root", catalog);
        original.save(&source_path).expect("source");
        image::RgbImage::from_pixel(100, 100, image::Rgb([255, 255, 255])).save(&image_path).expect("png");
        let sheet = Sheet { src: "assets/original.pdf.printout-001.png".into(), x: 0.0, y: 0.0, width: 100.0, height: 100.0 };
        let raster_path = folder.join("out.pdf");
        let mut raster = File::create(&raster_path).expect("output");
        write_pdf(&mut raster, std::slice::from_ref(&sheet), &[image_path], &[], &[], 0.2).expect("raster");
        let bytes = fs::read(&raster_path).expect("read");
        let output = vector::replace(bytes.as_slice(), folder, &[sheet], &Default::default(), 0.2).expect("vector");
        let form = output
            .objects
            .values()
            .filter_map(|obj| obj.as_stream().ok())
            .find(|s| s.content.windows(19).any(|w| w == b"searchable original"))
            .expect("imported content");
        let bbox = form.dict.get(b"BBox").expect("bbox").as_array().expect("array");
        assert_eq!(bbox.iter().map(|n| n.as_float().expect("number")).collect::<Vec<_>>(), vec![10.0, 20.0, 90.0, 80.0]);
        let matrix = form.dict.get(b"Matrix").expect("matrix").as_array().expect("array");
        assert!((matrix[1].as_float().expect("number") + 1.0 / 80.0).abs() < 1e-6);
        assert!((matrix[2].as_float().expect("number") - 1.0 / 60.0).abs() < 1e-6);
    }

    #[test]
    fn only_complete_printout_sets_are_exported_and_existing_pdfs_are_preserved() {
        let t = TempDir::new("pdf-annotations");
        let mut session = Session::new(&t.path().join("notebooks"), Settings::at(t.path().join("settings.toml"))).expect("session");
        let sample = crate::sample::create_sample(&mut session, None).expect("sample");
        let dir = &sample.md_page;
        let sources = ["assets/handout.pdf.printout-001.png", "assets/handout.pdf.printout-002.png"];
        fs::create_dir_all(dir.join("assets")).expect("assets");
        let sheets: Vec<_> = sources.iter().map(|src| Sheet { src: src.to_string(), x: 0.0, y: 20.0, width: 150.0, height: 200.0 }).collect();
        let body = format!("![A]({})\n\n![B]({})\n", sources[0], sources[1]);
        page::save_body(dir, &body).expect("save");
        let mut p: Params = [("path".into(), dir.to_string_lossy().to_string()), ("sheets".into(), json!([sheets[0]]).to_string())].into();
        assert!(session.run("page.annotated_pdf", &p).is_err());
        p.insert("sheets".into(), json!(sheets).to_string());
        assert!(session.run("page.annotated_pdf", &p).is_err());
        for src in sources {
            image::RgbImage::from_pixel(100, 140, image::Rgb([242, 244, 249])).save(dir.join(src)).expect("write PNG");
        }
        let existing = session.root().join("Annotated-001.pdf");
        fs::write(&existing, b"previous export").expect("prior export");
        let Output::Path(out) = session.run("page.annotated_pdf", &p).expect("export") else { panic!("expected a path") };
        assert_eq!(fs::read(&existing).expect("preserved"), b"previous export");
        assert_eq!(out.file_name().and_then(|n| n.to_str()), Some("Annotated-002.pdf"));
        let data = fs::read(&out).expect("exported pdf");
        assert!(data.starts_with(b"%PDF-"));
        assert!(data.ends_with(b"%%EOF\n"));
        assert!(data.windows(8).any(|w| w == b"/Count 2"));
        assert_eq!(page::load_page(dir).expect("original page").body.trim(), body.trim());
        let mut reordered = sheets.clone();
        reordered.reverse();
        p.insert("sheets".into(), json!(reordered).to_string());
        assert!(session.run("page.annotated_pdf", &p).is_ok(), "a complete reordered set is accepted");
        p.insert("sheets".into(), json!([sheets[0], sheets[0]]).to_string());
        assert!(session.run("page.annotated_pdf", &p).is_err(), "duplicates do not replace a missing sheet");
        p.insert("sheets".into(), json!(sheets).to_string());
        assert!(asset(dir, "assets/../handout.pdf.printout-001.png").is_err());
        fs::write(dir.join(sources[1]), b"corrupt").expect("unreadable printout");
        assert!(session.run("page.annotated_pdf", &p).is_err());
        assert!(!session.root().join("Annotated-004.pdf").exists(), "no partial output");
    }
}
