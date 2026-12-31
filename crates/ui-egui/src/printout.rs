//! Document printout rendering for dropped files.
//!
//! The page editor owns insertion and persistence. This module owns the renderer boundary,
//! keeps temporary output private, and never reports a partial printout as complete.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{RenderSettings, render as render_pdf_page};

const OFFICE_EXTENSIONS: &[&str] = &["doc", "docx", "ppt", "pptx", "xls", "xlsx", "odt", "odp", "ods", "rtf"];

pub(crate) struct Rendered {
    workspace: PathBuf,
    pages: Vec<PathBuf>,
    original: PathBuf,
}

impl Rendered {
    pub(crate) fn original(&self) -> &Path {
        &self.original
    }

    pub(crate) fn pages(&self) -> &[PathBuf] {
        &self.pages
    }
}

impl Drop for Rendered {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.workspace);
    }
}

pub(crate) fn supports(source: &Path) -> bool {
    let Some(extension) = source.extension().and_then(OsStr::to_str) else { return false };
    let extension = extension.to_ascii_lowercase();
    extension == "pdf" || OFFICE_EXTENSIONS.contains(&extension.as_str())
}

pub(crate) fn render(source: &Path) -> Result<Rendered, String> {
    render_progressively(source, || false, |_| true)
}

pub(crate) enum Progress<'a> {
    Rendering { completed: usize, total: usize, first_sheet: Option<&'a [u8]> },
}

