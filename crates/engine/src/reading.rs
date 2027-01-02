//! Search only human-confirmed ink captions and text in referenced PDF pages.
//! Reading a notebook never sends its pages to an OCR service.
use crate::{EngineError, Output, Params, Session, commands::req};
use nocturne_formats::{Block, boxes, equations};
use nocturne_store::{page, tree};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReadingPage {
    pub src: String,
    pub number: u32,
    pub text: String,
    pub headings: Vec<String>,
    /// Key binds each character range to an exact text revision and notebook page.
    pub key: String,
    pub highlights: Vec<[usize; 2]>,
}

#[derive(Default)]
struct Extract {
    stamp: Option<(u64, SystemTime)>,
    digest: Option<[u8; 32]>,
    pages: HashMap<u32, String>,
    outline: HashMap<u32, Vec<String>>,
}

/// Retain extracted text, never PDF objects or page images. Bound the total cache
/// and re-check file stamps even when a Drive update kept the same page ID.
#[derive(Default)]
pub(crate) struct PdfCache(HashMap<PathBuf, Extract>);

const PNG_HEADER: usize = 33;
const MARK: &[u8; 4] = b"noCt";

/// Add the digest of the bytes Hayro actually rendered in a private ancillary
/// PNG chunk immediately following IHDR. Ordinary image viewers ignore it.
pub fn stamp_printout(png: &mut Vec<u8>, digest: &[u8; 32]) {
    if png.len() < PNG_HEADER || png.get(12..16) != Some(b"IHDR") {
        return;
    }
    let mut chunk = Vec::with_capacity(44);
    chunk.extend(32_u32.to_be_bytes());
    chunk.extend(MARK);
    chunk.extend(digest);
    let mut crc = flate2::Crc::new();
    crc.update(&chunk[4..]);
    chunk.extend(crc.sum().to_be_bytes());
    png.splice(PNG_HEADER..PNG_HEADER, chunk);
}

pub(crate) fn source_digest(path: &Path) -> Option<[u8; 32]> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path).ok()?.take(64 * 1024 * 1024 + 1);
    let mut hash = Sha256::new();
    if std::io::copy(&mut file, &mut hash).ok()? > 64 * 1024 * 1024 {
        return None;
    }
    Some(hash.finalize().into())
}

pub(crate) fn matches_printout(folder: &Path, src: &str, hash: &[u8; 32]) -> bool {
    use std::io::Read as _;
    let file = folder.join(src);
    if file.is_symlink() {
        return false;
    }
    let mut header = [0u8; PNG_HEADER + 44];
    if let Ok(mut image) = std::fs::File::open(&file)
        && image.read_exact(&mut header).is_ok()
        && &header[PNG_HEADER + 4..PNG_HEADER + 8] == MARK
    {
        return &header[PNG_HEADER + 8..PNG_HEADER + 40] == hash;
    }
    // Older versions generated unmarked PNGs. Only prefer the legacy PDF
    // when it has not been modified since this sheet was rendered.
    let modified = |path: &Path| path.metadata().ok()?.modified().ok();
    if let Some((original, _)) = original_page(folder, src)
        && let (Some(pdf), Some(png)) = (modified(&original), modified(&file))
    {
        return pdf <= png;
    }
    true
}

pub(crate) fn original_page(folder: &Path, src: &str) -> Option<(PathBuf, u32)> {
    let (base, num) = src.strip_prefix("assets/")?.rsplit_once(".printout-")?;
    if base.contains(['/', '\\', ':']) || !base.to_ascii_lowercase().ends_with(".pdf") {
        return None;
    }
    let number = num.strip_suffix(".png")?.parse::<u32>().ok().filter(|n| *n > 0)?;
    let path = folder.join("assets").join(base);
    if path.canonicalize().ok()? != folder.canonicalize().ok()?.join("assets").join(base) || !path.is_file() {
        return None;
    }
    Some((path, number))
}

