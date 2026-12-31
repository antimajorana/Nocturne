//! Portable excerpts use ordinary quote, picture and link blocks. The link encodes
//! the rendered sheet revision and selection so a replacement source is never used.

use super::*;
use ::std::cell::OnceCell;
use ::std::io::{Cursor, Read};
use egui::{ColorImage, TextureHandle};
use nocturne_formats::Span;
use sha2::{Digest, Sha256};

const FRAGMENT: &str = "pdf-excerpt=";
const MAX_SHEET_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SELECTION: usize = 32 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Region {
    Text { start: usize, end: usize, key: String },
    Figure([u16; 4]),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Locator {
    pub(super) src: String,
    revision: String,
    pub(super) region: Region,
}

#[derive(Clone)]
pub(super) struct Jump {
    pub(super) page: PathBuf,
    pub(super) locator: Locator,
}

pub(in crate::app) struct PdfExcerptPreview(Excerpt);

enum Excerpt {
    Text(String),
    Figure(Picture),
}

pub(super) struct Picture {
    image: ColorImage,
    texture: OnceCell<TextureHandle>,
}

pub(super) struct FigureSelection {
    src: String,
    revision: String,
    picture: Picture,
    drag_start: Option<egui::Pos2>,
    region: Option<[u16; 4]>,
}

pub(super) struct Clip {
    locator: Locator,
    excerpt: Excerpt,
}

pub(in crate::app) fn is_pdf_excerpt_link(href: &str) -> bool {
    href.split_once('#').is_some_and(|(_, fragment)| fragment.starts_with(FRAGMENT))
}

fn hex(bytes: &[u8]) -> String {
    use ::std::fmt::Write as _;
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(result, "{byte:02x}");
    }
    result
}

