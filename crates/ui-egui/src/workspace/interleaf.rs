//! Blank printout sheets are separate canvas objects; their filenames retain reading order.
use super::*;
use ::std::io;
use nocturne_engine::annotated_pdf::Sheet;
use sha2::{Digest, Sha256};

fn source_hash(src: &str) -> String {
    format!("{:x}", Sha256::digest(src.as_bytes()))
}

fn leaf_parent(src: &str) -> Option<(&str, u64)> {
    let name = src.strip_prefix("assets/leaf-")?.strip_suffix(".printout-001.png")?;
    let (hash, seq) = name.rsplit_once('-')?;
    if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
        return None;
    }
    Some((hash, seq.parse().ok()?))
}

/// Place each writing sheet immediately after its parent, recursively. Missing parents and
/// malformed names retain their relative order; no sheet is discarded, even for cyclic input.
pub(super) fn reading_order(sheets: &mut [Sheet]) {
    let original = sheets.to_vec();
    let hashes: Vec<_> = original.iter().map(|s| source_hash(&s.src)).collect();
    let parents: Vec<_> = original.iter().map(|s| leaf_parent(&s.src)).collect();
    let mut seen = vec![false; original.len()];
    let mut ordered = Vec::with_capacity(original.len());
    fn visit(i: usize, original: &[Sheet], hashes: &[String], parents: &[Option<(&str, u64)>], seen: &mut [bool], out: &mut Vec<Sheet>) {
        if seen[i] {
            return;
        }
        seen[i] = true;
        out.push(original[i].clone());
        let mut children: Vec<_> =
            parents.iter().enumerate().filter_map(|(j, p)| p.filter(|(hash, _)| *hash == hashes[i]).map(|(_, seq)| (j, seq))).collect();
        // A later insertion after the same parent precedes its older siblings.
        children.sort_by_key(|(_, seq)| std::cmp::Reverse(*seq));
        for (j, _) in children {
            visit(j, original, hashes, parents, seen, out);
        }
    }
    for i in 0..original.len() {
        let has_parent = parents[i].is_some_and(|(hash, _)| hashes.iter().any(|h| h == hash));
        if !has_parent {
            visit(i, &original, &hashes, &parents, &mut seen, &mut ordered);
        }
    }
    for i in 0..original.len() {
        visit(i, &original, &hashes, &parents, &mut seen, &mut ordered);
    }
    sheets.clone_from_slice(&ordered);
}

fn create_blank(dir: &Path, sheet: &Sheet) -> io::Result<String> {
    let assets = dir.join("assets");
    std::fs::create_dir_all(&assets)?;
    let invalid = || io::Error::other("invalid printout path");
    let name = sheet.src.strip_prefix("assets/").filter(|s| !s.contains(['/', ':', '\\'])).ok_or_else(invalid)?;
    if assets.canonicalize()? != dir.canonicalize()?.join("assets") || assets.join(name).is_symlink() {
        return Err(invalid());
    }
    // Match the source raster resolution, bounded to keep an unusually large source from
    // allocating an unbounded blank image. The canvas size remains in page points.
    let source = dir.join(&sheet.src);
    let (w, h) = image::image_dimensions(source).map_err(io::Error::other)?;
    if w == 0 || h == 0 {
        return Err(io::Error::other("empty printout image"));
    }
    let factor = (4096.0_f64 / f64::from(w.max(h))).min(1.0);
    let w = (f64::from(w) * factor).round().max(1.0) as u32;
    let h = (f64::from(h) * factor).round().max(1.0) as u32;
    let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([255, 255, 255])));
    let hash = source_hash(&sheet.src);
    for seq in 0..u64::MAX {
        let name = format!("leaf-{hash}-{seq}.printout-001.png");
        let path = assets.join(&name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(error) = image.write_to(&mut file, image::ImageFormat::Png) {
                    drop(file);
                    let _ = std::fs::remove_file(path);
                    return Err(io::Error::other(error));
                }
                return Ok(format!("assets/{name}"));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("no available writing sheet name"))
}