/// Text extraction and standalone Forms do not apply optional-content visibility.
/// Keep the rendered sheet when an original could expose hidden layers.
pub(crate) fn supports_original(pdf: &lopdf::Document) -> bool {
    // lopdf can open an encrypted file with an empty user password and
    // remove /Encrypt. Do not copy its resources or index its text either.
    !pdf.is_encrypted() && !pdf.was_encrypted() && pdf.catalog().is_ok_and(|root| root.get(b"OCProperties").is_err())
}

impl Extract {
    fn load(path: &Path, stamp: Option<(u64, SystemTime)>) -> Self {
        let mut result = Self { stamp, ..Self::default() };
        if !stamp.is_some_and(|(len, _)| len <= 64 * 1024 * 1024) {
            return result;
        }
        result.digest = source_digest(path);
        let Ok(pdf) = lopdf::Document::load(path) else { return result };
        if !supports_original(&pdf) {
            return result;
        }
        if let Ok(toc) = pdf.get_toc() {
            for row in toc.toc.into_iter().take(4000) {
                if let Ok(page) = u32::try_from(row.page) {
                    result.outline.entry(page).or_default().push(row.title.chars().take(320).collect());
                }
            }
        }
        let mut remaining = 4 * 1024 * 1024;
        for (page, _) in pdf.get_pages().into_iter().take(2000) {
            if remaining == 0 {
                break;
            }
            let mut text = String::new();
            for chunk in pdf.extract_text_chunks(&[page]).into_iter().flatten() {
                let capacity = remaining.min(128 * 1024usize);
                if text.len() + chunk.len() > capacity {
                    text.extend(chunk.chars().take((capacity - text.len()) / 4));
                    break;
                }
                text.push_str(&chunk);
            }
            remaining -= text.len();
            result.pages.insert(page, text.trim().to_owned());
        }
        result
    }
}

impl PdfCache {
    fn page(&mut self, folder: &Path, src: &str) -> Option<ReadingPage> {
        let (path, number) = original_page(folder, src)?;
        let stamp = path.metadata().ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
        if !self.0.get(&path).is_some_and(|entry| entry.stamp == stamp) {
            if self.0.len() >= 8 {
                self.0.clear();
            }
            let entry = std::panic::catch_unwind(|| Extract::load(&path, stamp)).unwrap_or_default();
            self.0.insert(path.clone(), entry);
        }
        let entry = self.0.get(&path)?;
        if !matches_printout(folder, src, entry.digest.as_ref()?) {
            return None;
        }
        Some(ReadingPage {
            src: src.to_owned(),
            number,
            key: String::new(),
            highlights: Vec::new(),
            text: entry.pages.get(&number).cloned().unwrap_or_default(),
            headings: entry.outline.get(&number).cloned().unwrap_or_default(),
        })
    }
}

type Highlights = BTreeMap<String, Vec<[usize; 2]>>;

fn highlights(s: &Session) -> Result<Highlights, EngineError> {
    let Some(raw) = s.settings.get("pdf_highlights").filter(|v| !v.is_empty()) else { return Ok(Highlights::new()) };
    serde_json::from_str(&raw).map_err(|_| EngineError::BadParam("could not read the PDF highlight index".into()))
}

/// Use the same revision and range checks as the reader, even if it has never
/// been opened in this session. Skip PDF extraction when no highlights exist.
pub(crate) fn marked_pages(s: &mut Session, p: &Params) -> Result<HashMap<String, ReadingPage>, EngineError> {
    let marks = highlights(s)?;
    if marks.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(pages_with_marks(s, p, &marks)?.into_iter().filter(|page| !page.highlights.is_empty()).map(|page| (page.src.clone(), page)).collect())
}

fn reading_pages(s: &mut Session, p: &Params) -> Result<Vec<ReadingPage>, EngineError> {
    // Keep reading available if the preference is damaged. Editing and
    // annotated export must never treat an unreadable index as an empty one.
    let marks = highlights(s).unwrap_or_default();
    pages_with_marks(s, p, &marks)
}