fn unhex(value: &str) -> Option<String> {
    if !value.is_ascii() || !value.len().is_multiple_of(2) || value.len() > 1024 {
        return None;
    }
    let bytes = (0..value.len()).step_by(2).map(|i| u8::from_str_radix(&value[i..i + 2], 16).ok()).collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

fn sheet_name(src: &str) -> Option<&str> {
    let name = src.strip_prefix("assets/")?;
    let (base, index) = name.rsplit_once(".printout-")?;
    if base.is_empty()
        || name.contains(['/', '\\', ':', '\0'])
        || name.contains("..")
        || !index.strip_suffix(".png")?.parse::<usize>().is_ok_and(|number| number > 0)
    {
        return None;
    }
    Some(name)
}

fn digest_string(value: &str) -> Option<String> {
    (value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| value.to_owned())
}

impl Locator {
    fn fragment(&self) -> String {
        let region = match &self.region {
            Region::Text { start, end, key } => format!("t:{start}:{end}:{key}"),
            Region::Figure([x0, y0, x1, y1]) => format!("f:{x0}:{y0}:{x1}:{y1}"),
        };
        format!("{FRAGMENT}{}:{}:{region}", hex(self.src.as_bytes()), self.revision)
    }

    fn from_link(href: &str) -> Option<Self> {
        let (_, fragment) = href.split_once('#')?;
        let mut parts = fragment.strip_prefix(FRAGMENT)?.split(':');
        let src = unhex(parts.next()?)?;
        sheet_name(&src)?;
        let revision = digest_string(parts.next()?)?;
        let region = match parts.next()? {
            "t" => {
                let start = parts.next()?.parse::<usize>().ok()?;
                let end = parts.next()?.parse::<usize>().ok()?;
                if end <= start || end - start > MAX_SELECTION {
                    return None;
                }
                Region::Text { start, end, key: digest_string(parts.next()?)? }
            }
            "f" => {
                let mut region = [0; 4];
                for value in &mut region {
                    *value = parts.next()?.parse().ok()?;
                }
                let [x0, y0, x1, y1] = region;
                if x0 >= x1 || y0 >= y1 {
                    return None;
                }
                Region::Figure(region)
            }
            _ => return None,
        };
        parts.next().is_none().then_some(Self { src, revision, region })
    }
}

/// Read only a regular rendered PNG owned by the source page, and prove that the note
/// still names the image before following the selection there.
fn read_sheet(path: &Path, src: &str) -> Option<Vec<u8>> {
    let name = sheet_name(src)?;
    let dir = path.join("assets");
    let file = dir.join(name);
    if dir.is_symlink() || file.is_symlink() || !file.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(file).ok()?.take(MAX_SHEET_BYTES + 1).read_to_end(&mut bytes).ok()?;
    ((bytes.len() as u64) <= MAX_SHEET_BYTES).then_some(bytes)
}

fn decode(bytes: &[u8]) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes));
    reader.set_format(image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

fn fraction(value: u16) -> f32 {
    f32::from(value) / f32::from(u16::MAX)
}

pub(super) fn region_bounds(rect: Rect, [x0, y0, x1, y1]: [u16; 4]) -> Rect {
    let point = |x, y| rect.min + vec2(rect.width() * fraction(x), rect.height() * fraction(y));
    Rect::from_min_max(point(x0, y0), point(x1, y1))
}

fn crop(image: &image::DynamicImage, region: [u16; 4]) -> image::DynamicImage {
    let (width, height) = (image.width(), image.height());
    let rect = region_bounds(Rect::from_min_size(egui::Pos2::ZERO, vec2(width as f32, height as f32)), region);
    let (left, top) = (rect.min.x.floor() as u32, rect.min.y.floor() as u32);
    let (right, bottom) = (rect.max.x.ceil() as u32, rect.max.y.ceil() as u32);
    image.crop_imm(left, top, right.min(width) - left, bottom.min(height) - top)
}

impl Picture {
    fn new(image: image::DynamicImage) -> Self {
        let image = image.into_rgba8();
        let size = [image.width() as usize, image.height() as usize];
        Self { image: ColorImage::from_rgba_unmultiplied(size, image.as_raw()), texture: OnceCell::new() }
    }

    fn show(&self, ui: &mut Ui, sense: egui::Sense) -> egui::Response {
        let texture = self.texture.get_or_init(|| ui.ctx().load_texture("pdf-excerpt", self.image.clone(), egui::TextureOptions::LINEAR));
        ui.add(egui::Image::new(texture).max_width(ui.available_width()).max_height(ui.ctx().content_rect().height() * 0.62).sense(sense))
    }

    fn png(&self) -> Option<Vec<u8>> {
        let size = self.image.size;
        let pixels: Vec<u8> = self.image.pixels.iter().flat_map(|pixel| pixel.to_srgba_unmultiplied()).collect();
        let image = image::RgbaImage::from_raw(size[0] as u32, size[1] as u32, pixels)?;
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
        Some(bytes.into_inner())
    }
}

impl PdfExcerptPreview {
    pub(in crate::app) fn show(&self, ui: &mut Ui) {
        match &self.0 {
            Excerpt::Text(text) => {
                ui.label(egui::RichText::new(text).size(17.0));
            }
            Excerpt::Figure(picture) => {
                picture.show(ui, egui::Sense::hover());
            }
        }
    }
}

impl FigureSelection {
    pub(super) fn load(path: &Path, src: &str) -> Option<Self> {
        let bytes = read_sheet(path, src)?;
        let revision = hex(&Sha256::digest(&bytes));
        let image = decode(&bytes)?;
        let picture = Picture::new(image.thumbnail(1280, 1280));
        Some(Self { src: src.to_owned(), revision, picture, drag_start: None, region: None })
    }

    pub(super) fn show(&mut self, ui: &mut Ui, tokens: &Tokens) {
        let response = self.picture.show(ui, egui::Sense::drag());
        if response.drag_started() {
            self.drag_start = ui.input(|input| input.pointer.press_origin());
            self.region = None;
        }
        if (response.dragged() || response.drag_stopped())
            && let (Some(start), Some(end)) = (self.drag_start, response.interact_pointer_pos())
        {
            self.region = selection(response.rect, start, end);
        }
        if let Some(region) = self.region {
            let rect = region_bounds(response.rect, region);
            ui.painter().rect_filled(rect, 0., tokens.accent.gamma_multiply(0.18));
            ui.painter().rect_stroke(rect, 0., egui::Stroke::new(2.0, tokens.accent), egui::StrokeKind::Inside);
        }
    }

    pub(super) fn selected(&self) -> bool {
        self.region.is_some()
    }

    pub(super) fn make_clip(&self, path: &Path) -> Option<Clip> {
        let region = self.region?;
        let bytes = read_sheet(path, &self.src)?;
        if hex(&Sha256::digest(&bytes)) != self.revision {
            return None;
        }
        let picture = Picture::new(crop(&decode(&bytes)?, region));
        let locator = Locator { src: self.src.clone(), revision: self.revision.clone(), region: Region::Figure(region) };
        Some(Clip { locator, excerpt: Excerpt::Figure(picture) })
    }
}

fn selection(area: Rect, start: egui::Pos2, end: egui::Pos2) -> Option<[u16; 4]> {
    let selected = Rect::from_two_pos(start, end).intersect(area);
    if selected.width() < 3. || selected.height() < 3. {
        return None;
    }
    let extent = f32::from(u16::MAX);
    let x = |p: f32| (((p - area.left()) / area.width()) * extent).round() as u16;
    let y = |p: f32| (((p - area.top()) / area.height()) * extent).round() as u16;
    Some([x(selected.left()), y(selected.top()), x(selected.right()), y(selected.bottom())])
}

impl Clip {
    pub(super) fn text(path: &Path, page: &nocturne_engine::reading::ReadingPage, [start, end]: [usize; 2]) -> Option<Self> {
        if end <= start || end - start > MAX_SELECTION || end > page.text.chars().count() {
            return None;
        }
        let text: String = page.text.chars().skip(start).take(end - start).collect();
        if text.trim().is_empty() {
            return None;
        }
        let revision = hex(&Sha256::digest(read_sheet(path, &page.src)?));
        let locator = Locator { src: page.src.clone(), revision, region: Region::Text { start, end, key: page.key.clone() } };
        Some(Self { locator, excerpt: Excerpt::Text(text) })
    }
}

impl NocturneApp {
    pub(in crate::app) fn pdf_excerpt_target(&mut self, dir: &Path, href: &str) -> Option<PdfExcerptPreview> {
        let locator = Locator::from_link(href)?;
        let page = nocturne_store::page::load_page(dir).ok()?;
        if !nocturne_formats::boxes::read(page.format, &page.body)
            .0
            .iter()
            .any(|block| matches!(block, Block::Image { src, .. } if src == &locator.src))
        {
            return None;
        }
        let bytes = read_sheet(dir, &locator.src)?;
        if hex(&Sha256::digest(&bytes)) != locator.revision {
            return None;
        }
        let excerpt = match &locator.region {
            Region::Text { start, end, key } => {
                let args = params(&[("path", &path_str(dir))]);
                let Output::Json(raw) = self.session.run("page.pdf_text", &args).ok()? else { return None };
                let page = serde_json::from_value::<Vec<nocturne_engine::reading::ReadingPage>>(raw)
                    .ok()?
                    .into_iter()
                    .find(|page| page.src == locator.src && &page.key == key)?;
                if *end > page.text.chars().count() {
                    return None;
                }
                Excerpt::Text(page.text.chars().skip(*start).take(end - start).collect())
            }
            Region::Figure(region) => Excerpt::Figure(Picture::new(crop(&decode(&bytes)?, *region))),
        };
        Some(PdfExcerptPreview(excerpt))
    }

    pub(in crate::app) fn go_to_pdf_excerpt(&mut self, dir: &Path, href: &str) -> bool {
        let Some(locator) = Locator::from_link(href) else { return false };
        if self.pdf_excerpt_target(dir, href).is_none() {
            return false;
        }
        if self.editor.as_ref().is_none_or(|ed| ed.dir != dir) {
            self.open_path(&path_str(dir));
        }
        if self.editor.as_ref().is_none_or(|ed| ed.dir != dir) {
            return false;
        }
        self.set_show_source(false);
        self.workspace.pdf_excerpt_jump = Some(Jump { page: dir.to_path_buf(), locator });
        true
    }

    pub(super) fn paste_pdf_excerpt(&mut self, clip: Clip, new_note: bool) -> Option<()> {
        self.save_now();
        if self.is_dirty() {
            return None;
        }
        let source = self.editor.as_ref()?.dir.clone();
        let roots = std::iter::once(self.session.root().to_path_buf()).chain(self.session.opened_elsewhere().iter().cloned()).collect::<Vec<_>>();
        let mut href = nocturne_store::links::page_uri(&roots, &source)?;
        href.push('#');
        href.push_str(&clip.locator.fragment());
        let attached = match &clip.excerpt {
            Excerpt::Figure(picture) => Some(picture.png()?),
            Excerpt::Text(_) => None,
        };
        let dir = if new_note {
            self.create_note_in(source.parent()?, true)?
        } else {
            if !self.page_is_writable() || self.show_source {
                return None;
            }
            source.clone()
        };
        let mut asset = None;
        let mut blocks = match clip.excerpt {
            Excerpt::Text(text) => text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| Block::Quote(vec![Span { text: line.to_owned(), ..Span::default() }]))
                .collect::<Vec<_>>(),
            Excerpt::Figure(_) => {
                let name = format!("pdf-excerpt-{}.png", nocturne_model::id::new_id());
                let src = match self.session.attach_bytes(&path_str(&dir), &name, attached.as_deref()?) {
                    Ok(src) => src,
                    Err(error) => {
                        self.fail(&error);
                        self.rollback_excerpt_note(&source, &dir);
                        return None;
                    }
                };
                asset = Some(src.clone());
                vec![Block::Image { alt: tl_id!("ui.paper.pdf_figure").into(), src, width: None, height: None }]
            }
        };
        blocks.push(Block::Paragraph(vec![Span { text: tl_id!("ui.paper.pdf_excerpt_source").into(), link: Some(href), ..Span::default() }]));
        let result = self.commit_pdf_blocks(&dir, blocks, false);
        if let Err(error) = result {
            if let Some(asset) = asset {
                let _ = std::fs::remove_file(dir.join(asset));
            }
            if new_note {
                self.rollback_excerpt_note(&source, &dir);
            }
            self.complain(&error);
            return None;
        }
        self.say(tl_id!("ui.paper.pdf_excerpt_saved"));
        Some(())
    }

    fn rollback_excerpt_note(&mut self, source: &Path, dir: &Path) {
        if source != dir {
            self.open_path(&path_str(source));
            self.rollback_pdf_note(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_region_survives_both_formats() {
        let source = "nocturne:/book/source?id=paper-id";
        let src = "assets/Analyse (1).pdf.printout-003.png".to_owned();
        for region in [Region::Text { start: 5, end: 9, key: "9".repeat(64) }, Region::Figure([2048, 4096, 32768, 65535])] {
            let locator = Locator { src: src.clone(), revision: "d".repeat(64), region };
            let uri = format!("{source}#{}", locator.fragment());
            let blocks = [
                Block::Quote(vec![Span { text: "λ² = 2π".into(), ..Span::default() }]),
                Block::Paragraph(vec![Span { text: "PDF source".into(), link: Some(uri), ..Span::default() }]),
            ];
            for format in [PageFormat::Html, PageFormat::Cmgfm] {
                let body = nocturne_formats::boxes::write(format, &blocks, None);
                let read = nocturne_formats::boxes::read(format, &body).0;
                let [Block::Quote(_), Block::Paragraph(link)] = read.as_slice() else { panic!("ordinary quote followed by a citation") };
                assert_eq!(Locator::from_link(link[0].link.as_deref().expect("citation")), Some(locator.clone()));
            }
        }
    }

    #[test]
    fn a_moved_quote_keeps_readable_text_when_its_source_changes() {
        let temp = nocturne_store::testing::TempDir::new("pdf-excerpt-revision");
        let mut session =
            Session::new(&temp.path().join("notebooks"), nocturne_store::Settings::at(temp.path().join("settings.toml"))).expect("session");
        let sample = nocturne_engine::sample::create_sample(&mut session, None).expect("sample notebook");
        let source = sample.md_page;
        let original = temp.path().join("source.pdf");
        std::fs::write(&original, crate::printout::tests::sample_pdf(1)).expect("original PDF");
        let rendered = crate::printout::render(&original).expect("rendered PDF");
        let mut app = NocturneApp::new(session);
        app.open_page(&source);
        app.commit_printout(&source, &rendered).expect("install real printout");
        let args = params(&[("path", &path_str(&source))]);
        let Some(Output::Json(raw)) = app.run("page.pdf_text", &args) else { panic!("extract PDF text") };
        let page = serde_json::from_value::<Vec<nocturne_engine::reading::ReadingPage>>(raw).expect("page text").remove(0);
        let clip = Clip::text(&source, &page, [0, 5]).expect("the word Hello");
        app.paste_pdf_excerpt(clip, true).expect("create excerpt note");
        let note = app.editor.as_ref().expect("excerpt note").dir.clone();
        let Some(Output::Path(book)) = app.run("notebook.create", &params(&[("name", "Other"), ("empty", "true")])) else { panic!("other notebook") };
        let Some(Output::Path(section)) = app.run("node.create", &params(&[("parent", &path_str(&book)), ("kind", "section"), ("title", "Notes")]))
        else {
            panic!("destination section")
        };
        let moved = nocturne_store::ops::move_node(&note, &section).expect("move excerpt to a different notebook");
        let excerpt = nocturne_store::page::load_page(&moved).expect("load moved note");
        let (blocks, _) = nocturne_formats::boxes::read(excerpt.format, &excerpt.body);
        let [Block::Quote(quote), Block::Paragraph(link)] = blocks.as_slice() else { panic!("saved quote and citation") };
        assert_eq!(quote[0].text, "Hello");
        let href = link[0].link.as_deref().expect("source link");
        assert_eq!(nocturne_store::links::resolve(app.session.root(), &moved, href), nocturne_store::links::Link::Node(source.clone()));
        let Some(PdfExcerptPreview(Excerpt::Text(text))) = app.pdf_excerpt_target(&source, href) else { panic!("resolve exact passage") };
        assert_eq!(text, "Hello");
        std::fs::write(source.join("assets/source.pdf"), b"replacement source").expect("replace original");
        assert!(app.pdf_excerpt_target(&source, href).is_none());
        assert!(nocturne_store::page::load_page(&moved).expect("excerpt is still readable").body.contains("Hello"));
    }

    #[test]
    fn crop_uses_the_rendered_sheet_coordinates() {
        let image = image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba([x as u8, y as u8, 8, 255]));
        let area = Rect::from_min_size(pos2(20., 30.), vec2(256., 256.));
        let region = selection(area, pos2(20., 30.), pos2(148., 158.)).expect("selection");
        let cropped = crop(&image::DynamicImage::ImageRgba8(image), region).into_rgba8();
        assert_eq!(cropped.width(), 33);
        assert_eq!(cropped.height(), 33);
        assert_eq!(*cropped.get_pixel(17, 18), image::Rgba([17, 18, 8, 255]));
        assert!(sheet_name("assets/../bad.pdf.printout-001.png").is_none());
    }
}
