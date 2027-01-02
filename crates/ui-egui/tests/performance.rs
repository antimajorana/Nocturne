//! Reproducible wall-time and memory measurements over a real on-disk notebook.
//! Assert correctness only. Run alone with --nocapture --test-threads=1 to compare timings.
use egui::{Context, Pos2, RawInput, Rect, vec2};
use nocturne_engine::Session;
use nocturne_ink::{Dab, Drawing, Rgb, Stroke, Tool, svg};
use nocturne_store::{NodeKind, PageFormat, Settings, ops, page, testing::TempDir, tree};
use nocturne_ui_egui::{NocturneApp, inkpad::Pad, library_grid::LibraryGrid, minimap, theme::Theme};
use std::time::Instant;

const WARMUP: usize = 10;
const N: usize = 80;

fn stress() -> bool {
    std::env::var("NOCTURNE_STRESS").as_deref() == Ok("1")
}

fn sample(name: &str, mut work: impl FnMut(usize)) {
    let mut times = Vec::with_capacity(N);
    for i in 0..WARMUP + N {
        let start = Instant::now();
        work(i);
        if i >= WARMUP {
            times.push(start.elapsed());
        }
    }
    times.sort_unstable();
    println!("{name} median {:?} p95 {:?}", times[N / 2], times[N * 95 / 100 - 1]);
}