fn pages_with_marks(s: &mut Session, p: &Params, marks: &Highlights) -> Result<Vec<ReadingPage>, EngineError> {
    let folder = s.resolve(req(p, "path")?)?;
    let doc = page::load_page(&folder)?;
    let id = tree::read_node(&folder).filter(|n| !n.id.is_empty()).ok_or_else(|| EngineError::BadParam("a saved page is required".into()))?.id;
    let mut pages = Vec::new();
    for block in boxes::read(doc.format, &doc.body).0 {
        if let Block::Image { src, .. } = block
            && let Some(mut data) = s.pdf_text.page(&folder, &src)
        {
            let hash = Sha256::new().chain_update(&id).chain_update([0]).chain_update(&src).chain_update([0]).chain_update(&data.text);
            data.key = format!("{:x}", hash.finalize());
            if let Some(ranges) = marks.get(&data.key) {
                let length = data.text.chars().count();
                data.highlights = ranges.iter().copied().filter(|[a, b]| a < b && *b <= length).collect();
            }
            pages.push(data);
        }
    }
    Ok(pages)
}

pub(crate) fn read(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    Ok(Output::Json(serde_json::json!(reading_pages(s, p)?)))
}

/// Character offsets live on this device. No passages are copied into preferences.
pub(crate) fn highlight(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let invalid = || EngineError::BadParam("select text from the current PDF page".into());
    let key = req(p, "key")?;
    let mut all = highlights(s)?;
    let data = pages_with_marks(s, p, &all)?.into_iter().find(|r| r.key == key).ok_or_else(invalid)?;
    let mut spans = data.highlights;
    let remove = super::commands::parse_opt_bool(p, "remove")? == Some(true);
    if super::commands::parse_opt_bool(p, "clear")? == Some(true) {
        if remove || p.contains_key("start") || p.contains_key("end") {
            return Err(invalid());
        }
        spans.clear();
    } else {
        let start = req(p, "start")?.parse::<usize>().map_err(|_| invalid())?;
        let end = req(p, "end")?.parse::<usize>().map_err(|_| invalid())?;
        if end <= start || end > data.text.chars().count() {
            return Err(invalid());
        }
        if remove {
            // A selection may cross gaps or split a single existing mark.
            spans = spans.into_iter().flat_map(|[a, b]| [[a, b.min(start)], [a.max(end), b]]).filter(|[a, b]| a < b).collect();
        } else {
            spans.push([start, end]);
            spans.sort_unstable();
            let mut merged: Vec<[usize; 2]> = Vec::new();
            for [a, b] in spans {
                if let Some(last) = merged.last_mut().filter(|last| last[1] >= a) {
                    last[1] = last[1].max(b);
                } else {
                    merged.push([a, b]);
                }
            }
            spans = merged;
        }
    }
    if spans.is_empty() {
        all.remove(key);
    } else {
        all.insert(key.to_owned(), spans.clone());
    }
    let raw = serde_json::to_string(&all).map_err(|e| EngineError::BadParam(e.to_string()))?;
    if raw.len() > 2 * 1024 * 1024 {
        return Err(EngineError::BadParam("PDF highlight index is full".to_owned()));
    }
    s.settings.set("pdf_highlights", &raw)?;
    Ok(Output::Json(serde_json::json!(spans)))
}

#[derive(Serialize, Deserialize)]
struct Caption {
    strokes: Vec<String>,
    text: String,
}