impl NocturneApp {
    pub(super) fn insert_writing_sheet(&mut self, sheet: &Sheet) {
        let Some(ed) = self.editor.as_ref().filter(|ed| ed.writable) else { return };
        if !sheet.width.is_finite()
            || !sheet.height.is_finite()
            || sheet.width <= 0.0
            || sheet.height <= 0.0
            || !ed.blocks.iter().any(|b| matches!(b, Block::Image { src, .. } if src == &sheet.src))
        {
            return;
        }
        let dir = ed.dir.clone();
        let format = ed.format;
        let src = match create_blank(&dir, sheet) {
            Ok(src) => src,
            Err(error) => {
                self.complain(&crate::i18n::format_message_id("ui.pdf_leaf_error", &[("error", &error.to_string())]));
                return;
            }
        };
        self.workspace.jump_after_load = Some((dir, src.clone()));
        let block = Block::Image { alt: tl_id!("ui.pdf_leaf").into(), src, width: Some(sheet.width), height: Some(sheet.height) };
        let text = nocturne_formats::boxes::write(format, &[block], None);
        let ink_bottom = self.pad.as_ref().and_then(Pad::bounds).map(|b| b[3]);
        if let (Some(ed), Some(ink_bottom)) = (self.editor.as_mut(), ink_bottom) {
            ed.content_bottom = Some(ed.content_bottom.unwrap_or(0.0).max(ink_bottom));
        }
        self.insert_in_own_container(&text);
        self.save_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sheet(src: &str) -> Sheet {
        Sheet { src: src.into(), x: 0.0, y: 0.0, width: 100.0, height: 100.0 }
    }
    fn leaf(parent: &str, seq: u64) -> String {
        format!("assets/leaf-{}-{seq}.printout-001.png", source_hash(parent))
    }
    #[test]
    fn reading_order_handles_siblings_and_nested_sheets() {
        let a = "assets/a.printout-001.png";
        let b = "assets/a.printout-002.png";
        let one = leaf(a, 0);
        let two = leaf(a, 1);
        let nested = leaf(&two, 0);
        let mut sheets = vec![sheet(a), sheet(b), sheet(&one), sheet(&nested), sheet(&two)];
        reading_order(&mut sheets);
        assert_eq!(sheets.iter().map(|s| s.src.as_str()).collect::<Vec<_>>(), vec![a, &two, &nested, &one, b]);
    }
    #[test]
    fn app_inserts_and_saves_an_independent_writing_sheet() {
        let temp = nocturne_store::testing::TempDir::new("interleaf-page");
        let settings = nocturne_store::Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("settings");
        let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample");
        let dir = &sample.md_page;
        let src = "assets/source.printout-001.png";
        std::fs::create_dir_all(dir.join("assets")).expect("assets");
        image::RgbImage::from_pixel(100, 140, image::Rgb([7, 8, 9])).save(dir.join(src)).expect("printout");
        let mut app = NocturneApp::new(session);
        app.open_path(&dir.to_string_lossy());
        app.insert_in_own_container(&snippets::printout_page(PageFormat::Cmgfm, src, 1));
        let original = app.editor.as_ref().expect("editor").blocks.clone();
        app.insert_writing_sheet(&Sheet { src: src.into(), x: 0.0, y: 0.0, width: 100.0, height: 140.0 });
        let ed = app.editor.as_ref().expect("editor");
        assert_eq!(&ed.blocks[..original.len()], &original);
        let Block::Image { src: leaf, width, height, .. } = ed.blocks.last().expect("leaf") else { panic!("expected image") };
        assert_eq!((*width, *height), (Some(100.0), Some(140.0)));
        assert!(dir.join(leaf).is_file());
        let saved = nocturne_store::page::load_page(dir).expect("saved page");
        let blocks = nocturne_formats::boxes::read(saved.format, &saved.body).0;
        assert!(blocks.iter().any(|b| matches!(b, Block::Image { src, .. } if src == leaf)));
    }

    #[test]
    fn blank_assets_are_unique_and_real_pngs() {
        let temp = nocturne_store::testing::TempDir::new("interleaf");
        std::fs::create_dir(temp.path().join("assets")).expect("assets");
        let source = "assets/source.printout-001.png";
        image::RgbImage::from_pixel(100, 140, image::Rgb([2, 3, 4])).save(temp.path().join(source)).expect("source image");
        let first = create_blank(temp.path(), &sheet(source)).expect("first blank");
        let second = create_blank(temp.path(), &sheet(source)).expect("second blank");
        assert_ne!(first, second);
        let image = image::open(temp.path().join(first)).expect("read blank").into_rgb8();
        assert_eq!(image.dimensions(), (100, 140));
        assert!(image.pixels().all(|p| p.0 == [255, 255, 255]));
    }
}