#[test]
fn large_notebook_and_dense_ink() {
    let temp = TempDir::new("perf-fixture");
    let root = temp.path().join("notebooks");
    let settings = Settings::at(temp.path().join("settings.toml"));
    let book = ops::create_notebook(&root, "Physics", Some(PageFormat::Html), &settings).expect("notebook");
    let section = ops::create_node(&book, "Lectures", NodeKind::Section, None, &settings).expect("section");
    let page_count: usize = if stress() { 10_000 } else { 2000 };
    for i in 1..=u32::try_from(page_count).expect("fixture size") {
        ops::create_node_at(&section, &format!("Lecture {i}"), NodeKind::Page, None, &settings, Some(i * 10)).expect("page");
    }
    let initial = Session::new(&root, settings).expect("scan");
    let pages = &initial.tree()[0].children[0].children;
    assert_eq!(pages.len(), page_count);
    let first = pages[0].path.clone();
    let mut favourites: Vec<_> = pages.iter().rev().step_by(page_count / 400).map(|p| (p.info.id.as_str(), None)).collect();
    // Older clients saved paths. A second entry for the same page must not change its rank.
    favourites.insert(1, ("", Some(&pages[page_count / 400 - 1].path)));
    initial.settings.set("favourite_pages", &serde_json::to_string(&favourites).expect("encode")).expect("save");
    let expected = [pages[page_count - 1].path.clone(), pages[page_count / 400 - 1].path.clone()];
    let ink_pages: Vec<_> = pages.iter().take(if stress() { 5 } else { 1 }).map(|p| p.path.clone()).collect();
    drop(initial);
    let mut session = Session::new(&root, Settings::at(temp.path().join("settings.toml"))).expect("reload");
    let ranked = session.favourite_pages();
    assert_eq!(ranked.len(), 400);
    assert_eq!(ranked[0].0, expected[0]);
    assert_eq!(ranked[1].0, expected[1]);
    sample("400 favourites", |_| {
        assert_eq!(session.favourite_pages().len(), 400);
    });

    let mut grid = LibraryGrid::default();
    grid.select_for_page(&first);
    let ctx = Context::default();
    let view = Rect::from_min_size(Pos2::ZERO, vec2(1180.0, 820.0));
    let input = || RawInput { screen_rect: Some(view), ..Default::default() };
    let tokens = Theme::DEFAULT.tokens();
    sample(&format!("{page_count}-page grid"), |_| {
        let mut output = ctx.run_ui(input(), |ui| {
            grid.show(ui, &mut session, &tokens, false, false);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
    });
    assert!(grid.cached_counts(&first).is_some());

    let mut drawing = Drawing::new(12000.0, 12000.0);
    let per_page = if stress() { 20_000 } else { 8000 };
    for n in 0..per_page {
        let (x, y) = if n == 0 { (9000.0, 9000.0) } else { (24.0 * (n % 100) as f32, 30.0 * (n / 100) as f32) };
        let mut stroke = Stroke::new(Tool::Pen, Rgb::BLACK, 2.0);
        for k in 0..8 {
            stroke.add(Dab::new(x + k as f32, y + (k as f32).sin() * 4.0, 0.6));
        }
        drawing.add(stroke);
    }
    let encoded = svg::write(&drawing, svg::Flavour::Editable);
    drop(drawing);
    let mut bounds = Vec::new();
    for dir in &ink_pages {
        std::fs::write(dir.join("ink.svg"), &encoded).expect("persist");
        page::save_body(dir, r#"<p><img src="ink.svg" alt="Ink"></p>"#).expect("reference the drawing");
        let pad = Pad::of_page(dir);
        bounds = pad.stroke_bounds();
        assert_eq!(bounds.len(), per_page);
    }
    println!("Reloaded {} strokes on {} pages, measuring one page", ink_pages.len() * per_page, ink_pages.len());
    sample("appending ink to minimap", |i| {
        let strokes = &bounds[..bounds.len() - (N + WARMUP - 1) + i];
        let mut output = ctx.run_ui(input(), |ui| {
            minimap::show(ui.ctx(), view, view.min, 100, false, 28.0, 52.0, &[], strokes, &tokens);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
    });
    peak_memory();
}

#[test]
fn repeated_page_switches_keep_edits_and_identity() {
    let temp = TempDir::new("perf-switch");
    let root = temp.path().join("notebooks");
    let settings = Settings::at(temp.path().join("settings.toml"));
    let book = ops::create_notebook(&root, "Physics", Some(PageFormat::Html), &settings).expect("notebook");
    // Same title, different sections and formats. A cache keyed by title would mix their edits.
    let mut pages = [("Optics", PageFormat::Html), ("Mechanics", PageFormat::Cmgfm)].map(|(name, format)| {
        let section = ops::create_node(&book, name, NodeKind::Section, None, &settings).expect("section");
        let dir = ops::create_node(&section, "Notes", NodeKind::Page, Some(format), &settings).expect("page");
        let id = tree::read_node(&dir).expect("page identity").id;
        let body = page::load_page(&dir).expect("initial page").body;
        (dir, id, format, body)
    });
    assert_ne!(pages[0].1, pages[1].1);
    let mut app = NocturneApp::new(Session::new(&root, settings).expect("scan"));
    let cycles = if stress() { 128 } else { 8 };
    let start = Instant::now();
    for cycle in 0..cycles {
        for (dir, _, format, expected) in &mut pages {
            // Deliberately leave every edit dirty. Navigation must flush it before loading the next page.
            app.open_path(&dir.to_string_lossy());
            assert_eq!(app.body().expect("open editor").trim(), expected.trim(), "cycle {cycle}, {dir:?}");
            *expected = match format {
                PageFormat::Html => format!("<p>Optics revision {cycle}</p>"),
                PageFormat::Cmgfm => format!("Mechanics revision {cycle}"),
            };
            app.set_body(expected);
            assert!(app.is_dirty());
        }
    }
    app.close_to_library();
    assert!(app.body().is_none());
    println!("{cycles} page round trips with edits in {:?}", start.elapsed());
    for (dir, id, format, expected) in pages {
        let saved = page::load_page(&dir).expect("persisted page");
        assert_eq!(tree::read_node(&dir).expect("saved identity").id, id);
        assert_eq!(saved.format, format);
        assert_eq!(saved.body.trim(), expected);
    }
}

#[test]
fn printout_previews() {
    let temp = TempDir::new("perf-previews");
    let source = temp.path().join("sheet.png");
    image::RgbaImage::from_pixel(200, 240, image::Rgba([25, 75, 120, 255])).save(&source).expect("image");
    let mut cache = nocturne_ui_egui::library_thumbs::ThumbCache::default();
    let mut pages = Vec::new();
    let count = if stress() { 1000 } else { 320 };
    for i in 0..count {
        let page = temp.path().join(format!("page-{i}"));
        std::fs::create_dir_all(page.join("assets")).expect("create assets");
        std::fs::write(page.join("index.md"), "---\ntitle: Printed\n---\n\n![Page 1](assets/test.pdf.printout-001.png)\n").expect("page");
        std::fs::copy(&source, page.join("assets/test.pdf.printout-001.png")).expect("copy image");
        pages.push(page);
    }
    let start = Instant::now();
    for page in &pages {
        let thumb = cache.get_or_build(page, "Printed");
        assert_eq!(thumb.printout.as_ref().expect("printout").size, [200, 240]);
    }
    let retained = pages.iter().filter(|page| cache.cached_counts(page).is_some()).count();
    assert_eq!(retained, 128);
    println!("{count} thumbnails in {:?}, {retained} retained", start.elapsed());
    peak_memory();
}

fn peak_memory() {
    #[cfg(target_os = "linux")]
    if let Ok(status) = std::fs::read_to_string("/proc/self/status")
        && let Some(line) = status.lines().find(|line| line.starts_with("VmHWM:"))
    {
        println!("Whole-process peak RSS {line}");
    }
}