type Captions = BTreeMap<String, Vec<Caption>>;
fn index(s: &Session) -> Captions {
    s.settings.get("searchable_ink").and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

pub fn has_ink_captions(s: &Session, folder: &Path) -> bool {
    let Some(raw) = s.settings.get("searchable_ink") else { return false };
    tree::read_node(folder).is_some_and(|node| !node.id.is_empty() && raw.contains(&node.id))
}

fn stroke_keys(folder: &Path) -> Option<Vec<String>> {
    let file = folder.join("ink.svg");
    if file.is_symlink() {
        return None;
    }
    let (drawing, 0) = nocturne_ink::svg::read(&std::fs::read_to_string(file).ok()?).ok()? else { return None };
    Some(
        drawing
            .strokes
            .iter()
            .map(|stroke| {
                let mut hash = Sha256::new();
                hash.update(stroke.tool.id().as_bytes());
                for point in stroke.dabs.iter() {
                    hash.update(point.x.to_le_bytes());
                    hash.update(point.y.to_le_bytes());
                }
                format!("{:x}", hash.finalize())
            })
            .collect(),
    )
}

pub(crate) fn index_ink(s: &mut Session, p: &Params) -> Result<Output, EngineError> {
    let folder = s.resolve(req(p, "path")?)?;
    let id = tree::read_node(&folder)
        .filter(|n| !n.id.is_empty() && n.kind == nocturne_model::NodeKind::Page)
        .ok_or_else(|| EngineError::BadParam("a saved page is required".into()))?
        .id;
    let mut all = index(s);
    if super::commands::parse_opt_bool(p, "clear")? == Some(true) {
        all.remove(&id);
    } else {
        let invalid = || EngineError::BadParam("select saved strokes and enter up to 16 KiB of text".into());
        let keys = stroke_keys(&folder).ok_or_else(invalid)?;
        let text = req(p, "text")?.trim();
        let indices: Vec<usize> = serde_json::from_str(req(p, "strokes")?).map_err(|_| invalid())?;
        if indices.is_empty() || indices.len() > 1024 || text.is_empty() || text.len() > 16384 {
            return Err(invalid());
        }
        let mut strokes = indices.iter().map(|i| keys.get(*i).cloned()).collect::<Option<Vec<_>>>().ok_or_else(invalid)?;
        strokes.sort();
        let entries = all.entry(id).or_default();
        entries.retain(|c| c.strokes != strokes && c.strokes.iter().all(|k| keys.contains(k)));
        entries.push(Caption { strokes, text: text.to_owned() });
    }
    let raw = serde_json::to_string(&all).map_err(|err| EngineError::BadParam(err.to_string()))?;
    if raw.len() > 4 * 1024 * 1024 {
        return Err(EngineError::BadParam("ink search index is full".to_owned()));
    }
    s.settings.set("searchable_ink", &raw)?;
    Ok(Output::None)
}

pub(crate) fn search(s: &mut Session, query: &str, limit: usize) -> Vec<nocturne_store::search::Hit> {
    let captions = index(s);
    let root = s.root().to_path_buf();
    let extra = s.opened_elsewhere().to_vec();
    nocturne_store::search::search_with(&root, &extra, query, limit, |dir, page| {
        let mut more = String::new();
        if !captions.is_empty()
            && let Some(node) = tree::read_node(dir)
            && let Some(entries) = captions.get(&node.id)
            && let Some(keys) = stroke_keys(dir)
        {
            let keys = keys.into_iter().collect::<std::collections::HashSet<_>>();
            for entry in entries.iter().filter(|c| c.strokes.iter().all(|k| keys.contains(k))) {
                more.push_str(&entry.text);
                more.push(' ');
            }
        }
        if page.body.contains(".printout-") || page.body.contains("$$") || page.body.contains("math") {
            let blocks = boxes::read(page.format, &page.body).0;
            for equation in equations::list(&blocks) {
                more.push_str(equation.tex);
                more.push(' ');
                more.push_str(equation.label.unwrap_or_default());
                more.push(' ');
            }
            for block in blocks {
                if let Block::Image { src, .. } = block
                    && let Some(data) = s.pdf_text.page(dir, &src)
                {
                    more.push_str(&data.headings.join(" "));
                    more.push(' ');
                    more.push_str(&data.text);
                    more.push(' ');
                }
            }
        }
        more
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{Document, Object, Stream, dictionary};
    use nocturne_ink::{Dab, Rgb, Stroke, Tool};
    use nocturne_store::{Settings, testing::TempDir};
    use std::fs;

    fn fixture(t: &TempDir) -> (Session, PathBuf, Params) {
        let mut s = Session::new(&t.path().join("notebooks"), Settings::at(t.path().join("settings.toml"))).expect("session");
        let page = crate::sample::create_sample(&mut s, None).expect("sample").md_page;
        let args = [("path".into(), page.to_string_lossy().to_string())].into();
        (s, page, args)
    }

    #[test]
    fn encrypted_printouts_stay_raster_even_when_opened_without_a_prompt() {
        use lopdf::{EncryptionState, EncryptionVersion, Permissions, StringFormat};
        let mut doc = Document::with_version("1.6");
        let pages = doc.add_object(dictionary! { "Type" => "Pages", "Kids" => Vec::<Object>::new(), "Count" => 0 });
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", root);
        doc.trailer.set("ID", vec![Object::String(vec![1; 16], StringFormat::Hexadecimal); 2]);
        assert!(supports_original(&doc));
        let state = EncryptionState::try_from(EncryptionVersion::V2 {
            document: &doc,
            owner_password: "owner",
            user_password: "",
            key_length: 128,
            permissions: Permissions::PRINTABLE,
        })
        .unwrap();
        doc.encrypt(&state).unwrap();
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        let opened = Document::load_mem(&bytes).unwrap();
        assert!(opened.was_encrypted());
        assert!(!supports_original(&opened));
    }

    #[test]
    fn marked_png_is_still_decodable_and_rejects_a_different_original() {
        let t = TempDir::new("source-match");
        let src = "assets/course.pdf.printout-001.png";
        fs::create_dir_all(t.path().join("assets")).expect("dir");
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(4, 4).write_to(&mut png, image::ImageFormat::Png).expect("encode");
        stamp_printout(png.get_mut(), &[5; 32]);
        assert!(image::load_from_memory(png.get_ref()).is_ok());
        fs::write(t.path().join(src), png.into_inner()).expect("write");
        assert!(matches_printout(t.path(), src, &[5; 32]));
        assert!(!matches_printout(t.path(), src, &[6; 32]));
    }

    #[test]
    fn only_confirmed_live_ink_is_searchable() {
        let t = TempDir::new("search-ink");
        let (mut s, page, mut args) = fixture(&t);
        let mut stroke = Stroke::new(Tool::Pen, Rgb(1, 2, 3), 2.0);
        stroke.add(Dab::new(25.0, 12.0, 1.0));
        stroke.add(Dab::new(26.0, 14.0, 1.0));
        let mut other = Stroke::new(Tool::Pen, Rgb(1, 2, 3), 2.0);
        other.add(Dab::new(42.0, 19.0, 1.0));
        other.add(Dab::new(41.0, 20.0, 1.0));
        let save = |strokes: &[Stroke]| fs::write(page.join("ink.svg"), nocturne_ink::svg::write_selection(strokes)).expect("ink");
        save(std::slice::from_ref(&stroke));
        args.insert("text".into(), "Noetherian rings".into());
        args.insert("strokes".into(), "[0]".into());
        let search = |s: &mut Session| {
            let Output::Hits(hits) = s.run("search.query", &[("q".into(), "Noetherian".into())].into()).expect("search") else { panic!("hits") };
            hits.len()
        };
        assert_eq!(search(&mut s), 0);
        s.run("page.index_ink", &args).expect("index");
        assert_eq!(search(&mut s), 1);
        save(&[other.clone(), stroke.clone()]);
        assert_eq!(search(&mut s), 1);
        save(&[other]);
        assert_eq!(search(&mut s), 0);
        save(&[stroke]);
        args.insert("clear".into(), "true".into());
        s.run("page.index_ink", &args).expect("forget");
        assert_eq!(search(&mut s), 0);
    }

    #[test]
    fn searchable_original_text_and_per_revision_highlights() {
        let t = TempDir::new("search-pdf");
        let (mut s, page, mut args) = fixture(&t);
        let file = page.join("assets/print.pdf");
        fs::create_dir_all(file.parent().expect("folder")).expect("assets");
        let mut pdf = Document::with_version("1.6");
        let pages = pdf.new_object_id();
        let content = pdf.add_object(Stream::new(dictionary! {}, b"BT /F1 14 Tf 10 40 Td (Photometry example) Tj ET".to_vec()));
        let id = pdf.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"MediaBox"=>vec![0.into(),0.into(),140.into(),60.into()],"Contents"=>content,"Resources"=>dictionary!{"Font"=>dictionary!{"F1"=>dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"}}}});
        pdf.objects.insert(pages, Object::Dictionary(dictionary! {"Type"=>"Pages","Kids"=>vec![id.into()],"Count"=>1}));
        let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        pdf.trailer.set("Root", catalog);
        pdf.save(&file).expect("write pdf");
        page::save_body(&page, "![Sheet](assets/print.pdf.printout-001.png)\n").expect("save");
        let data = reading_pages(&mut s, &args).expect("read").remove(0);
        assert!(data.text.contains("Photometry"));
        assert_eq!(search(&mut s, "photometry", 3).len(), 1);
        args.insert("key".into(), data.key);
        for (start, end) in [(0, 5), (3, 10)] {
            args.insert("start".into(), start.to_string());
            args.insert("end".into(), end.to_string());
            s.run("page.pdf_highlight", &args).expect("mark");
        }
        assert_eq!(reading_pages(&mut s, &args).expect("read")[0].highlights, vec![[0, 10]]);
        args.insert("remove".into(), "true".into());
        args.insert("end".into(), "6".into());
        s.run("page.pdf_highlight", &args).expect("split one mark");
        assert_eq!(reading_pages(&mut s, &args).expect("read")[0].highlights, vec![[0, 3], [6, 10]]);
        args.insert("clear".into(), "true".into());
        assert!(s.run("page.pdf_highlight", &args).is_err());
        args.remove("remove");
        assert!(s.run("page.pdf_highlight", &args).is_err(), "a range may not erase the whole sheet");
        assert_eq!(reading_pages(&mut s, &args).expect("read")[0].highlights, vec![[0, 3], [6, 10]]);
        let intact = s.settings.get("pdf_highlights").expect("marks");
        args.remove("start");
        args.remove("end");
        s.settings.set("pdf_highlights", "{broken").expect("damaged index");
        assert!(s.run("page.pdf_highlight", &args).is_err());
        assert_eq!(s.settings.get("pdf_highlights").as_deref(), Some("{broken"));
        assert!(marked_pages(&mut s, &args).is_err());
        assert!(reading_pages(&mut s, &args).expect("read")[0].text.contains("Photometry"));
        s.settings.set("pdf_highlights", &intact).expect("restore");
        s.run("page.pdf_highlight", &args).expect("explicit clear");
        assert!(reading_pages(&mut s, &args).expect("read")[0].highlights.is_empty());
        s.settings.set("pdf_highlights", &intact).expect("restore");
        args.insert("remove".into(), "true".into());
        args.remove("clear");
        args.insert("start".into(), "2".into());
        args.insert("end".into(), "8".into());
        s.run("page.pdf_highlight", &args).expect("erase across marks");
        assert_eq!(reading_pages(&mut s, &args).expect("read")[0].highlights, vec![[0, 2], [8, 10]]);
        args.insert("end".into(), "5000".into());
        assert!(s.run("page.pdf_highlight", &args).is_err());
        assert!(original_page(&page, "assets/../print.pdf.printout-001.png").is_none());
        let layer = pdf.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("Private") });
        pdf.get_dictionary_mut(catalog).unwrap().set(
            "OCProperties",
            dictionary! {
                "OCGs" => vec![Object::Reference(layer)], "D" => dictionary! { "OFF" => vec![Object::Reference(layer)] },
            },
        );
        pdf.save(&file).expect("layered original");
        assert!(!supports_original(&pdf));
        assert!(search(&mut s, "photometry", 3).is_empty());
        fs::write(file, b"replacement").expect("change source");
        assert!(reading_pages(&mut s, &args).expect("read")[0].highlights.is_empty());
        assert!(search(&mut s, "photometry", 3).is_empty());
    }
}
