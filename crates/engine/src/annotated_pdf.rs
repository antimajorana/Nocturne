//! Export a page's printouts with their ink. The original, rendered images and editable
//! strokes are never changed. The UI supplies the actual printout frames in page points,
//! independent of viewport pan, scrolling, interface scale and page zoom.
use crate::{EngineError, Output, Params, Session, commands::req};
use flate2::{Compression, write::ZlibEncoder};
use nocturne_formats::Block;
use nocturne_ink::{Stroke, Tool};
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

impl Sheet {
    fn valid(&self) -> bool {
        self.x.abs() <= 1.0e6 && self.y.abs() <= 1.0e6 && (1.0..=1.0e5).contains(&self.width) && (1.0..=1.0e5).contains(&self.height)
    }
}

/// Limit every asset to a printout PNG actually linked on this page, in document order.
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
    let sheets: Vec<Sheet> = serde_json::from_str(req(p, "sheets")?).map_err(|e| EngineError::BadParam(e.to_string()))?;
    let margin = p
        .get("margin")
        .map_or("20", String::as_str)
        .parse::<u16>()
        .ok()
        .filter(|n| *n <= 100)
        .ok_or_else(|| EngineError::BadParam("margin must be 0–100 percent".into()))?;
    let page = page::load_page(&folder)?;
    let blocks = nocturne_formats::boxes::read(page.format, &page.body).0;
    let names = blocks.iter().filter_map(|b| match b {
        Block::Image { src, .. } if printout_name(src) => Some(src.as_str()),
        _ => None,
    });
    if sheets.is_empty() || sheets.iter().any(|sheet| !sheet.valid()) || !names.eq(sheets.iter().map(|sheet| sheet.src.as_str())) {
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
    // The local notebooks folder is visible from Files on iOS. Only create a new file.
    let (path, mut file) = create_output(s.root())?;
    if let Err(e) = write_pdf(&mut file, &sheets, &assets, &strokes, f32::from(margin) / 100.0).and_then(|()| file.sync_all()) {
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
fn content(sh: &Sheet, strokes: &[Stroke], margin: f32, scale: f32) -> io::Result<Vec<u8>> {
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
        let gs = if stroke.tool == Tool::Highlighter { "/Highlighter gs" } else { "" };
        writeln!(out, "q {gs} {:.4} {:.4} {:.4} rg", f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)?;
        for (index, (x, y)) in ring.into_iter().enumerate() {
            writeln!(out, "{:.3} {:.3} {}", (x - sh.x + extra) * scale, (sh.height - y + sh.y) * scale, if index == 0 { "m" } else { "l" })?;
        }
        writeln!(out, "h f Q")?;
    }
    out.finish()
}

fn write_pdf(file: &mut File, sheets: &[Sheet], paths: &[PathBuf], strokes: &[Stroke], margin: f32) -> io::Result<()> {
    use std::io::Seek;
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
        let body = content(sheet, strokes, margin, scale)?;
        object!();
        let id = offsets.len();
        writeln!(
            out,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] /Resources << /XObject << /Print {} 0 R >> /ExtGState << /Highlighter << /Type /ExtGState /ca 0.4 >> >> >> /Contents {} 0 R >>\nendobj",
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
        assert!(asset(dir, "assets/../handout.pdf.printout-001.png").is_err());
        fs::write(dir.join(sources[1]), b"corrupt").expect("unreadable printout");
        assert!(session.run("page.annotated_pdf", &p).is_err());
        assert!(!session.root().join("Annotated-003.pdf").exists(), "no partial output");
    }
}