pub(crate) fn render_progressively(
    source: &Path,
    cancelled: impl Fn() -> bool,
    mut progress: impl FnMut(Progress<'_>) -> bool,
) -> Result<Rendered, String> {
    check_cancelled(&cancelled)?;
    if !supports(source) {
        return Err("Printout is supported for PDF and Office documents only".into());
    }
    let metadata = fs::metadata(source).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > nocturne_store::assets::MAX_ASSET_BYTES {
        return Err("The printout source must be a regular file that fits in the page's assets".into());
    }
    let workspace = temporary_workspace();
    fs::create_dir(&workspace).map_err(|e| format!("cannot create printout workspace: {e}"))?;
    let original = workspace.join(source.file_name().unwrap_or_else(|| OsStr::new("printout.pdf")));
    let mut rendered = Rendered { workspace, pages: Vec::new(), original };
    // Persist the same bytes rendered here, even if a cloud provider updates the source
    // while this job is running.
    let input = rendered.workspace.join("original");
    fs::create_dir(&input).map_err(|e| format!("cannot create printout source folder: {e}"))?;
    rendered.original = input.join(rendered.original.file_name().unwrap_or_else(|| OsStr::new("printout.pdf")));
    copy_source(source, &rendered.original, &cancelled).map_err(|e| format!("cannot stage printout source: {e}"))?;
    check_cancelled(&cancelled)?;
    let pdf = if is_pdf(source) { rendered.original.clone() } else { office_to_pdf(&rendered.original, &rendered.workspace)? };
    rendered.pages = render_pdf(&pdf, &rendered.workspace, &cancelled, &mut progress)?;
    Ok(rendered)
}

pub(crate) fn is_pdf(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

fn copy_source(source: &Path, target: &Path, cancelled: &impl Fn() -> bool) -> io::Result<()> {
    let limit = nocturne_store::assets::MAX_ASSET_BYTES;
    let mut input = fs::File::open(source)?.take(limit + 1);
    let mut output = fs::File::create(target)?;
    let mut buffer = vec![0; 128 * 1024];
    loop {
        if cancelled() {
            return Err(io::Error::other("Printout import cancelled"));
        }
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        if input.limit() == 0 {
            return Err(io::Error::other("The printout source is too large"));
        }
        output.write_all(&buffer[..count])?;
    }
}

fn check_cancelled(cancelled: &impl Fn() -> bool) -> Result<(), String> {
    if cancelled() { Err("Printout import cancelled".into()) } else { Ok(()) }
}

fn report(progress: &mut impl FnMut(Progress<'_>) -> bool, completed: usize, total: usize, first_sheet: Option<&[u8]>) -> Result<(), String> {
    progress(Progress::Rendering { completed, total, first_sheet }).then_some(()).ok_or_else(|| "Printout import cancelled".into())
}

fn render_pdf(
    pdf_path: &Path,
    workspace: &Path,
    cancelled: &impl Fn() -> bool,
    progress: &mut impl FnMut(Progress<'_>) -> bool,
) -> Result<Vec<PathBuf>, String> {
    check_cancelled(cancelled)?;
    let data = fs::read(pdf_path).map_err(|e| format!("cannot read PDF for rendering: {e}"))?;
    check_cancelled(cancelled)?;
    use sha2::Digest as _;
    let digest: [u8; 32] = sha2::Sha256::digest(&data).into();
    check_cancelled(cancelled)?;
    let pdf = Pdf::new(Arc::new(data)).map_err(|e| format!("cannot parse PDF for rendering: {e:?}"))?;
    let pages_dir = workspace.join("pages");
    fs::create_dir_all(&pages_dir).map_err(|e| format!("cannot create printout pages folder: {e}"))?;
    let interpreter = InterpreterSettings::default();
    let settings = RenderSettings { x_scale: 2.0, y_scale: 2.0, bg_color: WHITE, ..Default::default() };
    let total = pdf.pages().len();
    if total == 0 {
        return Err("the renderer produced no printout pages".into());
    }
    report(progress, 0, total, None)?;
    let mut pages = Vec::with_capacity(total);
    for (index, page) in pdf.pages().iter().enumerate() {
        check_cancelled(cancelled)?;
        // Bound each raster before Hayro allocates its intermediate rendering buffers.
        let (w, h) = page.render_dimensions();
        let (w, h) = (w * settings.x_scale, h * settings.y_scale);
        if !(1.0..=16384.0).contains(&w) || !(1.0..=16384.0).contains(&h) || w * h > 32_000_000.0 {
            return Err(format!("PDF page {} is too large or has invalid dimensions", index + 1));
        }
        let pixmap = render_pdf_page(page, &interpreter, &settings);
        check_cancelled(cancelled)?;
        let path = pages_dir.join(format!("page-{:03}.png", index + 1));
        let mut png = pixmap.into_png().map_err(|e| format!("cannot encode PDF page {} as PNG: {e}", index + 1))?;
        check_cancelled(cancelled)?;
        nocturne_engine::reading::stamp_printout(&mut png, &digest);
        fs::write(&path, &png).map_err(|e| format!("cannot write rendered PDF page {}: {e}", index + 1))?;
        pages.push(path);
        report(progress, index + 1, total, (index == 0).then_some(png.as_slice()))?;
    }
    Ok(pages)
}

fn office_to_pdf(source: &Path, workspace: &Path) -> Result<PathBuf, String> {
    let mut last_error = String::new();
    for executable in office_renderers() {
        match Command::new(&executable).args(["--headless", "--convert-to", "pdf", "--outdir"]).arg(workspace).arg(source).output() {
            Ok(output) if output.status.success() => {
                let stem: OsString = source.file_stem().map(OsStr::to_os_string).unwrap_or_else(|| OsString::from("printout"));
                let pdf = workspace.join(stem).with_extension("pdf");
                if pdf.is_file() {
                    return Ok(pdf);
                }
                last_error = format!("{} reported success but produced no PDF", executable.to_string_lossy());
            }
            Ok(output) => last_error = format!("{}: {}", executable.to_string_lossy(), String::from_utf8_lossy(&output.stderr).trim()),
            Err(error) => last_error = format!("{}: {error}", executable.to_string_lossy()),
        }
    }
    Err(format!("cannot render Office document. Install LibreOffice (soffice) and ensure it is available: {last_error}"))
}

fn office_renderers() -> Vec<OsString> {
    #[cfg(windows)]
    {
        let mut renderers = vec![OsString::from("soffice"), OsString::from("libreoffice")];
        if let Some(program_files) = std::env::var_os("ProgramFiles") {
            renderers.push(Path::new(&program_files).join("LibreOffice/program/soffice.exe").into_os_string());
        }
        if let Some(program_files_x86) = std::env::var_os("ProgramFiles(x86)") {
            renderers.push(Path::new(&program_files_x86).join("LibreOffice/program/soffice.exe").into_os_string());
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            renderers.push(Path::new(&local_app_data).join("Programs/LibreOffice/program/soffice.exe").into_os_string());
        }
        renderers
    }
    #[cfg(not(windows))]
    {
        vec![OsString::from("soffice"), OsString::from("libreoffice")]
    }
}

fn temporary_workspace() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // Session-local ID plus the clock distinguishes successive process lifetimes.
    #[cfg(not(target_arch = "wasm32"))]
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    #[cfg(target_arch = "wasm32")]
    let stamp = 0;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("nocturne-printout-{}-{stamp}-{id}", std::process::id()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Progress, render_pdf, render_progressively, supports, temporary_workspace};
    use std::fs;
    use std::io::Write as IoWrite;
    use std::path::Path;

    #[test]
    fn supports_pdf_and_office_documents() {
        for path in ["brief.pdf", "brief.docx", "slides.pptx", "sheet.xlsx", "text.rtf"] {
            assert!(supports(Path::new(path)), "{path}");
        }
        assert!(!supports(Path::new("picture.png")));
        assert!(!supports(Path::new("notes.txt")));
    }

    #[test]
    fn renders_pdf_pages_to_png() {
        let workspace = temporary_workspace();
        fs::create_dir_all(&workspace).expect("create temporary workspace");
        let pdf_path = workspace.join("sample.pdf");
        fs::write(&pdf_path, sample_pdf(1)).expect("write sample PDF");

        let pages = render_pdf(&pdf_path, &workspace, &|| false, &mut |_| true).expect("render sample PDF");

        assert_eq!(pages.len(), 1);
        assert!(fs::read(&pages[0]).expect("read PNG").starts_with(b"\x89PNG\r\n\x1a\n"));
        fs::remove_dir_all(workspace).expect("remove temporary workspace");
    }

    #[test]
    fn cancellation_during_source_copy_does_not_reach_pdf_parsing() {
        let temp = nocturne_store::testing::TempDir::new("cancel-printout-copy");
        let source = temp.path().join("two-page.pdf");
        let mut bytes = sample_pdf(2);
        bytes.resize(256 * 1024, 0);
        fs::write(&source, &bytes).expect("write test document");
        let checks = std::cell::Cell::new(0);
        let result = render_progressively(
            &source,
            || {
                let current = checks.get() + 1;
                checks.set(current);
                current == 3
            },
            |_| panic!("canceled source must not be sent to the renderer"),
        );
        assert_eq!(checks.get(), 3);
        assert!(matches!(result, Err(error) if error.contains("cannot stage printout source: Printout import cancelled")));
        assert_eq!(fs::read(&source).expect("read unchanged original"), bytes);
    }

    #[test]
    fn first_sheet_arrives_before_later_sheets_and_cancellation_can_be_retried() {
        let temp = nocturne_store::testing::TempDir::new("progressive-printout");
        let source = temp.path().join("two-page.pdf");
        let original = sample_pdf(2);
        fs::write(&source, &original).expect("write sample");
        let mut events = Vec::new();
        let aborted = render_progressively(
            &source,
            || false,
            |Progress::Rendering { completed, total, first_sheet }| {
                events.push((completed, total, first_sheet.is_some()));
                if let Some(first) = first_sheet {
                    assert!(image::load_from_memory(first).is_ok(), "the first ready sheet is decodable");
                }
                completed < 1
            },
        );
        assert!(aborted.is_err());
        assert_eq!(events, vec![(0, 2, false), (1, 2, true)]);
        assert_eq!(fs::read(&source).expect("original remains available"), original);
        let finished = render_progressively(
            &source,
            || false,
            |Progress::Rendering { completed, total, .. }| {
                if completed == 1 {
                    fs::write(&source, b"a replacement while rendering").expect("replace external original");
                }
                assert_eq!(total, 2);
                true
            },
        )
        .expect("retry");
        assert_eq!(finished.pages().len(), 2);
        assert_eq!(fs::read(finished.original()).expect("frozen staged source"), original);
    }

    pub(crate) fn sample_pdf(count: usize) -> Vec<u8> {
        let content = "BT /F1 12 Tf 12 48 Td (Hello) Tj ET";
        let kids = (0..count).map(|i| format!("{} 0 R", i + 5)).collect::<Vec<_>>().join(" ");
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>"),
            format!(
                "<< /Length {} >>
stream
{}
endstream",
                content.len(),
                content
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        for _ in 0..count {
            objects.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 120 90] /Contents 3 0 R /Resources << /Font << /F1 4 0 R >> >> >>".to_owned());
        }
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![0usize];
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            write!(pdf, "{} 0 obj\n{}\nendobj\n", index + 1, object).expect("write PDF object");
        }
        let xref_offset = pdf.len();
        write!(pdf, "xref\n0 {}\n0000000000 65535 f \n", offsets.len()).expect("write PDF xref");
        for offset in offsets.iter().skip(1) {
            writeln!(pdf, "{offset:010} 00000 n ").expect("write PDF xref entry");
        }
        write!(pdf, "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n", offsets.len()).expect("write PDF trailer");
        pdf
    }
}
