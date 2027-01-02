//! Ink on the page: the layer a pen writes on, over the words and between them.
//!
//! A page is a folder, so its ink is a file in that folder: `ink.svg`, beside `index.md` or
//! `index.html`. Nothing in either page format had to change to allow it, and the ink
//! travels, syncs and backs up with the page because it is simply another file in the same
//! place. A page with no `ink.svg` has never been drawn on.
//!
//! The file is ordinary SVG: filled outlines any browser renders, because SVG has no
//! variable-width stroke. It also carries the pen's own readings in our namespace, which is
//! what lets a stroke be rubbed out or redrawn later (`nocturne_ink::svg`).
//!
//! The pen writes anywhere on the page, as OneNote's does, rather than inside a box. The
//! strokes are kept in the page body's own coordinates, measured from its top left corner,
//! so they stay beside the words they were written against as the window is resized.

mod sweep;

use crate::theme::Tokens;
use egui::{Sense, Ui, vec2};
use nocturne_ink::{Dab, Drawing, PressureCurve, Rgb, Stroke, TimedDab, Tool, pick, shape, svg};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// What the pen is set to do, as the Draw tab has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pen {
    pub pointer: crate::ribbon::Pointer,
    pub tool: Tool,
    pub colour: Rgb,
    /// In points.
    pub width: f32,
    /// How readily this pen answers pressure; 1 leaves the readings as they came.
    pub gain: f32,
    /// Amount of gentle point stabilization.
    pub stabilization: u8,
    pub opacity: u8,
    pub beautify: bool,
    /// Monotonic pressure-response curve applied before `gain`.
    pub curve: PressureCurve,
    /// The eraser rubs out only what is under it, cutting strokes, and does not take them whole.
    pub pixel_eraser: bool,
    /// How wide the eraser is, in points across. It is the eraser's own, not the pen's.
    pub eraser_width: f32,
    /// Holding the pen still fits a line or a regular shape to the stroke.
    pub hold_to_straighten: bool,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            pointer: crate::ribbon::Pointer::Write,
            tool: Tool::Pen,
            colour: Rgb::BLACK,
            width: 3.0,
            gain: 1.0,
            stabilization: 0,
            opacity: 100,
            beautify: false,
            curve: PressureCurve::Linear,
            pixel_eraser: false,
            eraser_width: 6.0,
            hold_to_straighten: true,
        }
    }
}

/// Stabilise the most recent *interior* point. The tip follows the pen
/// exactly, even on a quick lift or a slow frame. Weight by segment length
/// so uneven sampling cannot pull points along the line. Leave deliberate
/// turns, pressure-only readings and the original pressure channel intact.
fn add_stabilized(stroke: &mut Stroke, current: Dab, strength: u8, zoom: f32) {
    if !stroke.add(current) || strength == 0 {
        return;
    }
    let [.., a, b, c] = stroke.dabs.as_slice() else { return };
    let (ux, uy, vx, vy) = (b.x - a.x, b.y - a.y, c.x - b.x, c.y - b.y);
    let (before, after) = (ux.hypot(uy), vx.hypot(vy));
    if before.min(after) < 0.1 || ux * vx + uy * vy <= 0.0 {
        return;
    }
    let x = (vx * before - ux * after) / (before + after);
    let y = (vy * before - uy * after) / (before + after);
    let delta = x.hypot(y) * zoom.max(0.01);
    let blend = f32::from(strength.min(100)) * 0.006 / delta.max(1.);
    let adjusted = Dab::new(b.x + x * blend, b.y + y * blend, b.pressure);
    let middle = stroke.dabs.len() - 2;
    stroke.dabs[middle] = adjusted;
}

/// Smooth small deviations while retaining endpoints, pressure and sharp corners.
fn beautify(stroke: &mut Stroke) {
    let original = stroke.dabs.to_vec();
    for i in 1..original.len().saturating_sub(1) {
        let (a, b, c) = (original[i - 1], original[i], original[i + 1]);
        let (ux, uy, vx, vy) = (b.x - a.x, b.y - a.y, c.x - b.x, c.y - b.y);
        let lengths = ux.hypot(uy) * vx.hypot(vy);
        if lengths > 0.01 && (ux * vx + uy * vy) / lengths > 0.5 {
            let x = (a.x + c.x) * 0.5 - b.x;
            let y = (a.y + c.y) * 0.5 - b.y;
            let factor = (1.0 / x.hypot(y).max(1.0)) * 0.2;
            stroke.dabs[i] = Dab::new(b.x + x * factor, b.y + y * factor, b.pressure);
        }
    }
}

/// How long a pen has to rest for its stroke to be made straight, in seconds.
pub const HOLD_TO_STRAIGHTEN_SECS: f64 = 2.0;

/// How far the pen may wander while it rests, in points on the screen.
const HOLD_DRIFT: f32 = 5.0;

/// A pen resting while it draws: where it came to rest, in page points, when, and how many
/// readings the stroke held then. Readings made while it rests are not part of the line it
/// drew: a real pen goes on reporting small shifts and changes of pressure for as long as it
/// is down.
#[derive(Clone, Copy, Debug)]
struct Rest {
    at: (f32, f32),
    since: f64,
    drawn: usize,
    checked: bool,
}

#[derive(Clone, Copy, Debug)]
enum HeldShape {
    Line,
    Fixed,
}

/// Fit only the readings before the pause, retaining the median pressure. The
/// line's far end stays attached to the Pencil until the tip lifts.
fn straighten(stroke: &mut Stroke, drawn: usize, to: (f32, f32), zoom: f32) -> Option<HeldShape> {
    let readings = stroke.dabs.get(..drawn)?;
    let mut pressures: Vec<f32> = readings.iter().map(|d| d.pressure).collect();
    let middle = pressures.len() / 2;
    if pressures.is_empty() {
        return None;
    }
    let pressure = *pressures.select_nth_unstable_by(middle, f32::total_cmp).1;
    let (shape, mut dabs) = nocturne_ink::shapes::recognize_held(readings, zoom, pressure)?;
    let held = if shape == nocturne_ink::shapes::Shape::Line {
        *dabs.last_mut()? = Dab::new(to.0, to.1, pressure);
        HeldShape::Line
    } else {
        HeldShape::Fixed
    };
    stroke.dabs = dabs.into();
    Some(held)
}

/// The file a page's ink lives in, inside the page's own folder.
pub const FILE: &str = "ink.svg";

/// Whether an image block is the page's own ink, which the page names so that its words
/// and what is on it agree, and so another program opening the page sees the handwriting.
/// Nocturne itself does not draw it as a picture: it draws the layer.
pub fn is_page_ink(src: &str) -> bool {
    src.trim() == FILE
}

/// Whether an image line in the page is one that names ink.
///
/// Said of a line whose file may be gone, so the file itself cannot be asked: a picture
/// beside the page file (not in `assets/`), an SVG, with `Ink` for its words. That is the
/// line Nocturne writes, and no line a person would write by hand for a picture of
/// their own, which lives in `assets/` and says what it is a picture of.
pub fn is_ink_line(src: &str, alt: &str) -> bool {
    let src = src.trim();
    !src.contains('/')
        && !src.contains('\\')
        && !src.contains("://")
        && src.to_ascii_lowercase().ends_with(".svg")
        && alt.trim().eq_ignore_ascii_case("Ink")
}

/// An earlier version of Nocturne put a drawing into the page as a picture, pointing at
/// `assets/drawing-1.svg`. Nothing draws those now, so such a page showed a broken picture
/// where its drawing had been. This says whether an image block is one of them.
pub fn is_old_sheet(src: &str) -> bool {
    let lower = src.trim().to_ascii_lowercase();
    lower.strip_prefix("assets/drawing-").is_some_and(|name| name.ends_with(".svg") && !name.contains(['/', '\\', ':']))
}

/// How large a page's ink sheet is said to be in the file's `viewBox`. The pen may write
/// past it; the number is only what another program uses to frame the picture.
pub const SHEET_W: f32 = 820.0;
pub const SHEET_H: f32 = 1100.0;

/// The ink of one page.
#[derive(Debug)]
pub struct Pad {
    /// Where the file is, whether or not it has been written yet.
    pub file: PathBuf,
    pub drawing: Drawing,
    /// Changed since it was last written.
    pub dirty: bool,
    /// How many strokes in the file were a picture only, with no readings to give back.
    pub flat: usize,
    /// The file holds more than `drawing` does: it could not be read, or some of its lines are
    /// a picture only. Before the file is first written over, it is kept beside the ink.
    pub incomplete: bool,
    /// Where that file was kept, once it has been, for the window to say so.
    pub kept_original: Option<PathBuf>,
    /// The stroke being drawn now, if the pen is down.
    drawing_now: Option<Stroke>,
    /// Ephemeral timed pen readings for live stroke lookahead preview (never persisted).
    predict_history: Vec<TimedDab>,
    /// The strokes being held, by their place in the drawing. Never written to the file:
    /// it is what someone has their hand on at this moment, not part of the page.
    held: Vec<usize>,
    /// The loop being drawn now by the lasso.
    loop_now: Vec<(f32, f32)>,
    /// Where a shape's drag began, which is one of the two corners it is drawn between.
    shape_from: Option<(f32, f32)>,
    /// Last sampled eraser position in page coordinates while erasing a stroke.
    eraser_last: Option<(f32, f32)>,
    /// True while the current pointer-down gesture has rubbed out at least one stroke.
    erased_since_press: bool,
    /// Latched on pointer release when `erased_since_press` was true; consumed by [`Pad::take_finished_erase`].
    finished_erase_gesture: bool,
    /// Where the pointer was when a move or a stretch began, the box as it was then, the grab kind,
    /// and whether the pointer has actually moved since the grab started.
    grabbed: Option<(egui::Pos2, (f32, f32, f32, f32), Grab, bool)>,
    /// Minimum pointer travel (in screen points) required before a finger grab moves or scales
    /// held ink. Mouse and stylus grabs set this to `0.0` so desktop/Pencil grabs stay immediate.
    grab_touch_slop: f32,
    /// How far held ink was moved by hand in the ordinary pointer since the window last asked,
    /// in page points: the boxes picked up with it follow ([`Pad::take_shift`]).
    shift: (f32, f32),
    /// The strokes as they were after the last finished change, and before each change the ones
    /// undo can go back to, newest last, with when that change was made. Whatever the change (a
    /// stroke drawn, rubbed out, deleted, moved or stretched), undo puts back what was there.
    kept: Vec<Stroke>,
    undo_steps: Vec<(InkHistory, std::time::Instant)>,
    /// The strokes as they were before each undo, newest last, for redo to put back. A new
    /// change starts a new branch and empties it (issue #155).
    redo_steps: Vec<InkHistory>,
    append_from: Option<usize>,
    /// Changed since the last finished change was kept.
    touched: bool,
    /// A pen that writes while a palm holds the window's pointer came down on the page, and has
    /// not lifted yet. Never written to the file.
    pen_on_page: bool,
    /// Where the pen has come to rest in the stroke being drawn, and since when.
    rest: Option<Rest>,
    held_shape: Option<HeldShape>,
    held_original: Option<Stroke>,
    correction_history: Option<(usize, Stroke)>,
    render: RefCell<InkRenderCache>,
    saving: Option<std::thread::JoinHandle<std::io::Result<()>>>,
}

/// Handwriting appends a small tail. Other gestures can change any position in
/// the drawing and keep the full prior state.
#[derive(Clone, Debug)]
struct InkHistory {
    from: usize,
    strokes: Vec<Stroke>,
    correction: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct InkView {
    origin: egui::Pos2,
    zoom: f32,
    pixels_per_point: f32,
    dark: bool,
}

impl InkView {
    fn stroke_shape(self, stroke: &Stroke) -> egui::Shape {
        let colour = shown_colour(stroke.colour, self.dark);
        stroke_shape(self.origin, stroke, colour, self.pixels_per_point, self.zoom)
    }
}

const STROKES_PER_CHUNK: usize = 64;

#[derive(Clone, Debug, Default)]
struct InkRenderCache {
    overview: crate::minimap::Overview,
    bounds: Vec<[f32; 4]>,
    chunks: Vec<egui::Rect>,
    content: Option<egui::Rect>,
    view: Option<InkView>,
    shapes: Vec<Option<egui::Shape>>,
    shape_bytes: usize,
    /// Reuse a prefix of visible screen-space shapes while the pen moves and
    /// the viewport stays still. Translating an Arc-backed mesh copies it.
    placement: Option<(InkView, egui::Rect)>,
    placed: Vec<egui::Shape>,
    placed_bytes: usize,
    /// A stationary page repaints for every pen sample. Only newly appended ink
    /// needs another visibility check until the viewport or drawing changes.
    visible_clip: Option<egui::Rect>,
    visible_through: usize,
    visible: Vec<usize>,
}

fn shape_bytes(shape: &Option<egui::Shape>) -> usize {
    match shape {
        Some(egui::Shape::Mesh(mesh)) => mesh
            .vertices
            .len()
            .saturating_mul(std::mem::size_of::<egui::epaint::Vertex>())
            .saturating_add(mesh.indices.len().saturating_mul(std::mem::size_of::<u32>())),
        Some(egui::Shape::Path(path)) => path.points.len().saturating_mul(std::mem::size_of::<egui::Pos2>()),
        Some(_) => std::mem::size_of::<egui::Shape>(),
        None => 0,
    }
}

fn ink_rect([x0, y0, x1, y1]: [f32; 4]) -> egui::Rect {
    egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
}

impl InkRenderCache {
    fn update(&mut self, strokes: &[Stroke]) {
        if self.bounds.len() > strokes.len() {
            *self = Self::default();
        }
        for stroke in &strokes[self.bounds.len()..] {
            let bounds = stroke.bounds().map_or([0.0; 4], |(x0, y0, x1, y1)| [x0, y0, x1, y1]);
            self.append_bounds(bounds, stroke.is_empty());
        }
    }

    fn paint(&mut self, painter: &egui::Painter, strokes: &[Stroke], view: InkView) {
        self.update(strokes);
        let geometry_view = InkView { origin: egui::Pos2::ZERO, ..view };
        if self.view != Some(geometry_view) {
            self.view = Some(geometry_view);
            self.shapes.clear();
            self.shape_bytes = 0;
        }
        self.shapes.resize(strokes.len(), None);
        let clip = painter.clip_rect();
        if !clip.is_positive() {
            return;
        }
        let local_clip = crate::minimap::viewport_in_page(clip.expand(2.0), view.origin, view.zoom);
        let stationary = self.placement == Some((view, local_clip));
        if !stationary {
            self.placement = Some((view, local_clip));
            self.placed.clear();
            self.placed_bytes = 0;
        }
        self.update_visible(local_clip);
        const GEOMETRY_BUDGET: usize = 64 * 1024 * 1024;
        // The visible list only grows at its end for an unchanged viewport.
        // Drawing edits other than appending invalidate the entire render cache.
        for shape in &self.placed {
            painter.add(shape.clone());
        }
        for (slot, &i) in self.visible.iter().enumerate().skip(self.placed.len()) {
            let stroke = &strokes[i];
            let shape = &mut self.shapes[i];
            if shape.is_none() {
                *shape = Some(if view.zoom < 0.35 {
                    stroke_shape_lod(egui::Pos2::ZERO, stroke, view.zoom, view.dark)
                } else {
                    geometry_view.stroke_shape(stroke)
                });
                self.shape_bytes += shape_bytes(shape);
            }
            let Some(mut placed) = shape.clone() else { continue };
            if view.origin != egui::Pos2::ZERO {
                placed.translate(view.origin.to_vec2());
                if stationary && slot == self.placed.len() {
                    let bytes = shape_bytes(shape);
                    if self.shape_bytes + self.placed_bytes + bytes <= GEOMETRY_BUDGET {
                        self.placed.push(placed.clone());
                        self.placed_bytes += bytes;
                    }
                }
            }
            painter.add(placed);
        }
        self.trim_to(GEOMETRY_BUDGET);
    }

    fn trim_to(&mut self, budget: usize) {
        // Screen-space copies share the geometry budget and go first. Never
        // discard the original geometry of a stroke that is still in view.
        if self.shape_bytes + self.placed_bytes > budget {
            self.placed.clear();
            self.placed_bytes = 0;
        }
        let mut visible = self.visible.iter().copied().peekable();
        for (i, shape) in self.shapes.iter_mut().enumerate() {
            if self.shape_bytes <= budget {
                break;
            }
            while visible.peek().is_some_and(|&index| index < i) {
                visible.next();
            }
            if visible.peek().is_some_and(|&index| index == i) {
                continue;
            }
            self.shape_bytes = self.shape_bytes.saturating_sub(shape_bytes(shape));
            *shape = None;
        }
    }

    fn update_visible(&mut self, local_clip: egui::Rect) {
        if self.visible_clip != Some(local_clip) {
            self.visible_clip = Some(local_clip);
            self.visible_through = 0;
            self.visible.clear();
        }
        if self.visible_through == self.bounds.len() {
            return;
        }
        for (chunk, bounds) in self.chunks.iter().enumerate().skip(self.visible_through / STROKES_PER_CHUNK) {
            if !bounds.intersects(local_clip) {
                continue;
            }
            let start = (chunk * STROKES_PER_CHUNK).max(self.visible_through);
            let end = ((chunk + 1) * STROKES_PER_CHUNK).min(self.bounds.len());
            for i in start..end {
                if ink_rect(self.bounds[i]).intersects(local_clip) {
                    self.visible.push(i);
                }
            }
        }
        self.visible_through = self.bounds.len();
    }
}

/// How many changes to the ink undo can go back through.
const INK_UNDO_STEPS: usize = 40;

/// What a press on held ink began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grab {
    /// Moving the whole of it.
    Move,
    /// Stretching it by the corner opposite this one.
    Corner(bool, bool),
}

impl Pad {
    #[cfg(test)]
    pub(crate) fn is_grabbed(&self) -> bool {
        self.grabbed.is_some()
    }

    /// Returns `true` once when the user has just lifted the stylus/finger after erasing ink.
    pub fn take_finished_erase(&mut self) -> bool {
        std::mem::replace(&mut self.finished_erase_gesture, false)
    }

    /// The ink of the page in `page_dir`: what is in its `ink.svg`, or an empty layer when
    /// it has none. Every page has a layer; the file appears the first time the page is
    /// drawn on, so a page nobody has drawn on stays as clean as it was.
    pub fn of_page(page_dir: &Path) -> Pad {
        let file = page_dir.join(FILE);
        let read = std::fs::read_to_string(&file).ok().and_then(|text| svg::read(&text).ok());
        // A file that is there but could not be read, or that holds lines with no readings,
        // would lose them the first time the ink is written (issue #157).
        let incomplete = match &read {
            Some((_, flat)) => *flat > 0,
            None => file.exists(),
        };
        let (drawing, flat) = read.unwrap_or_else(|| (Drawing::new(SHEET_W, SHEET_H), 0));
        Pad::new(file, drawing, flat, incomplete)
    }

    /// An independent layer whose drawing is kept in memory.
    pub(crate) fn temporary() -> Pad {
        Pad::new(PathBuf::new(), Drawing::new(SHEET_W, SHEET_H), 0, false)
    }

    /// Drafts are separate from the page's editable layer. Refuse an unreadable
    /// or partial draft instead of silently replacing it with an empty one.
    pub(crate) fn scratchpad(file: PathBuf) -> std::io::Result<Pad> {
        match std::fs::symlink_metadata(&file) {
            Ok(meta) if meta.is_file() => {
                let text = std::fs::read_to_string(&file)?;
                if svg::is_ink(&text)
                    && text.trim_end().ends_with("</svg>")
                    && let Ok((drawing, 0)) = svg::read(&text)
                    && !drawing.is_empty()
                {
                    return Ok(Pad::new(file, drawing, 0, false));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut pad = Self::temporary();
                pad.file = file;
                return Ok(pad);
            }
            Err(error) => return Err(error),
            Ok(_) => {}
        }
        Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid draft ink"))
    }

    fn new(file: PathBuf, drawing: Drawing, flat: usize, incomplete: bool) -> Pad {
        Pad {
            file,
            drawing,
            dirty: false,
            flat,
            incomplete,
            kept_original: None,
            drawing_now: None,
            predict_history: Vec::new(),
            held: Vec::new(),
            loop_now: Vec::new(),
            shape_from: None,
            eraser_last: None,
            erased_since_press: false,
            finished_erase_gesture: false,
            grabbed: None,
            grab_touch_slop: 0.0,
            shift: (0.0, 0.0),
            kept: Vec::new(),
            undo_steps: Vec::new(),
            redo_steps: Vec::new(),
            append_from: None,
            touched: false,
            pen_on_page: false,
            rest: None,
            held_shape: None,
            held_original: None,
            correction_history: None,
            render: RefCell::default(),
            saving: None,
        }
        .with_kept()
    }

    /// Paint the saved ink as background for a separate, interactive layer.
    pub(crate) fn paint_background(&mut self, ui: &Ui, body: egui::Rect, origin: egui::Pos2, zoom: f32, t: &Tokens) {
        let painter = ui.ctx().layer_painter(ui.layer_id()).with_clip_rect(body.intersect(ui.clip_rect()));
        let view = InkView { origin, zoom, pixels_per_point: ui.ctx().pixels_per_point(), dark: crate::theme::luminance(t.editor) < DARK_PAGE };
        self.render.get_mut().paint(&painter, &self.drawing.strokes, view);
    }

    /// Positions loose scratch work near the new page's origin, preserving the
    /// spacing and pressure of every stroke regardless of where the user panned.
    pub(crate) fn write_scratchpad_to_page(&self, page: &Path) -> std::io::Result<()> {
        let Some((left, top, right, bottom)) = self.drawing.bounds() else { return Ok(()) };
        let margin = 24.0;
        let mut drawing = Drawing::new(SHEET_W.max(right - left + margin * 2.0), SHEET_H.max(bottom - top + margin * 2.0));
        drawing.strokes = self.drawing.strokes.clone();
        for stroke in &mut drawing.strokes {
            for dab in &mut stroke.dabs {
                dab.x += margin - left;
                dab.y += margin - top;
            }
        }
        Self::write_drawing(&page.join(FILE), &drawing)
    }

    /// Writes the ink, with its readings, which is what the page keeps.
    pub fn save(&mut self) -> std::io::Result<()> {
        if let Some(result) = self.finish_save(true)
            && result.is_ok()
            && !self.dirty
        {
            return Ok(());
        }
        if let Some(parent) = self.file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // The file holds what this drawing does not: it is kept, as it was, before it is
        // written over or taken away, and only then (issue #157).
        if self.incomplete && self.file.is_file() {
            let kept = self.keep_original()?;
            self.kept_original = Some(kept);
        }
        self.incomplete = false;
        Self::write_drawing(&self.file, &self.drawing)?;
        self.dirty = false;
        Ok(())
    }

    fn write_drawing(file: &Path, drawing: &Drawing) -> std::io::Result<()> {
        if drawing.is_empty() {
            nocturne_store::page::remove_ink_file(file).map_err(std::io::Error::other)?;
        } else {
            nocturne_store::page::write_atomic(file, &svg::write(drawing, svg::Flavour::Editable)).map_err(std::io::Error::other)?;
        }
        Ok(())
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.dirty || self.saving.is_some()
    }

    pub fn save_pending(&self) -> bool {
        self.saving.is_some()
    }

    /// There is at most one writer for this page. Changes made during a write
    /// stay dirty and the next write picks up the most recent drawing.
    pub fn save_in_background(&mut self, ctx: &egui::Context) -> Option<std::io::Result<()>> {
        if self.saving.is_some() {
            return None;
        }
        // First/last ink changes the page's references. Keep these two
        // transitions and recovery of incomplete older files synchronous.
        if self.incomplete || self.drawing.is_empty() || !self.file.is_file() {
            return Some(self.save());
        }
        let file = self.file.clone();
        let drawing = self.drawing.clone();
        let ctx = ctx.clone();
        match std::thread::Builder::new().name("nocturne-ink-save".into()).spawn(move || {
            let result = Self::write_drawing(&file, &drawing);
            ctx.request_repaint();
            result
        }) {
            Ok(job) => {
                self.saving = Some(job);
                self.dirty = false;
                None
            }
            Err(error) => Some(Err(error)),
        }
    }

    pub fn finish_save(&mut self, wait: bool) -> Option<std::io::Result<()>> {
        if !wait && !self.saving.as_ref().is_some_and(std::thread::JoinHandle::is_finished) {
            return None;
        }
        let result = self.saving.take()?.join().unwrap_or_else(|_| Err(std::io::Error::other("ink writer stopped unexpectedly")));
        self.dirty |= result.is_err();
        Some(result)
    }

    /// Copies the ink file as it is to `ink.svg.bak`, or the first free `ink-N.svg.bak`, beside
    /// it. Not an `.svg`, so nothing takes the copy for the page's ink or for a picture of it.
    fn keep_original(&self) -> std::io::Result<PathBuf> {
        let folder = self.file.parent().map(Path::to_path_buf).unwrap_or_default();
        for n in 1usize..=10_000 {
            let name = if n == 1 { format!("{FILE}.bak") } else { format!("ink-{n}.svg.bak") };
            let kept = folder.join(name);
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&kept) {
                Ok(mut out) => {
                    let mut original = std::fs::File::open(&self.file)?;
                    std::io::copy(&mut original, &mut out)?;
                    #[cfg(not(target_arch = "wasm32"))]
                    out.sync_all()?;
                    return Ok(kept);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "every name for keeping the original ink file is taken"))
    }

    /// Writes it again as a plain picture, beside the ink, for sending somewhere else.
    /// Returns where it was written.
    ///
    /// The picture goes into a file of its own, `ink-picture.svg` or the first of
    /// `ink-picture-2.svg`, `ink-picture-3.svg` … that is free. A file already there may be a
    /// picture saved earlier and kept on purpose, or something else of the owner's under that
    /// name, and is never written over (issue #158).
    pub fn save_plain(&self) -> std::io::Result<PathBuf> {
        let folder = self.file.parent().map(Path::to_path_buf).unwrap_or_default();
        std::fs::create_dir_all(&folder)?;
        let text = svg::write(&self.drawing, svg::Flavour::Plain);
        for n in 1usize..=10_000 {
            let name = if n == 1 { "ink-picture.svg".to_string() } else { format!("ink-picture-{n}.svg") };
            let plain = folder.join(name);
            // `create_new` refuses a name that is taken, even one taken a moment ago.
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&plain) {
                Ok(mut file) => {
                    use std::io::Write;
                    file.write_all(text.as_bytes())?;
                    return Ok(plain);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "every ink-picture name in this folder is taken"))
    }

    /// Moves the strokes of an old inserted sheet onto the page, and says how many came.
    /// The sheet's own file is left where it is: it is the owner's, and nothing here
    /// throws away a file it has only read.
    pub fn absorb(&mut self, page_dir: &Path, src: &str) -> usize {
        if !is_old_sheet(src) || page_dir.join("assets").is_symlink() || self.incomplete {
            return 0;
        }
        let file = page_dir.join(src.trim().replace('/', std::path::MAIN_SEPARATOR_STR));
        if !std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
            return 0;
        }
        let Ok(text) = std::fs::read_to_string(&file) else { return 0 };
        // Leave the picture reference in place unless we can import every stroke.
        if !svg::is_ink(&text) || !text.trim_end().ends_with("</svg>") {
            return 0;
        }
        let Ok((mut old, 0)) = svg::read(&text) else { return 0 };
        if old.strokes.len() > nocturne_ink::MAX_STROKES.saturating_sub(self.drawing.strokes.len()) {
            return 0;
        }
        nocturne_ink::arrange::remap_groups(&self.drawing, &mut old);
        let before = self.drawing.strokes.len();
        for stroke in old.strokes {
            self.drawing.add(stroke);
        }
        let came = self.drawing.strokes.len() - before;
        // These strokes were already on the page when it opened. The first
        // subsequent edit must undo back to the complete, migrated drawing.
        self.kept.extend_from_slice(&self.drawing.strokes[before..]);
        self.dirty |= came > 0;
        came
    }

    /// Takes the last change to the ink back, whatever it was, and keeps it for redo. Only a
    /// change made since the page was opened is taken back: ink that was already on the page
    /// is where the page starts, not a change, and undo used to delete it (issue #156).
    pub fn undo(&mut self) -> bool {
        self.let_go();
        self.settle();
        let Some((before, _)) = self.undo_steps.pop() else { return false };
        let after = self.apply_history(before);
        self.redo_steps.push(after);
        self.dirty = true;
        true
    }

    /// Puts back the change undo last took back, while nothing new has been done since.
    pub fn redo(&mut self) -> bool {
        self.let_go();
        self.settle();
        let Some(after) = self.redo_steps.pop() else { return false };
        let before = self.apply_history(after);
        self.undo_steps.push((before, std::time::Instant::now()));
        self.dirty = true;
        true
    }

    fn apply_history(&mut self, step: InkHistory) -> InkHistory {
        // History represents a suffix of the drawing in the corresponding state.
        let from = step.from.min(self.drawing.strokes.len());
        let old = self.drawing.strokes.split_off(from);
        self.drawing.strokes.extend(step.strokes);
        self.invalidate_render();
        self.kept.truncate(from);
        self.kept.extend(self.drawing.strokes[from..].iter().cloned());
        InkHistory { from, strokes: old, correction: step.correction }
    }

    /// Whether redo has anything to put back.
    pub fn can_redo(&self) -> bool {
        !self.redo_steps.is_empty()
    }

    pub fn strokes(&self) -> usize {
        self.drawing.strokes.len()
    }

    /// How many pen readings each stroke holds, in the order they were drawn.
    pub fn dab_counts(&self) -> Vec<usize> {
        self.drawing.strokes.iter().map(|s| s.dabs.len()).collect()
    }

    /// The pressure each stroke begins with, in the order they were drawn.
    pub fn first_pressures(&self) -> Vec<f32> {
        self.drawing.strokes.iter().filter_map(|s| s.dabs.first().map(|d| d.pressure)).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.drawing.is_empty() && self.drawing_now.is_none()
    }

    /// How many strokes are being held.
    pub fn holding(&self) -> usize {
        self.held.len()
    }

    pub(crate) fn selection(&self) -> nocturne_ink::arrange::Selection {
        nocturne_ink::arrange::Selection::new(&self.drawing, &self.held)
    }

    pub(crate) fn locked(&self) -> bool {
        self.held.iter().any(|&i| self.drawing.strokes.get(i).is_some_and(|s| s.locked))
    }

    /// Keep a locked background out of a lasso that also encloses editable
    /// foreground ink. The Select tool can still pick it up for unlocking.
    fn select(&mut self, mut indices: Vec<usize>) {
        if indices.iter().any(|&i| !self.drawing.strokes[i].locked) {
            indices.retain(|&i| !self.drawing.strokes[i].locked);
        }
        self.held = nocturne_ink::arrange::expand(&self.drawing, &indices);
    }

    /// Lets go of whatever is held, which is what happens when the tool changes or the
    /// page does.
    pub fn let_go(&mut self) {
        self.held.clear();
        self.loop_now.clear();
        self.grabbed = None;
        self.eraser_last = None;
        self.erased_since_press = false;
        self.predict_history.clear();
    }

    /// Sets the pointer travel threshold (in screen points) required before a grab begins moving
    /// held ink. Pass `0.0` for mouse/stylus input and `LONG_PRESS_MOVE_TOLERANCE_PTS` for fingers.
    pub fn set_grab_touch_slop(&mut self, slop: f32) {
        self.grab_touch_slop = if slop.is_finite() { slop.max(0.0) } else { 0.0 };
    }

    /// Cancels an active held-ink grab without committing a move, e.g. when a stationary long
    /// press on held ink opens the context menu instead of dragging.
    pub fn cancel_grab(&mut self) {
        if let Some((_, _, _, false)) = self.grabbed {
            self.grabbed = None;
        }
    }

    /// True while an ink stroke, erase drag, or held-ink grab is still in progress.
    #[must_use]
    pub fn gesture_active(&self) -> bool {
        self.drawing_now.is_some() || matches!(self.grabbed, Some((_, _, _, true))) || self.eraser_last.is_some()
    }

    /// True while any ink tool drag (lasso loop, active grab, stroke, or erase) is in flight.
    #[must_use]
    pub fn is_tool_drag_active(&self) -> bool {
        !self.loop_now.is_empty() || self.grabbed.is_some() || self.drawing_now.is_some() || self.eraser_last.is_some()
    }

    fn with_kept(mut self) -> Pad {
        self.kept = self.drawing.strokes.clone();
        self
    }

    /// Ends a change once the hand is off: what the ink was before it becomes a step undo can go
    /// back to. Called by the window when no button is down, so a drag is one step, not one a frame.
    pub fn settle(&mut self) {
        if !self.touched || self.gesture_active() {
            return;
        }
        self.touched = false;
        let before = if let Some(from) = self.append_from.take().filter(|&from| from == self.kept.len() && from < self.drawing.strokes.len()) {
            self.kept.extend(self.drawing.strokes[from..].iter().cloned());
            InkHistory { from, strokes: Vec::new(), correction: false }
        } else if self.drawing.strokes == self.kept {
            return;
        } else {
            let strokes = std::mem::replace(&mut self.kept, self.drawing.strokes.clone());
            InkHistory { from: 0, strokes, correction: false }
        };
        self.undo_steps.push((before, std::time::Instant::now()));
        if let Some((from, original)) = self.correction_history.take() {
            self.undo_steps.push((InkHistory { from, strokes: vec![original], correction: true }, std::time::Instant::now()));
        }
        self.redo_steps.clear();
        if self.undo_steps.len() > INK_UNDO_STEPS {
            self.undo_steps.remove(0);
        }
    }

    fn add_stroke(&mut self, stroke: Stroke) -> bool {
        let from = self.drawing.strokes.len();
        let added = self.drawing.add(stroke);
        if added && !self.touched && self.append_from.is_none() {
            self.append_from = Some(from);
        }
        added
    }

    /// When the change undo would take back was made, if there is one.
    pub(crate) fn newest_is_shape_correction(&self) -> bool {
        self.undo_steps.last().is_some_and(|(history, _)| history.correction)
    }

    pub fn newest_change(&self) -> Option<std::time::Instant> {
        self.undo_steps.last().map(|(_, when)| *when)
    }

    /// Whether undo has anything to take back: a change made since the page was opened.
    pub fn can_undo(&self) -> bool {
        !self.undo_steps.is_empty()
    }

    /// Picks up every stroke a selection box touches; `rect` is two corners in page points.
    pub fn hold_touching(&mut self, rect: (f32, f32, f32, f32)) {
        self.let_go();
        self.select(pick::touching(&self.drawing, rect));
    }

    /// Moves the held ink by (`dx`, `dy`) page points: the boxes picked up with it were moved.
    pub fn move_held(&mut self, dx: f32, dy: f32) {
        if self.held.is_empty() || self.locked() || (dx == 0.0 && dy == 0.0) {
            return;
        }
        pick::move_by(&mut self.drawing, &self.held, dx, dy);
        self.refresh_held();
        self.dirty = true;
        self.touched = true;
    }

    /// How far the held ink was moved by hand since this was last asked, if at all.
    pub fn take_shift(&mut self) -> Option<(f32, f32)> {
        let shift = std::mem::take(&mut self.shift);
        (shift != (0.0, 0.0)).then_some(shift)
    }

    /// The box round each stroke, in page points, in the drawing's order.
    pub fn stroke_bounds(&self) -> Vec<[f32; 4]> {
        self.map_bounds().to_vec()
    }

    pub(crate) fn map_data(&mut self) -> (&[[f32; 4]], &mut crate::minimap::Overview) {
        let cache = self.render.get_mut();
        cache.update(&self.drawing.strokes);
        (&cache.bounds, &mut cache.overview)
    }

    pub(crate) fn map_bounds(&self) -> std::cell::Ref<'_, [[f32; 4]]> {
        self.render.borrow_mut().update(&self.drawing.strokes);
        std::cell::Ref::map(self.render.borrow(), |cache| cache.bounds.as_slice())
    }

    fn invalidate_render(&mut self) {
        *self.render.get_mut() = InkRenderCache::default();
        self.append_from = None;
    }

    /// Moves each stroke by its own amount, in page points, in the drawing's order (Collect All,
    /// issue #23). True when any moved.
    pub fn move_each(&mut self, by: &[(f32, f32)]) -> bool {
        let mut moved = false;
        let mut groups = std::collections::BTreeMap::new();
        for (i, &delta) in by.iter().enumerate().take(self.drawing.strokes.len()) {
            let stroke = &self.drawing.strokes[i];
            if stroke.locked {
                continue;
            }
            // Collect All assigns a separate destination to every stroke.
            // Keep each group's geometry by sharing the first member's offset.
            let (dx, dy) = if stroke.group == 0 { delta } else { *groups.entry(stroke.group).or_insert(delta) };
            if dx != 0.0 || dy != 0.0 {
                pick::move_by(&mut self.drawing, &[i], dx, dy);
                moved = true;
            }
        }
        self.dirty |= moved;
        self.touched |= moved;
        if moved {
            self.invalidate_render();
        }
        moved
    }
    /// Insert Space (issue #164): every stroke whose top is at or below `y`, in page points,
    /// moves down by `dy`, or up when `dy` is negative. True when any moved.
    pub fn shift_below(&mut self, y: f32, dy: f32) -> bool {
        if pick::shift_below(&mut self.drawing, y, dy) == 0 {
            return false;
        }
        self.invalidate_render();
        self.dirty = true;
        self.touched = true;
        true
    }

    /// The box round all the ink on the page, in page points.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let mut cache = self.render.borrow_mut();
        cache.update(&self.drawing.strokes);
        cache.content.map(|rect| [rect.min.x, rect.min.y, rect.max.x, rect.max.y])
    }

    /// Throws away the held ink and says whether any went.
    pub fn delete_held(&mut self) -> bool {
        if self.locked() {
            return false;
        }
        let went = pick::remove(&mut self.drawing, &self.held) > 0;
        self.let_go();
        if went {
            self.invalidate_render();
        }
        self.dirty |= went;
        self.touched |= went;
        went
    }

    /// Copies of the held strokes, in the order they sit in the drawing.
    #[must_use]
    pub fn held_strokes(&self) -> Vec<Stroke> {
        let mut indices: Vec<usize> = self.held.iter().copied().filter(|&i| i < self.drawing.strokes.len()).collect();
        indices.sort_unstable();
        indices.dedup();
        indices.into_iter().filter_map(|i| self.drawing.strokes.get(i).cloned()).collect()
    }

    /// Sample directly from the selection. A slider drag must not copy and sort
    /// the entire drawing for each new angle.
    pub(super) fn held_preview(&self) -> impl Iterator<Item = &Stroke> {
        self.held.iter().step_by(self.held.len().div_ceil(2048).max(1)).filter_map(|&i| self.drawing.strokes.get(i))
    }

    pub fn rotate_held(&mut self, degrees: i16) -> bool {
        self.transform_held(|drawing, held| pick::rotate(drawing, held, degrees))
    }

    pub fn arrange_held(&mut self, operation: nocturne_ink::arrange::Arrange) -> bool {
        self.transform_held(|drawing, held| operation.apply(drawing, held))
    }

    pub fn flip_held(&mut self, horizontal: bool) -> bool {
        self.transform_held(|drawing, held| pick::flip(drawing, held, horizontal))
    }

    /// Keep the resulting outline selected so it can be transformed or recoloured immediately.
    pub fn fit_held(&mut self) -> bool {
        self.transform_held(|drawing, held| {
            let Some(index) = nocturne_ink::shapes::fit_selection(drawing, held) else { return false };
            held.clear();
            held.push(index);
            true
        })
    }

    fn transform_held(&mut self, apply: impl FnOnce(&mut Drawing, &mut Vec<usize>) -> bool) -> bool {
        if self.is_tool_drag_active() || !apply(&mut self.drawing, &mut self.held) {
            return false;
        }
        self.invalidate_render();
        self.dirty = true;
        self.touched = true;
        true
    }

    pub fn recolour_held(&mut self, colour: Rgb) -> bool {
        if self.locked() {
            return false;
        }
        let mut changed = false;
        for &i in &self.held {
            if let Some(stroke) = self.drawing.strokes.get_mut(i)
                && stroke.colour != colour
            {
                stroke.colour = colour;
                changed = true;
            }
        }
        self.dirty |= changed;
        self.touched |= changed;
        if changed {
            self.invalidate_render();
        }
        changed
    }

    pub fn paste_strokes(&mut self, drawing: Drawing, at: (f32, f32)) -> bool {
        self.paste_strokes_detailed(drawing, at).is_added()
    }

    /// Pastes as many strokes from `drawing` as fit within [`nocturne_ink::MAX_STROKES`], centred
    /// on `at`, returning a structured outcome so callers can report page-full or partial pastes.
    pub fn paste_strokes_detailed(&mut self, mut drawing: Drawing, at: (f32, f32)) -> PasteResult {
        let total = drawing.strokes.len();
        if drawing.is_empty() || !at.0.is_finite() || !at.1.is_finite() {
            return PasteResult::Empty;
        }
        let have = self.drawing.strokes.len();
        let mut room = nocturne_ink::MAX_STROKES.saturating_sub(have);
        if room == 0 {
            return PasteResult::PageFull { have, max: nocturne_ink::MAX_STROKES };
        }
        if total > room {
            // Reserve whole groups in first-appearance order. Their members
            // can be interleaved with other strokes in the paint order.
            let mut counts = std::collections::BTreeMap::new();
            for s in &drawing.strokes {
                if s.group != 0 {
                    *counts.entry(s.group).or_insert(0_usize) += 1;
                }
            }
            let mut admitted = std::collections::BTreeMap::new();
            drawing.strokes.retain(|s| {
                let mut reserve = |n| {
                    let Some(left) = room.checked_sub(n) else { return false };
                    room = left;
                    true
                };
                if s.group == 0 { reserve(1) } else { *admitted.entry(s.group).or_insert_with(|| reserve(counts[&s.group])) }
            });
            if drawing.strokes.is_empty() {
                return PasteResult::PageFull { have, max: nocturne_ink::MAX_STROKES };
            }
        }
        let indices: Vec<_> = (0..drawing.strokes.len()).collect();
        let Some((x0, y0, x1, y1)) = pick::bounds(&drawing, &indices) else {
            return PasteResult::Empty;
        };
        nocturne_ink::arrange::remap_groups(&self.drawing, &mut drawing);
        for stroke in &mut drawing.strokes {
            stroke.locked = false;
        }
        // Bound the offset once for the selection. Clamping each reading
        // independently would flatten a copy near the edge of the SVG range.
        let mut dx = at.0 - (x0 + x1) * 0.5;
        let mut dy = at.1 - (y0 + y1) * 0.5;
        for stroke in &drawing.strokes {
            for dab in &stroke.dabs {
                dx = dx.max(-1.0e6 - dab.x).min(1.0e6 - dab.x);
                dy = dy.max(-1.0e6 - dab.y).min(1.0e6 - dab.y);
            }
        }
        pick::move_by(&mut drawing, &indices, dx, dy);
        let start = self.drawing.strokes.len();
        for stroke in drawing.strokes {
            if !self.add_stroke(stroke) && self.drawing.strokes.len() >= nocturne_ink::MAX_STROKES {
                break;
            }
        }
        let end = self.drawing.strokes.len();
        if start == end {
            return PasteResult::Empty;
        }
        self.held = (start..end).collect();
        self.dirty = true;
        self.touched = true;
        PasteResult::Added { pasted: end - start, total }
    }

    /// The box round the held ink, `[x0, y0, x1, y1]` in page points, when any is held.
    #[must_use]
    pub fn held_bounds(&self) -> Option<[f32; 4]> {
        if self.held.is_empty() {
            return None;
        }
        // Painting and the minimap already calculated each pressure-sensitive
        // outline. Reuse those bounds for handles, hit testing and the preview.
        let bounds = self.map_bounds();
        self.held
            .iter()
            .filter_map(|&i| bounds.get(i).copied().filter(|_| !self.drawing.strokes[i].is_empty()))
            .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
    }

    /// Removes every stroke in `snapshot` one-for-one if all of them are still in the drawing.
    /// If the snapshot is empty or any stroke changed in the meantime, removes nothing.
    pub fn remove_exact_strokes(&mut self, snapshot: &[Stroke]) -> bool {
        let Some(targets) = self.exact_stroke_indices(snapshot) else { return false };
        for idx in targets.into_iter().rev() {
            self.drawing.strokes.remove(idx);
        }
        self.invalidate_render();
        self.let_go();
        self.dirty = true;
        self.touched = true;
        true
    }

    /// Finds each stroke in `snapshot` one-for-one if all of them are still in the drawing
    /// untouched. An empty snapshot or a changed stroke means there is nothing to remove.
    pub(crate) fn exact_stroke_indices(&self, snapshot: &[Stroke]) -> Option<Vec<usize>> {
        if snapshot.is_empty() || snapshot.iter().any(|s| s.locked) {
            return None;
        }
        let mut targets: Vec<usize> = Vec::with_capacity(snapshot.len());
        for want in snapshot {
            let idx = self.drawing.strokes.iter().enumerate().position(|(i, have)| !targets.contains(&i) && have == want)?;
            targets.push(idx);
        }
        targets.sort_unstable();
        Some(targets)
    }

    /// Saves the drawing without the strokes found by `exact_stroke_indices`. An unsuccessful
    /// save restores those strokes in their original order and leaves the selection intact.
    pub(crate) fn save_removing_strokes_at(&mut self, targets: Vec<usize>) -> std::io::Result<()> {
        self.settle();
        let removed: Vec<_> = targets.into_iter().rev().map(|idx| (idx, self.drawing.strokes.remove(idx))).collect();
        let was_dirty = self.has_unsaved_changes();
        self.dirty = true;
        if let Err(e) = self.save() {
            for (idx, stroke) in removed.into_iter().rev() {
                self.drawing.strokes.insert(idx, stroke);
            }
            self.dirty = was_dirty;
            return Err(e);
        }
        self.let_go();
        self.touched = true;
        self.invalidate_render();
        self.settle();
        Ok(())
    }
}

/// Where held ink can be taken hold of on screen this frame, for the boxes under it: a press
/// there is on the ink, not away from what is selected.
pub fn held_area(ctx: &egui::Context) -> Option<egui::Rect> {
    ctx.data(|d| d.get_temp::<egui::Rect>(held_area_id()))
}

/// Where the window asks the ink layer to take the press that is down now as its own: for the
/// one frame after a pen touching the page picked up a pen (issue #9).
pub fn claim_press_id() -> egui::Id {
    egui::Id::new("nocturne-ink-claim-press")
}

/// Asks the ink layer, the next time it is drawn, to take the press that is down as its own.
pub fn claim_press(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(claim_press_id(), true));
}

fn held_area_id() -> egui::Id {
    egui::Id::new("inkpad-held-area")
}

fn held_handles_id() -> egui::Id {
    egui::Id::new("inkpad-held-handles")
}

/// Outcome of [`Pad::paste_strokes_detailed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteResult {
    /// Added `pasted` out of `total` clipboard strokes (partial when `pasted < total`).
    Added { pasted: usize, total: usize },
    /// The clipboard drawing had no finite strokes to paste.
    Empty,
    /// No complete group or stroke fits under [`nocturne_ink::MAX_STROKES`].
    PageFull { have: usize, max: usize },
}

impl PasteResult {
    #[must_use]
    pub fn is_added(self) -> bool {
        matches!(self, PasteResult::Added { .. })
    }
}

/// True when `pos` lands on one of the held-ink selection's four corner resize handles (not the box body).
pub fn held_corner_at(ctx: &egui::Context, pos: egui::Pos2) -> bool {
    ctx.data(|d| d.get_temp::<[egui::Rect; 4]>(held_handles_id())).is_some_and(|rects| rects.iter().any(|r| r.contains(pos)))
}

/// True when `pos` lands on an active held-ink selection box or one of its oversized corner handles.
pub fn held_handle_at(ctx: &egui::Context, pos: egui::Pos2) -> bool {
    if held_area(ctx).is_some_and(|r| r.contains(pos)) {
        return true;
    }
    held_corner_at(ctx, pos)
}

pub(crate) fn clear_held_hit_cache(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.remove::<egui::Rect>(held_area_id());
        d.remove::<[egui::Rect; 4]>(held_handles_id());
    });
}

fn update_held_hit_cache(
    ctx: &egui::Context,
    body: egui::Rect,
    origin: egui::Pos2,
    pad: &Pad,
    zoom: f32,
    handle_reach: f32,
) -> Option<((f32, f32, f32, f32), egui::Rect, egui::Rect)> {
    let b: (f32, f32, f32, f32) = pad.held_bounds()?.into();
    let held_box = egui::Rect::from_min_max(origin + vec2(b.0 * zoom, b.1 * zoom), origin + vec2(b.2 * zoom, b.3 * zoom)).expand(3.0);
    let area = held_box.intersect(body);
    let interact_area = held_box.expand(handle_reach).intersect(body);
    let corners = [held_box.left_top(), held_box.right_top(), held_box.left_bottom(), held_box.right_bottom()]
        .map(|corner| egui::Rect::from_center_size(corner, vec2(handle_reach * 2.0, handle_reach * 2.0)).intersect(body));
    ctx.data_mut(|d| {
        d.insert_temp(held_area_id(), area);
        d.insert_temp(held_handles_id(), corners);
    });
    Some((b, held_box, interact_area))
}

/// Moves or scales `pad.held` from its initial `was` bounds by `(dx, dy)` page points.
/// Does nothing when `(dx, dy) == (0.0, 0.0)` so an initial grab frame never jumps or stretches.
fn apply_grab_transform(pad: &mut Pad, was: (f32, f32, f32, f32), grab: Grab, dx: f32, dy: f32, track_shift: bool) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    let (x0, y0, x1, y1) = was;
    let now = pad.held_bounds().map(Into::into).unwrap_or(was);
    match grab {
        Grab::Move => {
            let step = (x0 + dx - now.0, y0 + dy - now.1);
            pick::move_by(&mut pad.drawing, &pad.held, step.0, step.1);
            if track_shift {
                pad.shift = (pad.shift.0 + step.0, pad.shift.1 + step.1);
            }
        }
        Grab::Corner(right, bottom) => {
            let (ox, oy) = (if right { x0 } else { x1 }, if bottom { y0 } else { y1 });
            let orig_w = (x1 - x0).max(0.001);
            let orig_h = (y1 - y0).max(0.001);
            let want_w = if right { orig_w + dx } else { orig_w - dx };
            let want_h = if bottom { orig_h + dy } else { orig_h - dy };
            let have_w = (now.2 - now.0).max(0.001);
            let have_h = (now.3 - now.1).max(0.001);
            let min_w = orig_w.min(4.0);
            let min_h = orig_h.min(4.0);
            let fx = if dx == 0.0 && (have_w - orig_w).abs() < 1e-4 { 1.0 } else { want_w.max(min_w) / have_w };
            let fy = if dy == 0.0 && (have_h - orig_h).abs() < 1e-4 { 1.0 } else { want_h.max(min_h) / have_h };
            pick::scale_about(&mut pad.drawing, &pad.held, ox, oy, fx, fy);
        }
    }
    pad.refresh_held();
}

/// Returns the page-space bounds and screen-space selection box around `held`, if any strokes exist.
fn held_box_rect(pad: &Pad, origin: egui::Pos2, zoom: f32) -> (Option<(f32, f32, f32, f32)>, Option<egui::Rect>) {
    let bounds = pad.held_bounds().map(Into::into);
    let rect =
        bounds.map(|(x0, y0, x1, y1)| egui::Rect::from_min_max(origin + vec2(x0 * zoom, y0 * zoom), origin + vec2(x1 * zoom, y1 * zoom)).expand(3.0));
    (bounds, rect)
}

/// Advances an active move or corner-resize grab while `down` is held, or finishes it on release.
/// Returns `true` when the grab finished and committed a change.
fn step_grab(ui: &Ui, pad: &mut Pad, down: bool, here: Option<egui::Pos2>, zoom: f32) -> bool {
    let Some((from, was, grab, moved)) = pad.grabbed else {
        return false;
    };
    if down {
        if let Some(here_pos) = here {
            // For finger grabs, require travel past `grab_touch_slop` before moving or scaling so
            // a stationary long press (with slight finger jitter) opens the menu without drifting ink.
            if !moved && pad.grab_touch_slop > 0.0 && here_pos.distance(from) <= pad.grab_touch_slop {
                return false;
            }
            // The ink follows the pointer from where it was taken hold of, so a
            // long drag cannot drift away from the hand.
            let z = zoom.max(0.01);
            let (dx, dy) = ((here_pos.x - from.x) / z, (here_pos.y - from.y) / z);
            if dx != 0.0 || dy != 0.0 {
                apply_grab_transform(pad, was, grab, dx, dy, false);
                if let Some(g) = pad.grabbed.as_mut() {
                    g.3 = true;
                }
            }
            ui.ctx().request_repaint();
        }
        false
    } else {
        pad.grabbed = None;
        moved
    }
}

/// Cursor icon for `Pointer::Lasso`: reflects active grabs, hover over held-ink handles/body, or crosshair.
fn lasso_cursor(pad: &Pad, origin: egui::Pos2, zoom: f32, handle_reach: f32, here: Option<egui::Pos2>) -> egui::CursorIcon {
    match pad.grabbed {
        Some((_, _, Grab::Move, _)) => egui::CursorIcon::Grabbing,
        Some((_, _, Grab::Corner(r, b), _)) if r == b => egui::CursorIcon::ResizeNwSe,
        Some((_, _, Grab::Corner(..), _)) => egui::CursorIcon::ResizeNeSw,
        None if pad.loop_now.is_empty() && !pad.held.is_empty() => {
            let (_, held_box) = held_box_rect(pad, origin, zoom);
            match (held_box, here) {
                (Some(box_), Some(pos)) => match grab_corner(box_, pos, handle_reach) {
                    Some(Grab::Corner(r, b)) if r == b => egui::CursorIcon::ResizeNwSe,
                    Some(Grab::Corner(..)) => egui::CursorIcon::ResizeNeSw,
                    _ if box_.contains(pos) => egui::CursorIcon::Grab,
                    _ => egui::CursorIcon::Crosshair,
                },
                _ => egui::CursorIcon::Crosshair,
            }
        }
        None => egui::CursorIcon::Crosshair,
    }
}

/// Held ink in the ordinary pointer (a selection box picked it up): a drag inside its box moves
/// it, one on a corner stretches it, Delete throws it away and Escape lets go. Only the box
/// takes the pointer, so the words and boxes around it are as they always are.
#[allow(clippy::too_many_arguments)]
fn held_in_write(
    ui: &mut Ui,
    origin: egui::Pos2,
    pad: &mut Pad,
    zoom: f32,
    handle_reach: f32,
    b: (f32, f32, f32, f32),
    held_box: egui::Rect,
    area: egui::Rect,
) -> bool {
    if pad.locked() {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            pad.let_go();
        }
        return false;
    }
    let resp = ui.interact(area, ui.id().with("ink-held"), Sense::drag());
    let here = ui.ctx().pointer_interact_pos();
    if resp.hovered() || resp.dragged() {
        let corner = pad.grabbed.map(|(_, _, g, _)| g).or_else(|| here.and_then(|p| grab_corner(held_box, p, handle_reach)));
        ui.ctx().set_cursor_icon(match corner {
            Some(Grab::Corner(right, bottom)) if right == bottom => egui::CursorIcon::ResizeNwSe,
            Some(Grab::Corner(..)) => egui::CursorIcon::ResizeNeSw,
            _ => egui::CursorIcon::Move,
        });
    }
    // Ctrl and a click on held ink takes the stroke under it out of what is held, or puts it in.
    let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
    if resp.clicked()
        && ctrl
        && let Some(here) = here
    {
        let z = zoom.max(0.01);
        let (x, y) = ((here.x - origin.x) / z, (here.y - origin.y) / z);
        if let Some(i) = pad.pick_at(x, y, 3.0) {
            let unit = nocturne_ink::arrange::expand(&pad.drawing, &[i]);
            if pad.held.contains(&i) {
                pad.held.retain(|idx| unit.binary_search(idx).is_err());
            } else {
                let mut selected = std::mem::take(&mut pad.held);
                selected.extend(unit);
                pad.select(selected);
            }
        }
        return false;
    }
    if resp.drag_started()
        && let Some(from) = ui.input(|i| i.pointer.press_origin()).or(here)
    {
        pad.grabbed = Some((from, b, grab_corner(held_box, from, handle_reach).unwrap_or(Grab::Move), false));
    }
    let mut changed = false;
    if let Some((from, was, grab, moved)) = pad.grabbed {
        if resp.dragged() {
            if let Some(here) = here {
                let z = zoom.max(0.01);
                let (dx, dy) = ((here.x - from.x) / z, (here.y - from.y) / z);
                if dx != 0.0 || dy != 0.0 {
                    apply_grab_transform(pad, was, grab, dx, dy, true);
                    if let Some(g) = pad.grabbed.as_mut() {
                        g.3 = true;
                    }
                }
                ui.ctx().request_repaint();
            }
        } else {
            pad.grabbed = None;
            changed = moved;
        }
    }
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        pad.let_go();
    } else if !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)) {
        changed |= pad.delete_held();
    }
    changed
}

/// How near a corner of the box the pointer has to be to take hold of it in mouse mode.
const HANDLE: f32 = 9.0;
/// Oversized touch/stylus corner handle reach (32x32pt hit square).
const TOUCH_HANDLE: f32 = 16.0;

/// Draws a page's ink over the page, and takes what the pen does to it. `body` is the
/// rectangle the page's words were drawn in; the ink is kept in that rectangle's own
/// coordinates. `hit` is the part of `body` that may take the pointer, so page chrome such as
/// scroll bars can be left out. Returns true when the ink changed.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    body: egui::Rect,
    hit: egui::Rect,
    origin: egui::Pos2,
    pad: &mut Pad,
    pen: Pen,
    pressure: f32,
    t: &Tokens,
    zoom: f32,
) -> bool {
    show_with_input_and_handles(ui, body, hit, origin, pad, pen, pressure, t, zoom, true, false, false)
}

/// Like [`show`], with explicit stroke gating for tablet scroll-vs-draw separation and multi-touch
/// cancellation.
#[allow(clippy::too_many_arguments)]
pub fn show_with_input(
    ui: &mut Ui,
    body: egui::Rect,
    hit: egui::Rect,
    origin: egui::Pos2,
    pad: &mut Pad,
    pen: Pen,
    pressure: f32,
    t: &Tokens,
    zoom: f32,
    allow_stroke: bool,
    cancel_uncommitted: bool,
) -> bool {
    show_with_input_and_handles(ui, body, hit, origin, pad, pen, pressure, t, zoom, allow_stroke, cancel_uncommitted, false)
}

/// Like [`show_with_input`], with Butterfly-style touch handle sizing when `touch_handles` is true.
#[allow(clippy::too_many_arguments)]
pub fn show_with_input_and_handles(
    ui: &mut Ui,
    body: egui::Rect,
    hit: egui::Rect,
    origin: egui::Pos2,
    pad: &mut Pad,
    pen: Pen,
    pressure: f32,
    t: &Tokens,
    zoom: f32,
    allow_stroke: bool,
    cancel_uncommitted: bool,
    touch_handles: bool,
) -> bool {
    use crate::ribbon::Pointer;
    let handle_reach = if touch_handles { TOUCH_HANDLE } else { HANDLE };
    // A move or a stretch of held ink cut short (a second finger landing, or the page taking the
    // touch back) has already moved the ink on every frame it lasted, and in the ordinary pointer
    // the selected boxes went with it. The ink stays where the hand left it, and that is a change
    // like a finished drag: saved, and a step undo can take back.
    let mut dropped_grab = false;
    if cancel_uncommitted {
        pad.drawing_now = None;
        pad.rest = None;
        pad.held_shape = None;
        pad.predict_history.clear();
        pad.shape_from = None;
        pad.eraser_last = None;
        pad.erased_since_press = false;
        pad.loop_now.clear();
        dropped_grab = pad.grabbed.take().is_some_and(|(.., moved)| moved);
        pad.dirty |= dropped_grab;
        pad.touched |= dropped_grab;
    }
    let dark_page = crate::theme::luminance(t.editor) < DARK_PAGE;
    // A pen that writes while a palm rests on the glass: the window's pointer is the palm's, so
    // where the pen is and whether it is down are read from the pen's own touch instead.
    let pen_frame = ui.ctx().data(|d| d.get_temp::<crate::stylus::StylusFrame>(crate::stylus::StylusFrame::id()));
    let stylus_lifted = pen_frame.as_ref().is_some_and(|pen| !pen.down);
    if pen_frame.is_none() {
        pad.pen_on_page = false;
    }
    // Painting on the layer, not through the ui, so ink outside text remains visible. Cut off
    // where the view ends as well as the page: a scrolled page reaches above the view, and this
    // layer sits above the ribbon.
    let clip = body.intersect(ui.clip_rect());
    let painter = ui.ctx().layer_painter(ui.layer_id()).with_clip_rect(clip);
    let pixels_per_point = ui.ctx().pixels_per_point();
    let view = InkView { origin, zoom, pixels_per_point, dark: dark_page };
    let before_input = pad.drawing.strokes.len();
    pad.render.get_mut().paint(&painter, &pad.drawing.strokes, view);
    let accepts_ink = allow_stroke && matches!(pen.pointer, Pointer::Draw | Pointer::Shape(_));
    if !accepts_ink && let Some(stroke) = &pad.drawing_now {
        painter.add(view.stroke_shape(stroke));
    }

    // A pen or a rubber in the hand means the ink is not being held any more.
    if matches!(pen.pointer, Pointer::Draw | Pointer::Erase) && !pad.held.is_empty() {
        pad.let_go();
    }
    // What is held is outlined wherever the pointer is, so it is plain what a move or a
    // delete would take.
    if !pad.held.is_empty()
        && let Some([x0, y0, x1, y1]) = pad.held_bounds()
    {
        let box_ = egui::Rect::from_min_max(origin + vec2(x0 * zoom, y0 * zoom), origin + vec2(x1 * zoom, y1 * zoom)).expand(3.0);
        painter.rect_stroke(box_, 2.0, egui::Stroke::new(1.0, t.accent), egui::StrokeKind::Outside);
        for corner in [box_.left_top(), box_.right_top(), box_.left_bottom(), box_.right_bottom()].into_iter().filter(|_| !pad.locked()) {
            if touch_handles {
                painter.circle_filled(corner, 7.0, t.editor);
                painter.circle_stroke(corner, 7.0, egui::Stroke::new(2.0, t.accent));
            } else {
                painter.rect_filled(egui::Rect::from_center_size(corner, vec2(7.0, 7.0)), 1.0, t.accent);
            }
        }
    }
    if !pad.loop_now.is_empty() {
        let path: Vec<egui::Pos2> = pad.loop_now.iter().map(|(x, y)| origin + vec2(*x * zoom, *y * zoom)).collect();
        painter.add(egui::Shape::line(path, egui::Stroke::new(1.2, t.accent)));
    }

    if pen.pointer == Pointer::Write {
        pad.eraser_last = None;
        pad.predict_history.clear();
        // A selection box being drawn: the writing it would take is outlined, so it can be aimed.
        if let Some(shown) = crate::containers::selection_preview(ui.ctx()) {
            let to_ink = |p: egui::Pos2| ((p.x - origin.x) / zoom.max(0.01), (p.y - origin.y) / zoom.max(0.01));
            let (a, b) = (to_ink(shown.min), to_ink(shown.max));
            for i in pick::touching(&pad.drawing, (a.0, a.1, b.0, b.1)) {
                if let Some((x0, y0, x1, y1)) = pick::bounds(&pad.drawing, &[i]) {
                    let r = egui::Rect::from_min_max(origin + vec2(x0 * zoom, y0 * zoom), origin + vec2(x1 * zoom, y1 * zoom)).expand(3.0);
                    painter.rect_stroke(r, 2.0, egui::Stroke::new(1.0, t.accent), egui::StrokeKind::Outside);
                }
            }
        }
        // The tool was put down mid-stroke; keep what was drawn rather than losing it.
        let mut changed = false;
        if let Some(stroke) = pad.drawing_now.take() {
            changed = pad.add_stroke(stroke);
        }
        // Ink a selection box picked up can be moved, stretched and deleted in the ordinary
        // pointer too.
        if pad.held.is_empty() {
            clear_held_hit_cache(ui.ctx());
        } else if let Some((b, held_box, area)) = update_held_hit_cache(ui.ctx(), body, origin, pad, zoom, handle_reach) {
            if allow_stroke {
                changed |= held_in_write(ui, origin, pad, zoom, handle_reach, b, held_box, area);
            } else {
                changed |= pad.grabbed.take().is_some_and(|(.., moved)| moved);
            }
        } else {
            pad.let_go();
            clear_held_hit_cache(ui.ctx());
        }
        changed |= dropped_grab;
        pad.dirty |= changed;
        pad.touched |= changed;
        if stylus_lifted {
            pad.settle();
        }
        return changed;
    }

    clear_held_hit_cache(ui.ctx());
    if !allow_stroke {
        if matches!(pen.pointer, Pointer::Lasso | Pointer::Pick) {
            // Keep the ink layer claiming pointer presses even when stroke input is disabled
            // (for example, finger origin without finger-drawing or a blocking overlay), so
            // presses never fall through to page labels underneath and trigger text-selection scroll.
            let _ = ui.interact(hit, ui.id().with("ink-layer"), Sense::click_and_drag());
        }
        let mut changed = false;
        let had_stroke = if let Some(stroke) = pad.drawing_now.take() {
            changed = pad.add_stroke(stroke);
            changed
        } else {
            false
        };
        pad.predict_history.clear();
        pad.shape_from = None;
        pad.eraser_last = None;
        changed |= pad.grabbed.take().is_some_and(|(.., moved)| moved);
        if !pad.held.is_empty() && update_held_hit_cache(ui.ctx(), body, origin, pad, zoom, handle_reach).is_none() {
            pad.let_go();
            clear_held_hit_cache(ui.ctx());
        }
        changed |= dropped_grab;
        pad.dirty |= changed;
        pad.touched |= changed;
        if had_stroke || stylus_lifted {
            pad.settle();
        }
        return changed;
    }

    // While a pen is in hand the whole page belongs to it, so this goes on last and over
    // everything: a press must not land in the words underneath and move the caret.
    // Foreground overlays (minimap, Pencil tool pill, scrollbars, popups) sit at Order::Foreground
    // above ink-overlay (Order::Middle) and keep their own presses.
    let over_foreground = ui
        .ctx()
        .pointer_interact_pos()
        .or_else(|| ui.ctx().pointer_latest_pos())
        .and_then(|p| ui.ctx().layer_id_at(p))
        .is_some_and(|l| l.order >= egui::Order::Foreground);
    let layer = ui.id().with("ink-layer");
    // A pen that came down on the page while the caret was the pointer has just picked up a
    // pen (issue #9). Its press began before this layer was here, so egui gave it to whatever
    // was under it last frame: hand it to the layer, so the touch that switched the tool also
    // draws.
    let claimed = ui.data_mut(|d| d.remove_temp::<bool>(claim_press_id())).unwrap_or(false);
    if claimed && ui.input(|i| i.pointer.primary_down()) && !over_foreground {
        ui.ctx().set_dragged_id(layer);
    }
    let resp = ui.interact(hit, layer, Sense::click_and_drag());
    // The pen's own contact, when a palm holds the pointer. The pen is on the page when it came
    // down inside it with nothing laid over it there (a toolbar, a menu, a dialog), or when it
    // had just picked the pen tool up by touching the page; it stays on the page until it lifts.
    if let Some(pen) = &pen_frame {
        let page_is_on_top = ui.ctx().layer_id_at(pen.pos).is_none_or(|l| l.order == egui::Order::Background);
        if pen.down && ((pen.landed && hit.contains(pen.pos) && page_is_on_top) || claimed) {
            pad.pen_on_page = true;
        }
    }
    let primary_down = ui.input(|i| i.pointer.primary_down());
    if pen.pointer == Pointer::Laser {
        laser(ui, &painter, body, origin, zoom, resp.is_pointer_button_down_on() && primary_down && !over_foreground);
        return dropped_grab;
    }

    // Not egui's drag, which only begins once the pointer has travelled far enough: a pen
    // put down and lifted in one place is a dot, and a dot is ink.
    // Gate on `primary_down` so a right-click or iPad long-press context click (Secondary)
    // never starts a stroke or replaces a lasso selection with an empty loop.
    let stroke_in_flight = pad.drawing_now.is_some() || pad.eraser_last.is_some() || !pad.loop_now.is_empty() || pad.grabbed.is_some();
    let (down, here) = match &pen_frame {
        Some(pen) => (pen.down && (pad.pen_on_page || stroke_in_flight), Some(pen.pos)),
        None => (resp.is_pointer_button_down_on() && primary_down && (!over_foreground || stroke_in_flight), ui.ctx().pointer_interact_pos()),
    };
    if pen_frame.as_ref().is_some_and(|pen| !pen.down) {
        pad.pen_on_page = false;
    }
    let at = here.filter(|p| body.contains(*p)).map(|p| ((p.x - origin.x) / zoom, (p.y - origin.y) / zoom));
    // The eraser shows how much it covers, while it is on the page.
    if pen.pointer == Pointer::Erase
        && let Some(centre) = here.filter(|p| body.contains(*p) && (down || !over_foreground))
    {
        let radius = (pen.eraser_width / 2.0).max(0.5) * zoom;
        painter.circle_filled(centre, radius, t.accent.gamma_multiply(if down { 0.16 } else { 0.07 }));
        painter.circle_stroke(centre, radius, egui::Stroke::new(1.0, t.accent.gamma_multiply(0.8)));
    }
    if pen.pointer != Pointer::Erase {
        pad.eraser_last = None;
        pad.erased_since_press = false;
    }
    let mut changed = false;
    match pen.pointer {
        Pointer::Erase => {
            let previous = pad.eraser_last;
            if down || previous.is_some() {
                let mut path: Vec<_> = previous.into_iter().collect();
                match &pen_frame {
                    Some(frame) => path.extend(
                        frame.moves.iter().filter(|(p, _)| body.contains(*p)).map(|(p, _)| ((p.x - origin.x) / zoom, (p.y - origin.y) / zoom)),
                    ),
                    None => path.extend(frame_moves(ui, body, origin, zoom, pressure, previous.is_some()).into_iter().map(|(x, y, _)| (x, y))),
                }
                // A mouse can hover after release in the same frame. Only
                // append its final position while it is actually pressed.
                if down {
                    path.extend(at);
                }
                path.dedup();
                if path.len() == 1 && previous.is_none() {
                    path.push(path[0]); // stationary tap
                }
                if path.len() >= 2 {
                    changed = pad.erase_path(&path, (pen.eraser_width / 2.).max(0.5), pen.pixel_eraser);
                    pad.erased_since_press |= changed;
                }
            }
            if !down && pad.erased_since_press {
                pad.finished_erase_gesture = true;
                pad.erased_since_press = false;
            }
            pad.eraser_last = at.filter(|_| down);
        }
        Pointer::Draw => {
            let continuing_stroke = pad.drawing_now.is_some();
            if down && pad.drawing_now.is_none() {
                pad.predict_history.clear();
                pad.rest = None;
                pad.held_shape = None;
                pad.held_original = None;
                let mut stroke = Stroke::with_curve(pen.tool, pen.colour, pen.width, pen.gain, pen.curve);
                stroke.opacity = f32::from(pen.opacity.min(100)) / 100.0;
                pad.drawing_now = Some(stroke);
            }
            if let Some(stroke) = pad.drawing_now.as_mut() {
                // Every movement the pointer made this frame, not only where it ended: a pen
                // reports far more often than the window draws, and one point a frame turned a
                // quick curve into straight lines. Each keeps the force of the touch reported
                // just before it (a pen's pressure), or the frame's pressure for a mouse. The
                // frame the pen is lifted in still counts the movements made before it lifted.
                // A stroke that was made straight takes no more readings: only its end moves.
                let moves = match &pen_frame {
                    _ if pad.held_shape.is_some() => Vec::new(),
                    Some(pen) => pen
                        .moves
                        .iter()
                        .filter(|(p, _)| body.contains(*p))
                        .map(|(p, force)| ((p.x - origin.x) / zoom, (p.y - origin.y) / zoom, force.clamp(0.0, 1.0)))
                        .collect(),
                    None => frame_moves(ui, body, origin, zoom, pressure, continuing_stroke),
                };
                let (now_secs, stable_dt) = ui.input(|i| (i.time, f64::from(i.stable_dt).clamp(1e-4, 0.05)));
                if !moves.is_empty() {
                    if pad.predict_history.last().is_some_and(|last| now_secs - last.time_secs > 0.1) {
                        pad.predict_history.clear();
                    }
                    let count = moves.len();
                    for (idx, (x, y, force)) in moves.iter().enumerate() {
                        let dab = Dab::new(*x, *y, *force);
                        add_stabilized(stroke, dab, pen.stabilization, zoom);
                        if down {
                            #[allow(clippy::cast_precision_loss)]
                            let frac = (idx + 1) as f64 / count as f64;
                            let mut t_secs = now_secs - stable_dt * (1.0 - frac);
                            if let Some(prev) = pad.predict_history.last()
                                && t_secs <= prev.time_secs
                            {
                                t_secs = prev.time_secs + 1.1e-4;
                            }
                            pad.predict_history.push(TimedDab { dab, time_secs: t_secs });
                        }
                    }
                    if pad.predict_history.len() > 16 {
                        let drop = pad.predict_history.len() - 16;
                        pad.predict_history.drain(..drop);
                    }
                }
                // A pen put down and held still moves nowhere: where it rests is the point.
                if let Some((x, y)) = at.filter(|_| down && moves.is_empty() && pad.held_shape.is_none()) {
                    let dab = Dab::new(x, y, pressure);
                    stroke.add(dab);
                    let t_secs = pad.predict_history.last().map_or(now_secs, |prev| now_secs.max(prev.time_secs + 1.1e-4));
                    pad.predict_history.push(TimedDab { dab, time_secs: t_secs });
                    if pad.predict_history.len() > 16 {
                        let drop = pad.predict_history.len() - 16;
                        pad.predict_history.drain(..drop);
                    }
                }
                if let Some(shape) = pad.held_shape {
                    if matches!(shape, HeldShape::Line)
                        && let (Some((x, y)), [first, last]) = (at.filter(|_| down), stroke.dabs.as_mut_slice())
                    {
                        *last = Dab::new(x, y, first.pressure);
                    }
                    pad.predict_history.clear();
                } else if pen.hold_to_straighten
                    && down
                    && let Some((x, y)) = at
                {
                    match pad.rest.filter(|rest| (rest.at.0 - x).hypot(rest.at.1 - y) * zoom <= HOLD_DRIFT) {
                        Some(rest) if !rest.checked && now_secs - rest.since >= HOLD_TO_STRAIGHTEN_SECS => {
                            pad.rest = Some(Rest { checked: true, ..rest });
                            // Undo must recover the full freehand stroke, including
                            // movements ignored by the shape fit.
                            let original = stroke.clone();
                            pad.held_shape = straighten(stroke, rest.drawn.min(stroke.dabs.len()), (x, y), zoom);
                            if pad.held_shape.is_some() {
                                pad.held_original = Some(original);
                                pad.predict_history.clear();
                            }
                        }
                        // A short arrowhead can fit entirely within HOLD_DRIFT.
                        // Include the end of the gesture, then ignore small shifts
                        // and pressure noise for the rest of the two-second hold.
                        Some(rest) if !rest.checked && now_secs - rest.since <= 0.15 => {
                            pad.rest = Some(Rest { drawn: stroke.dabs.len(), ..rest });
                        }
                        Some(_) => {}
                        None => pad.rest = Some(Rest { at: (x, y), since: now_secs, drawn: stroke.dabs.len(), checked: false }),
                    }
                }
                // The stroke is painted as it grows, so the line follows the pen rather than
                // appearing when it is lifted.
                ui.ctx().request_repaint();
            }
            if !down {
                pad.predict_history.clear();
                pad.rest = None;
                pad.held_shape = None;
                if let Some(mut stroke) = pad.drawing_now.take() {
                    if pen.beautify && pad.held_original.is_none() {
                        beautify(&mut stroke);
                    }
                    let from = pad.drawing.strokes.len();
                    changed = pad.add_stroke(stroke);
                    if changed && let Some(original) = pad.held_original.take() {
                        pad.correction_history = Some((from, original));
                    }
                }
            }
        }
        Pointer::Shape(shape) => {
            // The drag gives the two corners the shape is drawn between: it follows the
            // pointer while the button is down, and is laid down when it is let go.
            if down {
                if let Some((x, y)) = at {
                    let from = *pad.shape_from.get_or_insert((x, y));
                    let dabs = nocturne_ink::shapes::trace(shape, from, (x, y), 0.6);
                    let mut stroke = Stroke::with_curve(pen.tool, pen.colour, pen.width, pen.gain, pen.curve);
                    stroke.opacity = f32::from(pen.opacity.min(100)) / 100.0;
                    for dab in dabs {
                        stroke.add(dab);
                    }
                    pad.drawing_now = Some(stroke);
                    ui.ctx().request_repaint();
                }
            } else {
                pad.shape_from = None;
                if let Some(stroke) = pad.drawing_now.take() {
                    changed = pad.add_stroke(stroke);
                }
            }
        }
        Pointer::Lasso => {
            if !pad.held.is_empty()
                && !pad.locked()
                && down
                && pad.grabbed.is_none()
                && pad.loop_now.is_empty()
                && let Some(here_pos) = here
            {
                let (held_bounds, held_box) = held_box_rect(pad, origin, zoom);
                let corner = held_box.and_then(|b| grab_corner(b, here_pos, handle_reach));
                match (corner, held_box, held_bounds) {
                    (Some(c), _, Some(bounds)) => pad.grabbed = Some((here_pos, bounds, c, false)),
                    (None, Some(b), Some(bounds)) if b.contains(here_pos) => pad.grabbed = Some((here_pos, bounds, Grab::Move, false)),
                    _ => {
                        if let Some((x, y)) = at {
                            pad.loop_now.push((x, y));
                            ui.ctx().request_repaint();
                        }
                    }
                }
            }
            if pad.grabbed.is_some() {
                changed |= step_grab(ui, pad, down, here, zoom);
            } else if down {
                if let Some((x, y)) = at {
                    // Only every few points: a loop of every frame's position is far more
                    // than a ray-casting test needs, and it is thrown away at the end.
                    if pad.loop_now.last().is_none_or(|(lx, ly)| (lx - x).hypot(ly - y) > 2.0) {
                        pad.loop_now.push((x, y));
                    }
                    ui.ctx().request_repaint();
                }
            } else if !pad.loop_now.is_empty() {
                let loop_ = std::mem::take(&mut pad.loop_now);
                pad.select(pick::inside(&pad.drawing, &loop_));
            }
        }
        Pointer::Pick => {
            let (held_bounds, held_box) = if pad.locked() { (None, None) } else { held_box_rect(pad, origin, zoom) };
            if down
                && pad.grabbed.is_none()
                && let Some(here_pos) = here
            {
                // A press on a corner stretches, inside the box moves, on a stroke picks
                // that stroke up, and anywhere else lets go. Keep the unexpanded page bounds
                // so the initial grab frame never jumps or stretches by the visual padding.
                let corner = held_box.and_then(|b| grab_corner(b, here_pos, handle_reach));
                let pick_radius = if touch_handles { 10.0 / zoom.max(0.15) } else { 3.0 };
                match (corner, held_box, held_bounds, at) {
                    (Some(c), _, Some(bounds), _) => pad.grabbed = Some((here_pos, bounds, c, false)),
                    (None, Some(b), Some(bounds), _) if b.contains(here_pos) => pad.grabbed = Some((here_pos, bounds, Grab::Move, false)),
                    (_, _, _, Some((x, y))) => match pad.pick_at(x, y, pick_radius) {
                        Some(i) => {
                            pad.select(vec![i]);
                            if !pad.locked()
                                && let Some(b) = pick::bounds(&pad.drawing, &pad.held)
                            {
                                pad.grabbed = Some((here_pos, b, Grab::Move, false));
                            }
                        }
                        None => pad.let_go(),
                    },
                    _ => {}
                }
            }
            changed |= step_grab(ui, pad, down, here, zoom);
        }
        Pointer::Write | Pointer::Pan | Pointer::Laser => {}
    }
    // Escape lets go of held ink in Lasso/Pick; Delete throws away whatever is held, unless a text field owns the keyboard.
    if !pad.held.is_empty() && !ui.ctx().egui_wants_keyboard_input() {
        if matches!(pen.pointer, Pointer::Lasso | Pointer::Pick) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            pad.let_go();
        } else if ui.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)) {
            changed |= pad.delete_held();
        }
    }
    // Use this frame's pen samples. Painting the old trail before processing input
    // would make the visible ink an entire display frame behind the pencil.
    if accepts_ink {
        if let Some(stroke) = &pad.drawing_now {
            let predicted = if down && pen.pointer == Pointer::Draw {
                nocturne_ink::predict_tail(&pad.predict_history, nocturne_ink::PredictionConfig::default())
            } else {
                Vec::new()
            };
            let shape = if predicted.is_empty() {
                view.stroke_shape(stroke)
            } else {
                let mut stroke = stroke.clone();
                stroke.dabs.extend(predicted);
                view.stroke_shape(&stroke)
            };
            painter.add(shape);
        } else if let Some(stroke) = pad.drawing.strokes.get(before_input) {
            painter.add(view.stroke_shape(stroke));
        }
    }
    ui.ctx().set_cursor_icon(match pen.pointer {
        Pointer::Erase => egui::CursorIcon::NotAllowed,
        Pointer::Lasso => lasso_cursor(pad, origin, zoom, handle_reach, here),
        Pointer::Pick => egui::CursorIcon::Grab,
        // The page itself moves under the hand (the window does the moving, `app.rs`).
        Pointer::Pan if resp.is_pointer_button_down_on() => egui::CursorIcon::Grabbing,
        Pointer::Pan => egui::CursorIcon::Grab,
        _ => egui::CursorIcon::Crosshair,
    });
    if pad.held.is_empty() {
        clear_held_hit_cache(ui.ctx());
    } else if update_held_hit_cache(ui.ctx(), body, origin, pad, zoom, handle_reach).is_none() {
        pad.let_go();
        clear_held_hit_cache(ui.ctx());
    }
    changed |= dropped_grab;
    pad.dirty |= changed;
    pad.touched |= changed;
    if stylus_lifted || !down {
        pad.settle();
    }
    changed
}

/// The corner of `box_` the pointer has hold of, if it is near one. The two flags say
/// which way that corner moves: right, and down.
fn grab_corner(box_: egui::Rect, at: egui::Pos2, reach: f32) -> Option<Grab> {
    if box_.width() < reach * 2.2 || box_.height() < reach * 2.2 {
        let core = box_.shrink2(vec2((box_.width() * 0.25).min(reach * 0.5), (box_.height() * 0.25).min(reach * 0.5)));
        if core.contains(at) {
            return None;
        }
    }
    let corners = [
        (box_.right_bottom(), Grab::Corner(true, true)),
        (box_.left_bottom(), Grab::Corner(false, true)),
        (box_.right_top(), Grab::Corner(true, false)),
        (box_.left_top(), Grab::Corner(false, false)),
    ];
    corners
        .into_iter()
        .filter(|(c, _)| (c.x - at.x).abs() <= reach && (c.y - at.y).abs() <= reach)
        .min_by(|(a, _), (b, _)| a.distance_sq(at).total_cmp(&b.distance_sq(at)))
        .map(|(_, grab)| grab)
}

fn stroke_shape_lod(origin: egui::Pos2, stroke: &Stroke, zoom: f32, dark_page: bool) -> egui::Shape {
    let shown = shown_colour(stroke.colour, dark_page);
    let opacity = if stroke.tool == Tool::Pencil { 0.66 } else { stroke.tool.opacity() } * stroke.opacity;
    let colour = egui::Color32::from_rgb(shown.0, shown.1, shown.2).gamma_multiply(opacity);
    let width = (stroke.width * zoom).max(0.8);
    if stroke.dabs.len() == 1 {
        let d = &stroke.dabs[0];
        return egui::Shape::circle_filled(origin + vec2(d.x * zoom, d.y * zoom), width * 0.5, colour);
    }
    let mut pts = Vec::with_capacity(stroke.dabs.len().min(64));
    for (idx, d) in stroke.dabs.iter().enumerate() {
        let p = origin + vec2(d.x * zoom, d.y * zoom);
        let is_end = idx + 1 == stroke.dabs.len();
        if pts.last().is_none_or(|prev: &egui::Pos2| is_end || prev.distance_sq(p) >= 0.64) {
            pts.push(p);
        }
    }
    if pts.len() >= 2 { egui::Shape::line(pts, egui::Stroke::new(width, colour)) } else { egui::Shape::Noop }
}

/// One stroke, as triangles between the two edges of its ribbon, with a round cap at each
/// end. The edges are the ones the saved outline is built from, so the screen and the file
/// show the same shape.
/// A page darker than this (relative luminance) shows dark ink light.
pub(crate) const DARK_PAGE: f32 = 0.2;

/// The colour a stroke is drawn in. On a dark page, ink that is dark and has no real colour
/// (black, the dark greys) is drawn as its light opposite, as OneNote's dark mode does, so the
/// default black pen reads (issue #317). The saved colour is untouched: the same stroke is black
/// again on a light page and in the SVG. Coloured ink keeps its colour.
/// The laser pointer's red, bright enough to be seen on a light page and a dark one.
pub const LASER: egui::Color32 = egui::Color32::from_rgb(235, 30, 45);

/// How long a laser trail takes to fade, in seconds.
pub const LASER_FADE: f64 = 0.8;

fn laser_trail_id() -> egui::Id {
    egui::Id::new("laser-trail")
}

/// One place the laser has been: page points from the page's origin, when, and whether it
/// began a new drag (so two drags are not joined by a line).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaserPoint {
    pub x: f32,
    pub y: f32,
    pub at: f64,
    pub starts: bool,
}

/// Where the laser has been in the last [`LASER_FADE`] seconds. Kept in the window's
/// memory, never in the drawing.
pub fn laser_trail(ctx: &egui::Context) -> Vec<LaserPoint> {
    ctx.data(|d| d.get_temp::<Vec<LaserPoint>>(laser_trail_id())).unwrap_or_default()
}

/// Forgets the trail, when the laser is put down.
pub fn clear_laser(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_temp::<Vec<LaserPoint>>(laser_trail_id()));
}

/// Draw > Laser Pointer (issue #289): the pointer is a red dot over the page, and while the
/// button is down it leaves a trail that fades within a second. The trail is kept against the
/// page, so it scrolls and zooms with what it points at. Nothing here touches the drawing.
fn laser(ui: &Ui, painter: &egui::Painter, body: egui::Rect, origin: egui::Pos2, zoom: f32, down: bool) {
    let (now, pressed) = ui.input(|i| (i.time, i.pointer.any_pressed()));
    let over = ui.ctx().pointer_hover_pos().filter(|p| body.contains(*p));
    ui.ctx().set_cursor_icon(if over.is_some() { egui::CursorIcon::None } else { egui::CursorIcon::Default });
    let mut trail = laser_trail(ui.ctx());
    trail.retain(|p| now - p.at < LASER_FADE);
    if down && let Some(p) = over {
        let starts = pressed || trail.last().is_none();
        trail.push(LaserPoint { x: (p.x - origin.x) / zoom, y: (p.y - origin.y) / zoom, at: now, starts });
    }
    let put = |x: f32, y: f32| egui::pos2(origin.x + x * zoom, origin.y + y * zoom);
    for pair in trail.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b.starts {
            continue;
        }
        // Fresh at the pointer, gone at the far end.
        #[allow(clippy::cast_possible_truncation)]
        let left = (1.0 - (now - b.at) / LASER_FADE).clamp(0.0, 1.0) as f32;
        let width = 5.0 * left.max(0.3);
        painter.line_segment([put(a.x, a.y), put(b.x, b.y)], egui::Stroke::new(width, LASER.gamma_multiply(left)));
        painter.circle_filled(put(b.x, b.y), width / 2.0, LASER.gamma_multiply(left));
    }
    if let Some(p) = over {
        painter.circle_filled(p, 9.0, LASER.gamma_multiply(0.25));
        painter.circle_filled(p, 5.0, LASER);
    }
    if !trail.is_empty() {
        ui.ctx().request_repaint();
    }
    ui.ctx().data_mut(|d| d.insert_temp(laser_trail_id(), trail));
}

pub fn shown_colour(colour: Rgb, dark_page: bool) -> Rgb {
    let Rgb(r, g, b) = colour;
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let neutral_and_dark = hi - lo <= 40 && hi <= 96;
    if dark_page && neutral_and_dark { Rgb(255 - r, 255 - g, 255 - b) } else { colour }
}

pub fn paint_stroke(painter: &egui::Painter, origin: egui::Pos2, stroke: &Stroke) {
    painter.add(stroke_shape(origin, stroke, stroke.colour, painter.ctx().pixels_per_point(), 1.0));
}

fn stroke_shape(origin: egui::Pos2, stroke: &Stroke, Rgb(r, g, b): Rgb, pixels_per_point: f32, zoom: f32) -> egui::Shape {
    let colour = egui::Color32::from_rgb(r, g, b).gamma_multiply(stroke.tool.opacity() * stroke.opacity);
    let put = |x: f32, y: f32| egui::pos2(origin.x + x * zoom, origin.y + y * zoom);
    let (left, right) = shape::sides(stroke);
    if left.len() < 2 {
        // A dot: one reading, so there is no ribbon, only a blob.
        return stroke.dabs.first().map_or(egui::Shape::Noop, |d| {
            let ink = if stroke.tool == Tool::Pencil { colour.gamma_multiply(0.66) } else { colour };
            egui::Shape::circle_filled(put(d.x, d.y), shape::width_at(stroke, d.pressure) * zoom / 2.0, ink)
        });
    }
    // egui smooths the edges of the shapes it builds itself, but not of a mesh: a ribbon of bare
    // triangles has hard, stair-stepped edges. So each edge gets a fringe one screen pixel wide
    // that fades from the ink to nothing, the way egui feathers its own lines: the ink edge sits
    // half a pixel inside the outline and the faded edge half a pixel outside.
    let edge_softness = match stroke.tool {
        Tool::Pen | Tool::Highlighter => 1.0,
        Tool::Pencil => 1.55,
        Tool::FountainPen => 0.9,
        Tool::BrushPen => 1.25,
    };
    let feather = edge_softness / pixels_per_point;
    let clear = egui::Color32::TRANSPARENT;
    let mut mesh = egui::Mesh::default();
    let mut across = egui::vec2(0.0, 1.0);
    let graphite = stroke.tool == Tool::Pencil;
    let brush = stroke.tool == Tool::BrushPen;
    let lanes = if graphite || brush { 5 } else { 4 };
    let texture = |p: egui::Pos2, base: f32, variation: f32| {
        let local = (p - origin) / zoom;
        colour.gamma_multiply(base + variation * shape::paper_grain(local.x, local.y))
    };
    for (l, r) in left.iter().zip(&right) {
        let (l, r) = (put(l.0, l.1), put(r.0, r.1));
        // From the right edge to the left; a point of no width keeps the last direction.
        if let Some(d) = Some(l - r).filter(|d| d.length() > 1e-4) {
            across = d.normalized();
        }
        let half = across * (feather / 2.0).min((l - r).length() * 0.45);
        let left_inside = l - half;
        let right_inside = r + half;
        mesh.colored_vertex(l + half, clear);
        if graphite {
            mesh.colored_vertex(left_inside, texture(left_inside, 0.30, 0.48));
            let middle = l.lerp(r, 0.5);
            mesh.colored_vertex(middle, texture(middle, 0.54, 0.38));
            mesh.colored_vertex(right_inside, texture(right_inside, 0.30, 0.48));
        } else if brush {
            mesh.colored_vertex(left_inside, texture(left_inside, 0.82, 0.18));
            mesh.colored_vertex(l.lerp(r, 0.5), colour);
            mesh.colored_vertex(right_inside, texture(right_inside, 0.82, 0.18));
        } else {
            mesh.colored_vertex(left_inside, colour);
            mesh.colored_vertex(right_inside, colour);
        }
        mesh.colored_vertex(r - half, clear);
    }
    #[allow(clippy::cast_possible_truncation)]
    for i in 0..(left.len() as u32 - 1) {
        let (a, b) = (i * lanes, (i + 1) * lanes);
        // Left fringe, the ink between the edges, right fringe.
        for k in 0..lanes - 1 {
            mesh.add_triangle(a + k, a + k + 1, b + k);
            mesh.add_triangle(a + k + 1, b + k, b + k + 1);
        }
    }
    // Only the outward halves belong to the caps. Full circles would paint translucent
    // ink twice over the ribbon's ends, leaving darker patches within one highlighter stroke.
    let colour = if graphite { colour.gamma_multiply(0.66) } else { colour };
    let line = shape::centre(stroke);
    if let [first, next, ..] = line.as_slice() {
        round_cap(
            &mut mesh,
            put(first.x, first.y),
            vec2(first.x - next.x, first.y - next.y),
            vec2(-1.0, 0.0),
            shape::width_at(stroke, first.pressure) * zoom / 2.0,
            feather,
            colour,
        );
    }
    if let [.., before, last] = line.as_slice() {
        round_cap(
            &mut mesh,
            put(last.x, last.y),
            vec2(last.x - before.x, last.y - before.y),
            vec2(1.0, 0.0),
            shape::width_at(stroke, last.pressure) * zoom / 2.0,
            feather,
            colour,
        );
    }
    egui::Shape::mesh(mesh)
}

/// A non-overlapping half disc, with the same physical-pixel fringe as the ribbon.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss, clippy::cast_sign_loss)]
fn round_cap(
    mesh: &mut egui::Mesh,
    centre: egui::Pos2,
    direction: egui::Vec2,
    fallback: egui::Vec2,
    radius: f32,
    feather: f32,
    colour: egui::Color32,
) {
    let length = direction.length();
    let outward = if length > f32::EPSILON { direction / length } else { fallback };
    let across = vec2(-outward.y, outward.x);
    let inner = (radius - feather / 2.0).max(0.0);
    let outer = radius + feather / 2.0;
    // Keep a broad or zoomed cap smooth, without making thin strokes needlessly dense.
    let segments = ((radius / feather).sqrt() * 3.0).ceil().clamp(6.0, 128.0) as u32;
    let base = mesh.vertices.len() as u32;
    mesh.colored_vertex(centre, colour);
    for i in 0..=segments {
        let normal = if i == 0 {
            -across
        } else if i == segments {
            across
        } else {
            let angle = std::f32::consts::PI * (i as f32 / segments as f32 - 0.5);
            outward * angle.cos() + across * angle.sin()
        };
        mesh.colored_vertex(centre + normal * inner, colour);
        mesh.colored_vertex(centre + normal * outer, egui::Color32::TRANSPARENT);
        if i > 0 {
            let a = base + 1 + (i - 1) * 2;
            let b = a + 2;
            mesh.add_triangle(base, a, b);
            mesh.add_triangle(a, a + 1, b);
            mesh.add_triangle(a + 1, b + 1, b);
        }
    }
}

/// The pointer's movements over `body` this frame, in page points, each with the force of the
/// touch reported just before it, or `pressure` until one is (a mouse reports none).
fn frame_moves(ui: &Ui, body: egui::Rect, origin: egui::Pos2, zoom: f32, pressure: f32, continuing_stroke: bool) -> Vec<(f32, f32, f32)> {
    ui.input(|i| {
        let mut force = pressure;
        let mut contact = continuing_stroke;
        let mut moves = Vec::new();
        for event in &i.events {
            match event {
                egui::Event::Touch { force: Some(f), .. } if f.is_finite() => force = f.clamp(0.0, 1.0),
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } => {
                    contact = *pressed;
                    // A batch can include hover moves before contact or after release.
                    // The button position itself preserves a deliberate stationary dot.
                    if contact && body.contains(*pos) {
                        moves.push(((pos.x - origin.x) / zoom, (pos.y - origin.y) / zoom, force));
                    }
                }
                egui::Event::PointerMoved(p) if contact && body.contains(*p) => {
                    moves.push(((p.x - origin.x) / zoom, (p.y - origin.y) / zoom, force));
                }
                _ => {}
            }
        }
        moves
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_drawing_reuses_old_bounds_and_journals_only_the_new_stroke() {
        let temp = nocturne_store::testing::TempDir::new("ink-large-drawing");
        let mut pad = Pad::of_page(temp.path());
        for index in 0..2_048 {
            let y = f32::from(index as u16) * 24.0;
            let mut stroke = Stroke::new(Tool::Pen, Rgb::BLACK, 3.0);
            stroke.add(Dab::new(40.0, y, 0.5));
            stroke.add(Dab::new(60.0, y + 4.0, 0.7));
            assert!(pad.add_stroke(stroke));
            pad.touched = true;
            pad.settle();
        }
        let bounds_before = pad.bounds().expect("ink bounds");
        assert_eq!(pad.render.borrow().chunks.len(), 2_048 / STROKES_PER_CHUNK);
        assert!(pad.undo_steps.iter().all(|(change, _)| change.from > 0 && change.strokes.is_empty()));
        assert!(pad.add_stroke(stroke(-300.0)));
        pad.touched = true;
        pad.settle();
        assert!(pad.bounds().expect("expanded ink bounds")[0] < bounds_before[0]);
        assert!(pad.undo());
        assert_eq!(pad.bounds(), Some(bounds_before));
        assert!(pad.redo());
        assert_eq!(pad.strokes(), 2_049);
    }

    #[test]
    fn grouped_ink_selects_moves_locks_and_pastes_independently_across_reloads() {
        use nocturne_ink::arrange::Arrange;
        let temp = nocturne_store::testing::TempDir::new("ink-stacking");
        let mut pad = Pad::of_page(temp.path());
        for x in [20., 80., 165.] {
            assert!(pad.add_stroke(stroke(x)));
        }
        pad.touched = true;
        pad.settle();
        pad.hold_touching((15., 20., 115., 60.));
        assert!(pad.arrange_held(Arrange::Group));
        pad.settle();
        pad.let_go();
        pad.hold_touching((15., 20., 55., 60.));
        assert_eq!(pad.holding(), 2);
        assert!(pad.arrange_held(Arrange::Lock));
        pad.settle();
        pad.save().expect("grouped ink");
        let mut pad = Pad::of_page(temp.path());
        pad.hold_touching((15., 20., 55., 60.));
        let original = pad.drawing.clone();
        assert_eq!(pad.holding(), 2);
        assert!(pad.locked());
        assert!(!pad.erase_path(&[(30., 0.), (30., 80.)], 4., false));
        assert!(!pad.erase_path(&[(30., 0.), (30., 80.)], 4., true));
        assert!(!pad.rotate_held(90));
        assert!(!pad.recolour_held(Rgb::BLACK));
        assert!(!pad.delete_held());
        pad.move_held(30., 20.);
        assert_eq!(pad.drawing, original);
        let clipboard = svg::write_selection(&pad.held_strokes());
        assert!(pad.paste_strokes(svg::read(&clipboard).expect("clipboard").0, (400., 40.)));
        pad.settle();
        assert_eq!(pad.holding(), 2);
        assert!(!pad.locked());
        assert_ne!(pad.drawing.strokes[0].group, pad.drawing.strokes[3].group);
        assert!(pad.undo());
        pad.hold_touching((15., 20., 55., 60.));
        assert!(pad.arrange_held(Arrange::Unlock));
        pad.settle();
        assert!(pad.rotate_held(90));
        pad.settle();
        assert!(pad.undo() && pad.undo());
        assert_eq!(pad.drawing.strokes, original.strokes);
    }

    #[test]
    fn imported_sheet_is_a_complete_undo_baseline_and_never_partially_loaded() {
        let temp = TempDir::new("ink-import-whole");
        let dir = temp.path();
        let mut pad = Pad::of_page(dir);
        let src = "assets/drawing-1.svg";
        std::fs::create_dir(dir.join("assets")).expect("assets");
        let path = dir.join(src);
        let mut sheet = Drawing::new(100., 100.);
        for x in [20., 80.] {
            let mut s = stroke(x);
            s.group = 1;
            assert!(sheet.add(s));
        }
        std::fs::write(&path, svg::write(&sheet, svg::Flavour::Plain)).expect("write flat");
        assert_eq!(pad.absorb(dir, src), 0);
        let original = svg::write(&sheet, svg::Flavour::Editable);
        std::fs::write(&path, &original).expect("write editable");
        assert!(!is_old_sheet("assets/drawing-x/other.svg"));
        assert_eq!(pad.absorb(dir, src), 2);
        pad.hold_touching((15., 20., 55., 60.));
        assert_eq!(pad.holding(), 2);
        assert!(pad.delete_held());
        pad.settle();
        assert!(pad.undo());
        assert_eq!(pad.drawing.strokes, sheet.strokes);
        pad.drawing.strokes.resize(nocturne_ink::MAX_STROKES - 1, stroke(0.));
        assert_eq!(pad.absorb(dir, src), 0);
        assert_eq!(pad.strokes(), nocturne_ink::MAX_STROKES - 1);
        assert_eq!(std::fs::read_to_string(path).expect("still there"), original);
    }

    #[test]
    fn grouped_paste_reserves_interleaved_members_and_preserves_geometry_at_the_page_limit() {
        let mut pad = Pad::temporary();
        let mut clip = Drawing::new(100., 100.);
        for (x, group) in [(0., 1), (50., 0), (100., 1)] {
            let mut s = stroke(x);
            s.group = group;
            assert!(clip.add(s));
        }
        let max = nocturne_ink::MAX_STROKES;
        pad.drawing.strokes.resize(max - 2, stroke(0.));
        assert_eq!(pad.paste_strokes_detailed(clip.clone(), (1.0e6, 40.)), PasteResult::Added { pasted: 2, total: 3 });
        let pasted = pad.held_strokes();
        assert_eq!(pasted.len(), 2);
        assert_ne!(pasted[0].group, 0);
        assert_eq!(pasted[0].group, pasted[1].group);
        assert_eq!(pasted[1].dabs[1].x - pasted[0].dabs[0].x, 130.);
        clip.strokes.remove(1);
        let mut short = Pad::temporary();
        short.drawing.strokes.resize(max - 1, stroke(0.));
        assert_eq!(short.paste_strokes_detailed(clip, (0., 40.)), PasteResult::PageFull { have: max - 1, max });
        assert_eq!(short.strokes(), max - 1);
    }

    #[test]
    fn cut_group_fragments_survive_save_undo_and_redo() {
        let temp = TempDir::new("ink-group-cut");
        let mut pad = Pad::of_page(temp.path());
        for x in [0., 100.] {
            let mut s = stroke(x);
            s.group = 12;
            assert!(pad.add_stroke(s));
        }
        pad.touched = true;
        pad.settle();
        let original = pad.drawing.strokes.clone();
        assert!(pad.erase_path(&[(115., 0.), (115., 80.)], 2., true));
        pad.touched = true;
        pad.settle();
        let cut = pad.drawing.strokes.clone();
        assert_eq!(cut.len(), 3);
        assert!(cut.iter().all(|s| s.group == 12));
        assert!(pad.undo());
        assert_eq!(pad.drawing.strokes, original);
        assert!(pad.redo());
        assert_eq!(pad.drawing.strokes, cut);
        pad.save().expect("save");
        let mut reopened = Pad::of_page(temp.path());
        reopened.hold_touching((0., 20., 35., 60.));
        assert_eq!(reopened.holding(), 3);
    }

    #[test]
    fn minimap_tracks_dense_page_appends_edits_and_reuses_marks_when_panning() {
        let mut pad = Pad::temporary();
        let check = |pad: &mut Pad| {
            let (bounds, map) = pad.map_data();
            assert_eq!(map.extent(bounds), Some(crate::minimap::content_bounds_page(&[], bounds)));
            let marks = map.marks(bounds, 0.1).expect("dense page");
            let fresh = crate::minimap::Overview::default().marks(bounds, 0.1).expect("fresh");
            assert_eq!(marks, fresh);
            assert!(std::sync::Arc::ptr_eq(&marks, &map.marks(bounds, 0.1001).expect("pan")));
        };
        for index in 0..2048 {
            assert!(pad.add_stroke(stroke(index as f32 * 100.)));
        }
        pad.touched = true;
        pad.settle();
        check(&mut pad);
        assert!(pad.add_stroke(stroke(-500.)));
        pad.touched = true;
        pad.settle();
        check(&mut pad);
        assert!(pad.undo());
        check(&mut pad);
        pad.hold_touching((0., 20., 40., 60.));
        pad.move_held(-200., -200.);
        check(&mut pad);
        pad.settle();
        assert!(pad.erase_path(&[(110., 10.), (110., 70.)], 2., true));
        check(&mut pad);
        // Trimming the leftmost stroke changes the extent and projection
        // without changing the array length, including on undo and redo.
        pad.touched = true;
        pad.settle();
        let count = pad.strokes();
        let left = pad.bounds().expect("bounds")[0];
        assert!(pad.erase_path(&[(-200., -180.), (-200., -140.)], 4., true));
        assert_eq!(pad.strokes(), count);
        assert!(pad.bounds().expect("trimmed")[0] > left);
        check(&mut pad);
        pad.touched = true;
        pad.settle();
        assert!(pad.undo());
        check(&mut pad);
        assert!(pad.redo());
        check(&mut pad);
    }

    #[test]
    fn dense_erase_and_drag_reuse_geometry_and_keep_pick_bounds_current() {
        let mut pad = Pad::temporary();
        for index in 0..2_048 {
            assert!(pad.add_stroke(stroke(index as f32 * 100.)));
        }
        pad.touched = true;
        pad.settle();
        let original = pad.drawing.clone();
        let _ = pad.bounds();
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(300., 200.));
        let view = InkView { origin: egui::Pos2::ZERO, zoom: 1., pixels_per_point: 1., dark: false };
        let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(rect), ..Default::default() }, |ui| {
            pad.render.get_mut().paint(&ui.painter_at(rect), &pad.drawing.strokes, view);
        });
        output.textures_delta.clear();
        let Some(egui::Shape::Mesh(mesh)) = pad.render.borrow().shapes[2].clone() else { panic!("mesh") };
        assert_eq!(pad.pick_at(210., 40., 1.), Some(2));
        let cut = [(110., 10.), (110., 70.)];
        assert!(!pad.erase_path(&[(60., 0.), (60., 80.)], 2., false));
        assert!(pad.erase_path(&cut, 2., true));
        assert_eq!(pad.strokes(), 2049);
        let Some(egui::Shape::Mesh(after)) = pad.render.borrow().shapes[3].clone() else { panic!("cached") };
        assert!(std::sync::Arc::ptr_eq(&mesh, &after));
        assert_eq!(pad.pick_at(110., 40., 0.), None);
        assert_eq!(pad.pick_at(210., 40., 1.), Some(3));
        pad.touched = true;
        pad.settle();
        pad.hold_touching((0., 20., 40., 60.));
        pad.move_held(-200., -200.);
        pad.settle();
        assert_eq!(pad.pick_at(-190., -160., 1.), Some(0));
        assert_eq!(pad.pick_at(10., 40., 1.), None);
        assert_eq!(pad.bounds(), pad.drawing.bounds().map(Into::into));
        let cache = pad.render.get_mut();
        assert!(cache.shapes[0].is_none());
        assert_eq!(cache.shape_bytes, cache.shapes.iter().map(shape_bytes).sum::<usize>());
        assert!(cache.shapes[3].is_some());
        assert!(pad.undo() && pad.undo());
        assert_eq!(pad.drawing.strokes, original.strokes);
    }

    #[test]
    fn stationary_view_reuses_visible_meshes_without_building_offscreen_ink() {
        let mut distant = stroke(30.0);
        for dab in &mut distant.dabs {
            dab.y += 4_000.0;
        }
        let mut strokes = vec![stroke(20.0), distant];
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 200.0));
        let view = InkView { origin: egui::Pos2::ZERO, zoom: 1.0, pixels_per_point: 1.0, dark: false };
        let paint = |cache: &mut InkRenderCache, strokes: &[Stroke]| {
            let input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| cache.paint(&ui.painter_at(rect), strokes, view));
            output.textures_delta.clear();
        };
        let mut cache = InkRenderCache::default();
        paint(&mut cache, &strokes);
        let Some(egui::Shape::Mesh(first)) = cache.shapes[0].clone() else { panic!("visible ink mesh") };
        assert!(cache.shapes[1].is_none());
        strokes.push(stroke(100.0));
        paint(&mut cache, &strokes);
        let Some(egui::Shape::Mesh(retained)) = cache.shapes[0].as_ref() else { panic!("retained ink mesh") };
        assert!(std::sync::Arc::ptr_eq(&first, retained));
        assert!(cache.shapes[1].is_none());
        assert!(cache.shapes[2].is_some());
        assert_eq!(cache.shape_bytes, cache.shapes.iter().map(shape_bytes).sum::<usize>());
        strokes.clear();
        paint(&mut cache, &strokes);
        assert_eq!(cache.shape_bytes, 0);
    }

    #[test]
    fn panning_reuses_all_visible_geometry_on_dense_pages() {
        let strokes: Vec<_> = (0..1_000).map(|i| stroke(i as f32 * 1.0)).collect();
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(2000.0, 2000.0));
        let mut cache = InkRenderCache::default();
        let view = InkView { origin: egui::Pos2::ZERO, zoom: 1.0, pixels_per_point: 1.0, dark: false };
        let run = |cache: &mut InkRenderCache, view| {
            let input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| cache.paint(&ui.painter_at(rect), &strokes, view));
            output.textures_delta.clear();
        };
        run(&mut cache, view);
        assert_eq!(cache.shapes.iter().filter(|s| s.is_some()).count(), strokes.len());
        let index = cache.shapes.iter().rposition(|s| s.is_some()).expect("cached stroke");
        let Some(egui::Shape::Mesh(mesh)) = cache.shapes[index].clone() else { panic!("mesh") };
        run(&mut cache, InkView { origin: egui::pos2(5.0, 3.0), ..view });
        let Some(egui::Shape::Mesh(after)) = cache.shapes[index].as_ref() else { panic!("retained mesh") };
        assert!(std::sync::Arc::ptr_eq(&mesh, after));
    }

    #[test]
    fn stationary_ink_shares_screen_meshes_only_until_the_view_changes() {
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 400.));
        let mut cache = InkRenderCache::default();
        let mut strokes = vec![stroke(10.)];
        let paint = |cache: &mut InkRenderCache, strokes: &[Stroke], x| {
            let view = InkView { origin: egui::pos2(x, 15.), zoom: 1.0, pixels_per_point: 1.0, dark: false };
            let input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| cache.paint(&ui.painter_at(rect), strokes, view));
            output.textures_delta.clear();
        };
        paint(&mut cache, &strokes, 12.);
        paint(&mut cache, &strokes, 12.);
        let egui::Shape::Mesh(first) = cache.placed[0].clone() else { panic!("screen mesh") };
        strokes.push(stroke(25.));
        paint(&mut cache, &strokes, 12.);
        assert_eq!(cache.placed.len(), 2);
        let egui::Shape::Mesh(reused) = &cache.placed[0] else { panic!("reused mesh") };
        assert!(std::sync::Arc::ptr_eq(&first, reused));
        paint(&mut cache, &strokes, 42.);
        assert!(cache.placed.is_empty());
        paint(&mut cache, &strokes, 42.);
        let egui::Shape::Mesh(translated) = &cache.placed[0] else { panic!("translated mesh") };
        assert!(((translated.vertices[0].pos.x - first.vertices[0].pos.x) - 30.).abs() < 0.001);
        let held = cache.shapes.iter().map(shape_bytes).sum();
        cache.trim_to(held);
        assert_eq!(cache.shape_bytes, cache.shapes.iter().map(shape_bytes).sum::<usize>());
        assert!(cache.placed.is_empty() && cache.shapes.iter().all(Option::is_some));
    }

    #[test]
    fn geometry_budget_evicts_offscreen_without_discarding_visible_strokes() {
        let mut cache = InkRenderCache::default();
        let shape = egui::Shape::circle_filled(egui::Pos2::ZERO, 3.0, egui::Color32::WHITE);
        cache.shapes = vec![Some(shape.clone()), Some(shape.clone()), Some(shape)];
        cache.visible = vec![1, 2];
        cache.shape_bytes = cache.shapes.iter().map(shape_bytes).sum();
        cache.trim_to(0);
        assert_eq!(cache.shape_bytes, cache.shapes.iter().map(shape_bytes).sum::<usize>());
        assert!(cache.shapes[0].is_none());
        assert!(cache.shapes[1].is_some() && cache.shapes[2].is_some());
    }

    #[test]
    fn scratchpad_keeps_unreadable_or_truncated_drafts_untouched() {
        let temp = TempDir::new("ink-scratch-draft");
        let file = temp.path().join(".scratch.svg");
        let mut pad = Pad::scratchpad(file.clone()).expect("empty draft");
        assert!(pad.add_stroke(stroke(10.0)));
        pad.save().expect("draft written");
        assert_eq!(Pad::scratchpad(file.clone()).expect("load draft").strokes(), 1);
        let valid = std::fs::read_to_string(&file).expect("ink");
        for bad in ["invalid", valid.trim_end_matches("</svg>\n"), "<svg><path/></svg>"] {
            std::fs::write(&file, bad).expect("write unusable draft");
            assert!(Pad::scratchpad(file.clone()).is_err());
            assert_eq!(std::fs::read_to_string(&file).expect("original remains"), bad);
        }
    }

    #[test]
    fn undo_shape_correction_restores_freehand_before_removing_stroke() {
        let mut pad = Pad::temporary();
        let original = stroke(10.0);
        let mut corrected = original.clone();
        corrected.dabs = vec![Dab::new(0.0, 0.0, 0.5), Dab::new(100.0, 0.0, 0.5)].into();
        assert!(pad.add_stroke(corrected));
        pad.touched = true;
        pad.correction_history = Some((0, original.clone()));
        pad.settle();
        assert!(pad.newest_is_shape_correction());
        assert!(pad.undo());
        assert!(!pad.newest_is_shape_correction());
        assert_eq!(pad.drawing.strokes, vec![original]);
        assert!(pad.undo());
        assert!(pad.drawing.strokes.is_empty());
    }

    #[test]
    fn visible_stroke_cache_tracks_appends_view_changes_and_truncation() {
        let mut distant = stroke(30.0);
        for dab in &mut distant.dabs {
            dab.y += 4_000.0;
        }
        // The last chunk initially misses the view entirely. Appending ink to it
        // must still check its enlarged bounds without repeating older indices.
        let mut strokes = vec![distant; STROKES_PER_CHUNK + 1];
        strokes[2] = stroke(20.0);
        let clip = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 200.0));
        let mut cache = InkRenderCache::default();
        cache.update(&strokes);
        cache.update_visible(clip);
        assert_eq!(cache.visible, vec![2]);
        let allocation = cache.visible.as_ptr();
        cache.update_visible(clip);
        assert_eq!(cache.visible.as_ptr(), allocation);
        assert_eq!(cache.visible, vec![2]);
        strokes.push(stroke(100.0));
        cache.update(&strokes);
        cache.update_visible(clip);
        assert_eq!(cache.visible, vec![2, STROKES_PER_CHUNK + 1]);
        assert_eq!(cache.visible_through, strokes.len());

        cache.update_visible(clip.translate(vec2(0.0, 4_000.0)));
        assert_eq!(cache.visible.len(), STROKES_PER_CHUNK);
        assert!(!cache.visible.contains(&2));
        assert!(!cache.visible.contains(&(STROKES_PER_CHUNK + 1)));
        strokes.truncate(3);
        cache.update(&strokes);
        cache.update_visible(clip);
        assert_eq!(cache.visible, vec![2]);
    }

    #[test]
    fn pointer_batches_keep_contact_samples_and_dots_without_hover_marks() {
        let ctx = egui::Context::default();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let read = |events: Vec<egui::Event>, continuing_stroke| {
            let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
            let mut moves = Vec::new();
            let mut out = ctx.run_ui(input, |ui| {
                moves = frame_moves(ui, body, egui::Pos2::ZERO, 1.0, 0.4, continuing_stroke);
            });
            out.textures_delta.clear();
            moves
        };
        let moves = read(
            vec![
                egui::Event::PointerMoved(egui::pos2(10.0, 10.0)),
                button(50.0, 50.0, true),
                egui::Event::PointerMoved(egui::pos2(60.0, 50.0)),
                egui::Event::PointerMoved(egui::pos2(70.0, 50.0)),
            ],
            false,
        );
        assert_eq!(moves, vec![(50.0, 50.0, 0.4), (60.0, 50.0, 0.4), (70.0, 50.0, 0.4)]);
        let moves = read(
            vec![egui::Event::PointerMoved(egui::pos2(80.0, 50.0)), button(80.0, 50.0, false), egui::Event::PointerMoved(egui::pos2(500.0, 500.0))],
            true,
        );
        assert_eq!(moves, vec![(80.0, 50.0, 0.4)]);
        assert_eq!(read(vec![button(90.0, 90.0, true)], false), vec![(90.0, 90.0, 0.4)]);
    }

    #[test]
    fn background_save_flushes_newer_strokes_and_never_recreates_deleted_ink() {
        let temp = nocturne_store::testing::TempDir::new("ink-background-save");
        let mut pad = Pad::of_page(temp.path());
        assert!(pad.add_stroke(stroke(10.0)));
        pad.save().expect("first ink");
        assert!(pad.add_stroke(stroke(50.0)));
        pad.dirty = true;
        let ctx = egui::Context::default();
        assert!(pad.save_in_background(&ctx).is_none());
        assert!(pad.has_unsaved_changes());
        assert!(pad.add_stroke(stroke(90.0)));
        pad.dirty = true;
        assert!(pad.save_in_background(&ctx).is_none());
        pad.save().expect("flush both revisions");
        assert_eq!(Pad::of_page(temp.path()).strokes(), 3);
        assert!(pad.add_stroke(stroke(180.0)));
        pad.dirty = true;
        assert!(pad.save_in_background(&ctx).is_none());
        pad.hold_touching((0.0, 0.0, 300.0, 180.0));
        assert!(pad.delete_held());
        pad.save().expect("delete after pending save");
        assert!(!pad.file.exists());
        assert!(!pad.has_unsaved_changes());
    }

    #[test]
    fn fit_selection_keeps_outline_selected_and_undo_restores_every_edge() {
        let temp = TempDir::new("ink-fit-selection");
        let mut pad = Pad::of_page(temp.path());
        let points = [(10., 10.), (100., 100.), (10., 100.), (10., 10.)];
        for pair in points.windows(2) {
            let mut edge = Stroke::default();
            for &(x, y) in pair {
                edge.add(Dab::new(x, y, 0.5));
            }
            draw(&mut pad, edge);
        }
        let edges = pad.drawing.strokes.clone();
        pad.hold_touching((0., 0., 120., 120.));
        assert!(pad.fit_held());
        pad.settle();
        let outline = pad.held_strokes();
        assert_eq!(outline.len(), 1);
        assert_eq!(pad.drawing.strokes, outline);
        assert!(pad.undo());
        assert_eq!(pad.drawing.strokes, edges);
        assert!(pad.redo());
        assert_eq!(pad.drawing.strokes, outline);
    }

    #[test]
    fn selection_recolour_copy_paste_and_delete_preserve_ink_history() {
        let temp = nocturne_store::testing::TempDir::new("ink-selection-actions");
        let mut pad = Pad::of_page(temp.path());
        for x in [10.0, 100.0] {
            assert!(pad.add_stroke(stroke(x)));
        }
        pad.touched = true;
        pad.settle();
        pad.hold_touching((0.0, 0.0, 70.0, 80.0));
        let colour = Rgb(30, 55, 210);
        assert!(pad.recolour_held(colour));
        pad.settle();
        let selected = pad.held_strokes();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].colour, colour);
        assert_ne!(pad.drawing.strokes[1].colour, colour);
        let mut copied = Drawing::new(1.0, 1.0);
        copied.add(selected[0].clone());
        let (copied, flat) = svg::read(&svg::write(&copied, svg::Flavour::Editable)).expect("editable clipboard ink");
        assert_eq!(flat, 0);
        assert!(pad.paste_strokes(copied, (220.0, 140.0)));
        pad.settle();
        assert_eq!(pad.held_strokes()[0].colour, colour);
        assert!(pad.delete_held());
        pad.settle();
        assert_eq!(pad.strokes(), 2);
        assert!(pad.undo());
        assert_eq!(pad.strokes(), 3);
        assert!(pad.undo());
        assert_eq!(pad.strokes(), 2);
        assert!(pad.undo());
        assert_ne!(pad.drawing.strokes[0].colour, colour);
    }

    #[test]
    fn graphite_has_deterministic_grain_on_the_ribbon_but_pen_stays_solid() {
        let mut graphite = Stroke::new(Tool::Pencil, Rgb::BLACK, 6.0);
        for i in 0_u16..20 {
            graphite.add(Dab::new(f32::from(i) * 3.0, 30.0, 0.8));
        }
        let render = |stroke: &Stroke| stroke_shape(egui::Pos2::ZERO, stroke, stroke.colour, 2.0, 1.0);
        let egui::Shape::Mesh(textured) = render(&graphite) else { panic!("expected pencil mesh") };
        assert_eq!(egui::Shape::Mesh(textured.clone()), render(&graphite));
        let centre: std::collections::BTreeSet<_> = textured.vertices.iter().filter(|v| v.pos.y == 30.0).map(|v| v.color.a()).collect();
        assert!(centre.len() > 8);
        graphite.tool = Tool::Pen;
        let egui::Shape::Mesh(pen) = render(&graphite) else { panic!("expected pen mesh") };
        assert!(pen.vertices.iter().all(|v| v.color.a() == 0 || v.color.a() == 255));
    }
    use nocturne_store::testing::TempDir;

    fn stroke(x: f32) -> Stroke {
        let mut s = Stroke::new(Tool::Pen, Rgb(0xd0, 0x21, 0x21), 4.0);
        s.dabs.push(Dab::new(x, 40.0, 0.3));
        s.dabs.push(Dab::new(x + 30.0, 40.0, 1.0));
        s
    }

    /// A scrolled page reaches above the part of the window it is shown in, and the ink layer
    /// sits above the ribbon. Ink is cut off where the page's view ends, not where the page
    /// does, or the ink above the view is drawn over the ribbon.
    #[test]
    fn ink_stays_inside_the_part_of_the_page_on_screen() {
        let t = TempDir::new("ink-clipped-to-view");
        let mut pad = Pad::of_page(t.path());
        let mut crossing = stroke(180.0);
        crossing.dabs[0].y = 285.0;
        crossing.dabs[1].y = 325.0;
        pad.drawing.add(stroke(100.0));
        pad.drawing.add(crossing);
        let ctx = egui::Context::default();
        let pen = Pen { pointer: crate::ribbon::Pointer::Draw, ..Pen::default() };
        let tokens = crate::theme::Tokens::for_theme(crate::theme::Theme { mode: crate::theme::Mode::Light, accent: crate::theme::Accent::Default });
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let view = egui::Rect::from_min_max(egui::pos2(0.0, 200.0), egui::pos2(800.0, 600.0));
        let mut out = ctx.run_ui(input, |ui| {
            ui.set_clip_rect(view);
            // The page, scrolled so its top is 300 points above the view.
            let body = egui::Rect::from_min_size(egui::pos2(0.0, -100.0), vec2(800.0, 2000.0));
            show(ui, body, body, body.min, &mut pad, pen, 1.0, &tokens, 1.0);
        });
        out.textures_delta.clear();
        assert_eq!(out.shapes.len(), 1, "only the stroke crossing the visible edge is painted");
        for shape in &out.shapes {
            assert!(view.contains_rect(shape.clip_rect), "ink clipped to {:?}, beyond the view {view:?}", shape.clip_rect);
        }
    }

    /// Runs the ink layer for one frame of `events`, over a 800 x 600 page at the window's corner,
    /// with a pen in hand and `pressure` as the frame's pressure.
    fn frame(ctx: &egui::Context, pad: &mut Pad, events: Vec<egui::Event>, pressure: f32) {
        let input =
            egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let pen = Pen { pointer: crate::ribbon::Pointer::Draw, ..Pen::default() };
        let tokens = crate::theme::Tokens::for_theme(crate::theme::Theme { mode: crate::theme::Mode::Light, accent: crate::theme::Accent::Default });
        let mut out = ctx.run_ui(input, |ui| {
            let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
            show(ui, body, body, egui::Pos2::ZERO, pad, pen, pressure, &tokens, 1.0);
        });
        // egui insists the frame's texture changes are taken; a test has nowhere to put them.
        out.textures_delta.clear();
    }

    fn button(x: f32, y: f32, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: egui::pos2(x, y), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
    }

    /// A pen reports its movement far more often than the window draws. Every movement in a frame
    /// is a point of the stroke, not just the last: one point a frame turned a quick curve into
    /// straight lines.
    #[test]
    fn every_movement_in_a_frame_is_a_point_of_the_stroke() {
        let t = TempDir::new("ink-every-move");
        let mut pad = Pad::of_page(t.path());
        let ctx = egui::Context::default();
        frame(&ctx, &mut pad, vec![egui::Event::PointerMoved(egui::pos2(100.0, 100.0))], 1.0);
        frame(&ctx, &mut pad, vec![button(100.0, 100.0, true)], 1.0);
        let moves: Vec<egui::Event> =
            (1..=5).map(|n| egui::Event::PointerMoved(egui::pos2(100.0 + 10.0 * n as f32, 100.0 + (n * n) as f32))).collect();
        frame(&ctx, &mut pad, moves, 1.0);
        frame(&ctx, &mut pad, vec![button(150.0, 125.0, false)], 1.0);
        let stroke = pad.drawing.strokes.last().expect("a stroke");
        let xs: Vec<f32> = stroke.dabs.iter().map(|d| d.x).collect();
        for x in [110.0, 120.0, 130.0, 140.0, 150.0] {
            assert!(xs.iter().any(|got| (got - x).abs() < 0.5), "a point at x = {x}, from a movement inside one frame: {xs:?}");
        }
    }

    /// A pen's pressure comes as touches between its movements (Windows today, Wayland with a
    /// tablet-aware winit); each point keeps the pressure it was made at.
    #[test]
    fn each_point_keeps_the_pressure_of_its_own_movement() {
        let t = TempDir::new("ink-every-move-pressure");
        let mut pad = Pad::of_page(t.path());
        let ctx = egui::Context::default();
        let touch = |x: f32, force: f32| egui::Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(0),
            phase: egui::TouchPhase::Move,
            pos: egui::pos2(x, 100.0),
            force: Some(force),
        };
        frame(&ctx, &mut pad, vec![egui::Event::PointerMoved(egui::pos2(100.0, 100.0))], 1.0);
        frame(&ctx, &mut pad, vec![button(100.0, 100.0, true)], 0.5);
        let events = vec![
            touch(120.0, 0.2),
            egui::Event::PointerMoved(egui::pos2(120.0, 100.0)),
            touch(140.0, 0.8),
            egui::Event::PointerMoved(egui::pos2(140.0, 100.0)),
        ];
        frame(&ctx, &mut pad, events, 0.8);
        frame(&ctx, &mut pad, vec![button(140.0, 100.0, false)], 0.8);
        let stroke = pad.drawing.strokes.last().expect("a stroke");
        let at = |x: f32| stroke.dabs.iter().find(|d| (d.x - x).abs() < 0.5).map(|d| d.pressure);
        assert_eq!(at(120.0), Some(0.2), "the light part of the stroke: {:?}", stroke.dabs);
        assert_eq!(at(140.0), Some(0.8), "the hard part of the stroke: {:?}", stroke.dabs);
    }

    #[test]
    fn a_page_with_no_ink_has_no_ink_file() {
        let t = TempDir::new("ink-layer");
        let page = t.path().to_path_buf();
        let pad = Pad::of_page(&page);
        assert!(pad.is_empty(), "a page nobody has drawn on starts clean");
        assert!(!pad.file.exists(), "and nothing was written to find that out");
        assert!(pad.file.ends_with(FILE), "the ink sits beside the page: {}", pad.file.display());
    }

    /// Issue #157: an ink file that holds lines with no readings, or that cannot be read at all,
    /// is kept as it was before new ink is written over it, and only once.
    #[test]
    fn ink_that_cannot_all_be_read_is_kept_before_it_is_written_over() {
        let original = "<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M10 10 L50 50\" stroke=\"red\"/></svg>";
        for (label, text) in [("a picture's path", original), ("not an SVG at all", "this is not a drawing")] {
            let t = TempDir::new("ink-keep-original");
            let page = t.path().to_path_buf();
            std::fs::write(page.join(FILE), text).expect("an ink file of someone else's");
            let mut pad = Pad::of_page(&page);
            assert!(pad.incomplete, "{label}: the file holds more than the strokes read from it");

            assert!(pad.drawing.add(stroke(10.0)));
            pad.dirty = true;
            pad.save().expect("saved");
            let kept = pad.kept_original.take().expect("the original was kept");
            assert_eq!(kept, page.join("ink.svg.bak"), "{label}");
            assert_eq!(std::fs::read_to_string(&kept).expect("kept"), text, "{label}: kept as it was");
            assert!(!crate::inkpad::is_old_sheet("ink.svg.bak"));

            // Saving again does not keep another copy: the file is Nocturne's own now.
            assert!(pad.drawing.add(stroke(20.0)));
            pad.save().expect("saved again");
            assert_eq!(pad.kept_original, None, "{label}");
            assert!(!page.join("ink-2.svg.bak").exists(), "{label}");
        }

        // A file of Nocturne's own, read whole, is written over as before, with nothing kept.
        let t = TempDir::new("ink-keep-own");
        let page = t.path().to_path_buf();
        let mut pad = Pad::of_page(&page);
        assert!(pad.drawing.add(stroke(10.0)));
        pad.save().expect("saved");
        let mut again = Pad::of_page(&page);
        assert!(!again.incomplete);
        assert!(again.drawing.add(stroke(30.0)));
        again.save().expect("saved");
        assert_eq!(again.kept_original, None);
        assert!(!page.join("ink.svg.bak").exists());
    }

    #[test]
    fn ink_is_written_beside_the_page_and_comes_back_as_strokes() {
        let t = TempDir::new("ink-layer-save");
        let page = t.path().to_path_buf();
        let mut pad = Pad::of_page(&page);
        assert!(pad.drawing.add(stroke(10.0)));
        pad.dirty = true;
        pad.save().expect("saved");
        assert!(page.join(FILE).exists(), "the file appeared the moment it was drawn on");

        let again = Pad::of_page(&page);
        assert_eq!(again.strokes(), 1);
        assert_eq!(again.flat, 0, "with its readings, so it can still be changed");
        let back = again.drawing.strokes.first().expect("one");
        assert_eq!(back.colour, Rgb(0xd0, 0x21, 0x21));
        assert_eq!(back.dabs.len(), 2);
        assert!((back.dabs[1].pressure - 1.0).abs() < 0.01, "and its pressure");

        // Saved as a picture it is beside the ink, and holds no readings.
        let plain = again.save_plain().expect("plain");
        assert!(plain.ends_with("ink-picture.svg"));
        let text = std::fs::read_to_string(&plain).expect("read");
        assert!(text.contains("<path"), "the picture is there");
        assert!(!text.contains("nc:dabs"), "but the readings are not");

        // Issue #158: saved again, the picture goes into a file of its own, and whatever was
        // already under the usual name is kept as it was.
        std::fs::write(&plain, "OWNER'S UNRELATED FILE").expect("the owner's file");
        let second = again.save_plain().expect("plain again");
        assert!(second.ends_with("ink-picture-2.svg"), "{}", second.display());
        assert_eq!(std::fs::read_to_string(&plain).expect("kept"), "OWNER'S UNRELATED FILE");
        assert!(std::fs::read_to_string(&second).expect("read").contains("<path"));
        assert!(again.save_plain().expect("third").ends_with("ink-picture-3.svg"));
    }

    #[test]
    fn ink_outside_the_old_sheet_is_saved_and_reloaded_at_its_page_coordinates() {
        let t = TempDir::new("ink-layer-unbounded");
        let page = t.path().to_path_buf();
        let mut pad = Pad::of_page(&page);
        let mut outside = Stroke::new(Tool::Pen, Rgb(0xd0, 0x21, 0x21), 4.0);
        outside.add(Dab::new(-64.0, 1200.0, 0.6));
        outside.add(Dab::new(-24.0, 1240.0, 1.0));
        assert!(pad.drawing.add(outside));
        pad.dirty = true;
        pad.save().expect("save open canvas ink");

        let reloaded = Pad::of_page(&page);
        assert_eq!(reloaded.strokes(), 1);
        let (x0, y0, x1, y1) = (
            reloaded.drawing.view_x,
            reloaded.drawing.view_y,
            reloaded.drawing.view_x + reloaded.drawing.width,
            reloaded.drawing.view_y + reloaded.drawing.height,
        );
        assert!(x0 < 0.0 && x1 >= SHEET_W, "viewBox retains negative and original coordinates: {x0}..{x1}");
        assert!(y0 <= 0.0 && y1 > SHEET_H, "viewBox grows beyond the old sheet: {y0}..{y1}");
        assert_eq!(reloaded.drawing.strokes[0].dabs[0].x, -64.0);
        assert_eq!(reloaded.drawing.strokes[0].dabs[1].y, 1240.0);
    }

    /// A stroke added as the pen adds one: a change, which undo can take back once it settles.
    fn draw(pad: &mut Pad, s: Stroke) {
        assert!(pad.drawing.add(s));
        pad.touched = true;
        pad.dirty = true;
        pad.settle();
    }

    /// Issue #156: ink that was on the page when it was opened is where the page starts. Undo
    /// with nothing done since has nothing to take back, and leaves it alone.
    #[test]
    fn undo_after_opening_a_page_leaves_its_ink_alone() {
        let t = TempDir::new("ink-undo-baseline");
        let page = t.path().to_path_buf();
        let mut first = Pad::of_page(&page);
        draw(&mut first, stroke(10.0));
        first.save().expect("saved");

        let mut reopened = Pad::of_page(&page);
        assert_eq!(reopened.strokes(), 1);
        assert!(!reopened.can_undo(), "nothing has been done since the page was opened");
        assert!(!reopened.undo());
        assert_eq!(reopened.strokes(), 1, "the saved stroke is still there");

        draw(&mut reopened, stroke(30.0));
        assert!(reopened.undo(), "a stroke drawn now can be taken back");
        assert_eq!(reopened.strokes(), 1, "back to the stroke the page was opened with, and no further");
        assert!(!reopened.undo());
    }

    /// Issue #155: what undo took back, redo puts back, until something new is done.
    #[test]
    fn redo_puts_back_what_undo_took() {
        let t = TempDir::new("ink-redo");
        let mut pad = Pad::of_page(t.path());
        draw(&mut pad, stroke(10.0));
        draw(&mut pad, stroke(20.0));
        assert!(!pad.can_redo());

        assert!(pad.undo() && pad.undo());
        assert_eq!(pad.strokes(), 0);
        assert!(pad.can_redo());
        assert!(pad.redo());
        assert_eq!(pad.strokes(), 1);
        assert!(pad.redo());
        assert_eq!(pad.strokes(), 2, "both strokes are back, in order");
        assert!(!pad.redo(), "and nothing more");
        assert!(pad.undo(), "what redo put back can be taken back again");
        assert_eq!(pad.strokes(), 1);

        draw(&mut pad, stroke(40.0));
        assert!(!pad.can_redo(), "a new stroke starts a new branch");
        assert!(!pad.redo());
        assert_eq!(pad.strokes(), 2);
    }

    #[test]
    fn rubbing_a_page_clean_takes_the_file_away_again() {
        let t = TempDir::new("ink-layer-clean");
        let page = t.path().to_path_buf();
        let mut pad = Pad::of_page(&page);
        draw(&mut pad, stroke(10.0));
        pad.save().expect("saved");
        assert!(page.join(FILE).exists());

        assert!(pad.undo());
        pad.save().expect("saved again");
        assert!(!page.join(FILE).exists(), "a page rubbed clean keeps no empty file");
        assert!(!pad.undo(), "and there is nothing more to take back");
        pad.save().expect("saving nothing is not an error");
    }

    #[test]
    fn a_damaged_ink_file_opens_as_an_empty_page_rather_than_failing() {
        let t = TempDir::new("ink-layer-junk");
        let page = t.path().to_path_buf();
        std::fs::write(page.join(FILE), "this is not a drawing").expect("write");
        let pad = Pad::of_page(&page);
        assert!(pad.is_empty(), "nothing was read, and nothing broke");
        assert!(pad.drawing.width >= 1.0 && pad.drawing.height >= 1.0);
    }

    #[test]
    fn dark_colourless_ink_is_drawn_light_on_a_dark_page() {
        use super::shown_colour;
        assert_eq!(shown_colour(Rgb(0, 0, 0), true), Rgb(255, 255, 255), "black reads on a dark page");
        assert_eq!(shown_colour(Rgb(0x40, 0x40, 0x40), true), Rgb(0xbf, 0xbf, 0xbf), "so does dark grey");
        assert_eq!(shown_colour(Rgb(0, 0, 0), false), Rgb(0, 0, 0), "a light page keeps black ink black");
        // Colour, or a grey light enough to read already, is kept.
        for kept in [Rgb(0xd0, 0x21, 0x21), Rgb(0x1f, 0x3a, 0x93), Rgb(0x80, 0x80, 0x80), Rgb(0xff, 0xdd, 0x33)] {
            assert_eq!(shown_colour(kept, true), kept, "{kept:?}");
        }
    }

    #[test]
    fn small_held_box_center_prefers_move_and_touch_corner_reaches_outer_handle() {
        let small = egui::Rect::from_min_size(egui::pos2(100.0, 100.0), vec2(16.0, 16.0));
        assert_eq!(grab_corner(small, small.center(), TOUCH_HANDLE), None, "center of small box must reserve Grab::Move");
        assert_eq!(grab_corner(small, egui::pos2(129.0, 129.0), TOUCH_HANDLE), Some(Grab::Corner(true, true)));
        assert_eq!(grab_corner(small, egui::pos2(87.0, 87.0), TOUCH_HANDLE), Some(Grab::Corner(false, false)));

        // Verify held_in_write with touch_handles=true does not clip outer corner handles (fixing HANDLE/2 bug).
        let t = TempDir::new("ink-touch-corner-resize");
        let mut pad = Pad::of_page(t.path());
        let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        s.add(Dab::new(100.0, 100.0, 1.0));
        s.add(Dab::new(200.0, 200.0, 1.0));
        pad.drawing.add(s);
        pad.held = vec![0];

        let ctx = egui::Context::default();
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let pen = Pen::default();
        let bounds = pick::bounds(&pad.drawing, &pad.held).expect("bounds");
        // held_box expands by 3.0 -> right_bottom corner at (bounds.2 + 3, bounds.3 + 3); grab 12pt outside it!
        let outer_corner = egui::pos2(bounds.2 + 3.0 + 12.0, bounds.3 + 3.0 + 12.0);
        let drag_to = egui::pos2(outer_corner.x + 40.0, outer_corner.y + 40.0);

        let mut run = |events: Vec<egui::Event>| {
            let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, &mut pad, pen, 1.0, &tokens, 1.0, true, false, true);
            });
            out.textures_delta.clear();
        };

        run(vec![]);
        assert!(held_handle_at(&ctx, outer_corner), "touch corner rect must cover 12pt outside held_box");
        run(vec![egui::Event::PointerMoved(outer_corner), button(outer_corner.x, outer_corner.y, true)]);
        run(vec![egui::Event::PointerMoved(drag_to)]);
        run(vec![button(drag_to.x, drag_to.y, false)]);

        let grown = pick::bounds(&pad.drawing, &pad.held).expect("grown bounds");
        assert!(grown.2 > bounds.2 + 30.0 && grown.3 > bounds.3 + 30.0, "outer corner drag must resize held ink: {bounds:?} -> {grown:?}");
    }

    /// A move of held ink cut short before the hand is lifted (a second finger landing, or the
    /// page taking the touch back) has already moved the ink. That move is a change like a
    /// finished drag: reported, saved and a step undo can take back. It used to be left where it
    /// was dragged, unsaved and with nothing to undo.
    #[test]
    fn a_move_of_held_ink_cut_short_is_kept_as_a_change() {
        use crate::ribbon::Pointer;
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let from = egui::pos2(150.0, 150.0);
        let to = egui::pos2(190.0, 190.0);
        // A grab is ended with the hand still down when the frame no longer lets it hold the ink,
        // with or without a second finger cutting it short, in the ordinary pointer and in Select.
        for (pointer, cancel_uncommitted) in [(Pointer::Write, true), (Pointer::Write, false), (Pointer::Pick, true), (Pointer::Pick, false)] {
            let label = format!("{pointer:?}, cancel_uncommitted = {cancel_uncommitted}");
            let t = TempDir::new("ink-grab-cut-short");
            let mut pad = Pad::of_page(t.path());
            let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
            s.add(Dab::new(100.0, 100.0, 1.0));
            s.add(Dab::new(200.0, 200.0, 1.0));
            pad.drawing.add(s);
            // The stroke is where the page starts, so undo has only the move to take back.
            pad.kept = pad.drawing.strokes.clone();
            pad.held = vec![0];
            let before = pick::bounds(&pad.drawing, &pad.held).expect("bounds");

            let ctx = egui::Context::default();
            let pen = Pen { pointer, ..Pen::default() };
            let run = |pad: &mut Pad, events: Vec<egui::Event>, allow: bool, cancel: bool| {
                let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
                let mut changed = false;
                let mut out = ctx.run_ui(input, |ui| {
                    changed |= show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 1.0, &tokens, 1.0, allow, cancel, false);
                });
                out.textures_delta.clear();
                changed
            };

            run(&mut pad, vec![], true, false);
            run(&mut pad, vec![egui::Event::PointerMoved(from), button(from.x, from.y, true)], true, false);
            run(&mut pad, vec![egui::Event::PointerMoved(to)], true, false);
            let moved = pick::bounds(&pad.drawing, &pad.held).expect("moved bounds");
            assert!(pad.is_grabbed(), "{label}: the drag has hold of the ink");
            assert!(moved.0 > before.0 + 30.0 && moved.1 > before.1 + 30.0, "{label}: the ink follows the drag: {before:?} -> {moved:?}");
            assert!(!pad.dirty, "{label}: nothing is reported while the hand is still down");

            // The hand is still down; the next frame no longer lets it hold the ink.
            let changed = run(&mut pad, vec![], false, cancel_uncommitted);
            assert!(!pad.is_grabbed(), "{label}: the grab is over");
            assert!(changed, "{label}: the move is reported as a change, so the window saves it");
            assert!(pad.dirty && pad.touched, "{label}: and kept as one");
            assert_eq!(pick::bounds(&pad.drawing, &pad.held), Some(moved), "{label}: the ink stays where the hand left it");

            pad.settle();
            assert!(pad.can_undo(), "{label}: the move is a step undo can take back");
            assert!(pad.undo(), "{label}");
            assert_eq!(pick::bounds(&pad.drawing, &[0]), Some(before), "{label}: undo puts the ink back");
        }
    }

    #[test]
    fn gentle_smoothing_preserves_ends_pressure_and_sharp_corners() {
        let mut stroke = Stroke::new(Tool::Pen, Rgb::BLACK, 3.0);
        for (x, y) in [(0.0, 0.0), (10.0, 1.0), (20.0, 0.0), (20.0, 10.0)] {
            stroke.add(Dab::new(x, y, 0.7));
        }
        let before = stroke.dabs.to_vec();
        beautify(&mut stroke);
        assert_eq!(stroke.dabs[0], before[0]);
        assert_eq!(stroke.dabs[3], before[3]);
        assert_eq!(stroke.dabs[2], before[2]);
        assert!(stroke.dabs[1].y < before[1].y);
        assert_eq!(stroke.dabs[1].pressure, before[1].pressure);
    }

    #[test]
    fn stabilization_preserves_the_live_tip_pressure_and_corner_at_every_zoom() {
        let readings = [Dab::new(0., 0., 0.3), Dab::new(8., 1., 0.9), Dab::new(20., 0., 0.1), Dab::new(20., 40., 0.7)];
        for zoom in [0.1, 1., 8.] {
            for strength in [0, 50, 100] {
                let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 3.);
                for dab in readings {
                    add_stabilized(&mut s, dab, strength, zoom);
                    assert_eq!(s.dabs.last(), Some(&dab));
                }
                assert_eq!(s.dabs[0], readings[0]);
                assert_eq!(s.dabs[2], readings[2]);
                assert_eq!(s.dabs[1].pressure, readings[1].pressure);
                if strength == 0 {
                    assert_eq!(s.dabs.as_slice(), readings);
                } else {
                    assert!(s.dabs[1].y < readings[1].y);
                    assert!((readings[1].y - s.dabs[1].y) * zoom <= 0.61);
                }
            }
        }
    }

    #[test]
    fn stroke_prediction_renders_ephemerally_without_leaking_to_svg() {
        let t = TempDir::new("ink-predict-no-leak");
        let mut pad = Pad::of_page(t.path());
        let ctx = egui::Context::default();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let pen = Pen { pointer: crate::ribbon::Pointer::Draw, ..Pen::default() };

        let run = |pad: &mut Pad, time: f64, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, time: Some(time), predicted_dt: 1.0 / 60.0, screen_rect: Some(body), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 1.0, &tokens, 1.0, true, false, false);
            });
            out.textures_delta.clear();
        };

        run(&mut pad, 0.99, vec![egui::Event::PointerMoved(egui::pos2(50.0, 50.0))]);
        run(&mut pad, 1.00, vec![button(50.0, 50.0, true)]);
        run(&mut pad, 1.01, vec![egui::Event::PointerMoved(egui::pos2(80.0, 50.0))]);
        run(&mut pad, 1.02, vec![egui::Event::PointerMoved(egui::pos2(120.0, 50.0))]);
        assert!(!pad.predict_history.is_empty(), "live stroke populates ephemeral predict_history");
        let committed_now = pad.drawing_now.as_ref().expect("drawing_now");
        assert!(committed_now.dabs.last().is_some_and(|d| (d.x - 120.0).abs() < 0.01), "drawing_now stops at last real pointer x=120");

        run(&mut pad, 1.03, vec![button(120.0, 50.0, false)]);
        assert!(pad.predict_history.is_empty(), "lifting pen clears predict_history");
        assert_eq!(pad.strokes(), 1);
        let saved = pad.drawing.strokes.first().expect("committed stroke");
        assert!(saved.dabs.iter().all(|d| d.x <= 120.01), "predicted dabs must never leak into committed stroke: {:?}", saved.dabs);
        let xml = svg::write(&pad.drawing, svg::Flavour::Editable);
        let (back, _) = svg::read(&xml).expect("parse svg");
        assert!(back.strokes[0].dabs.iter().all(|d| d.x <= 120.01));
    }

    #[test]
    fn pick_grab_does_not_jump_or_stretch_on_initial_press() {
        use crate::ribbon::Pointer;
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        for zoom in [0.5_f32, 1.0, 1.5] {
            // 1. Pressing inside an already-held box must not jump on frame 1, and must move by exact delta.
            let t = TempDir::new("ink-pick-move-no-jump");
            let mut pad = Pad::of_page(t.path());
            let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
            s.add(Dab::new(100.0, 100.0, 1.0));
            s.add(Dab::new(200.0, 200.0, 1.0));
            pad.drawing.add(s);
            pad.held = vec![0];
            let before = pick::bounds(&pad.drawing, &pad.held).expect("bounds");

            let ctx = egui::Context::default();
            let pen = Pen { pointer: Pointer::Pick, ..Pen::default() };
            let run = |pad: &mut Pad, events: Vec<egui::Event>| {
                let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 1.0, &tokens, zoom, true, false, false);
                });
                out.textures_delta.clear();
            };

            let inside = egui::pos2(150.0 * zoom, 150.0 * zoom);
            run(&mut pad, vec![]);
            run(&mut pad, vec![egui::Event::PointerMoved(inside), button(inside.x, inside.y, true)]);
            assert!(pad.is_grabbed(), "zoom={zoom}: move grab started");
            assert_eq!(pick::bounds(&pad.drawing, &pad.held), Some(before), "zoom={zoom}: initial move press must not jump");

            let moved_to = egui::pos2(inside.x + 20.0 * zoom, inside.y + 10.0 * zoom);
            run(&mut pad, vec![egui::Event::PointerMoved(moved_to)]);
            let after_move = pick::bounds(&pad.drawing, &pad.held).expect("moved");
            assert!((after_move.0 - (before.0 + 20.0)).abs() < 0.05, "zoom={zoom}: x0 {after_move:?} vs {before:?}");
            assert!((after_move.1 - (before.1 + 10.0)).abs() < 0.05, "zoom={zoom}: y0 {after_move:?} vs {before:?}");
            run(&mut pad, vec![button(moved_to.x, moved_to.y, false)]);

            // 2. Pressing a corner handle must not stretch on frame 1, and must stretch by exact delta.
            let before_resize = pick::bounds(&pad.drawing, &pad.held).expect("before resize");
            let corner = egui::pos2(before_resize.2 * zoom + 3.0, before_resize.3 * zoom + 3.0);
            run(&mut pad, vec![egui::Event::PointerMoved(corner), button(corner.x, corner.y, true)]);
            assert!(pad.is_grabbed(), "zoom={zoom}: corner grab started");
            assert_eq!(pick::bounds(&pad.drawing, &pad.held), Some(before_resize), "zoom={zoom}: initial corner press must not stretch");

            let drag_corner = egui::pos2(corner.x + 30.0 * zoom, corner.y + 20.0 * zoom);
            run(&mut pad, vec![egui::Event::PointerMoved(drag_corner)]);
            let after_resize = pick::bounds(&pad.drawing, &pad.held).expect("after resize");
            let want_w = (before_resize.2 - before_resize.0) + 30.0;
            let want_h = (before_resize.3 - before_resize.1) + 20.0;
            assert!(((after_resize.2 - after_resize.0) - want_w).abs() < 1.0, "zoom={zoom}: width {after_resize:?} want {want_w}");
            assert!(((after_resize.3 - after_resize.1) - want_h).abs() < 1.0, "zoom={zoom}: height {after_resize:?} want {want_h}");
            run(&mut pad, vec![button(drag_corner.x, drag_corner.y, false)]);
        }
    }

    #[test]
    fn pick_drag_without_pointer_pos_never_jumps_toward_origin() {
        use crate::ribbon::Pointer;
        let t = TempDir::new("ink-pick-no-zero-fallback");
        let mut pad = Pad::of_page(t.path());
        let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        s.add(Dab::new(220.0, 180.0, 1.0));
        s.add(Dab::new(320.0, 260.0, 1.0));
        pad.drawing.add(s);
        pad.held = vec![0];
        let before = pick::bounds(&pad.drawing, &pad.held).expect("bounds");

        let ctx = egui::Context::default();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let pen = Pen { pointer: Pointer::Pick, ..Pen::default() };
        let run = |pad: &mut Pad, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 1.0, &tokens, 1.0, true, false, false);
            });
            out.textures_delta.clear();
        };

        let start = egui::pos2(270.0, 220.0);
        run(&mut pad, vec![]);
        run(&mut pad, vec![egui::Event::PointerMoved(start), button(start.x, start.y, true)]);
        assert!(pad.is_grabbed());

        // Pointer disappears -> must never jump toward Pos2::ZERO, and cleanly ends the grab.
        run(&mut pad, vec![egui::Event::PointerGone]);
        assert_eq!(pick::bounds(&pad.drawing, &pad.held), Some(before), "missing pointer pos must not move stroke toward origin");
        assert!(!pad.is_grabbed(), "PointerGone releases the active grab cleanly");

        // Re-grabbing and dragging moves cleanly from the new grab anchor.
        let moved = egui::pos2(290.0, 235.0);
        run(&mut pad, vec![egui::Event::PointerMoved(start), button(start.x, start.y, true)]);
        run(&mut pad, vec![egui::Event::PointerMoved(moved)]);
        let after = pick::bounds(&pad.drawing, &pad.held).expect("after");
        assert!((after.0 - (before.0 + 20.0)).abs() < 0.05 && (after.1 - (before.1 + 15.0)).abs() < 0.05, "resumes drag cleanly: {after:?}");
    }

    #[test]
    fn resting_palm_does_not_block_stylus_strokes_from_settling_undo_steps() {
        use crate::ribbon::Pointer;
        use crate::stylus::StylusFrame;
        let t = TempDir::new("ink-palm-settle");
        let mut pad = Pad::of_page(t.path());
        let ctx = egui::Context::default();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let pen = Pen { pointer: Pointer::Draw, ..Pen::default() };

        let run = |pad: &mut Pad, events: Vec<egui::Event>, sf: Option<StylusFrame>, allow_stroke: bool| {
            ctx.data_mut(|d| match sf {
                Some(f) => {
                    d.insert_temp(StylusFrame::id(), f);
                }
                None => d.remove::<StylusFrame>(StylusFrame::id()),
            });
            let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 0.7, &tokens, 1.0, allow_stroke, false, true);
            });
            out.textures_delta.clear();
        };

        // Palm rests on the screen (rejected: allow_stroke=false), holding primary pointer down across strokes.
        let palm = egui::pos2(600.0, 500.0);
        run(&mut pad, vec![egui::Event::PointerMoved(palm), button(palm.x, palm.y, true)], None, false);
        assert_eq!(pad.strokes(), 0, "rejected palm must not draw");

        // Stylus stroke 1 lifts via StylusFrame { down: false } while palm stays down.
        run(
            &mut pad,
            vec![],
            Some(StylusFrame { down: true, landed: true, pos: egui::pos2(100.0, 100.0), moves: vec![(egui::pos2(100.0, 100.0), 0.7)] }),
            true,
        );
        run(
            &mut pad,
            vec![],
            Some(StylusFrame { down: true, landed: false, pos: egui::pos2(160.0, 100.0), moves: vec![(egui::pos2(160.0, 100.0), 0.7)] }),
            true,
        );
        run(&mut pad, vec![], Some(StylusFrame { down: false, landed: false, pos: egui::pos2(160.0, 100.0), moves: Vec::new() }), true);
        assert_eq!(pad.strokes(), 1);
        assert!(pad.can_undo(), "stroke 1 must settle immediately on stylus lift even while palm rests");

        // Stylus stroke 2 transitions directly to palm-only (!allow_stroke, no StylusFrame) while palm stays down.
        run(
            &mut pad,
            vec![],
            Some(StylusFrame { down: true, landed: true, pos: egui::pos2(100.0, 180.0), moves: vec![(egui::pos2(100.0, 180.0), 0.7)] }),
            true,
        );
        run(
            &mut pad,
            vec![],
            Some(StylusFrame { down: true, landed: false, pos: egui::pos2(160.0, 180.0), moves: vec![(egui::pos2(160.0, 180.0), 0.7)] }),
            true,
        );
        run(&mut pad, vec![], None, false);
        assert_eq!(pad.strokes(), 2);

        // Each stroke is its own undo step.
        assert!(pad.undo());
        assert_eq!(pad.strokes(), 1, "first undo removes only stroke 2");
        assert!(pad.undo());
        assert_eq!(pad.strokes(), 0, "second undo removes stroke 1");
    }

    #[test]
    fn lasso_select_then_immediately_drag_moves_stroke_without_switching_tool() {
        use crate::ribbon::Pointer;
        let t = TempDir::new("ink-lasso-auto-move");
        let mut pad = Pad::of_page(t.path());
        let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        s.add(Dab::new(100.0, 100.0, 1.0));
        s.add(Dab::new(200.0, 200.0, 1.0));
        pad.drawing.add(s);
        pad.kept = pad.drawing.strokes.clone();
        let before = pick::bounds(&pad.drawing, &[0]).expect("bounds");

        let ctx = egui::Context::default();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let pen = Pen { pointer: Pointer::Lasso, ..Pen::default() };

        let run = |pad: &mut Pad, events: Vec<egui::Event>| -> (bool, egui::CursorIcon) {
            let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
            let mut changed = false;
            let mut out = ctx.run_ui(input, |ui| {
                changed |= show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 1.0, &tokens, 1.0, true, false, false);
            });
            out.textures_delta.clear();
            (changed, out.platform_output.cursor_icon)
        };

        let (_, cursor) = run(&mut pad, vec![]);
        assert_eq!(cursor, egui::CursorIcon::Crosshair);

        // Draw a lasso loop around stroke 0 in Pointer::Lasso.
        run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(60.0, 60.0)), button(60.0, 60.0, true)]);
        run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(240.0, 60.0))]);
        run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(240.0, 240.0))]);
        run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(60.0, 240.0))]);
        let (changed, _) = run(&mut pad, vec![button(60.0, 240.0, false)]);
        assert!(!changed, "selecting with lasso does not mutate strokes");
        assert_eq!(pad.held, vec![0], "lasso loop selects stroke 0");

        // Hover inside the selection box shows Grab cursor.
        let inside = egui::pos2(150.0, 150.0);
        let (_, cursor) = run(&mut pad, vec![egui::Event::PointerMoved(inside)]);
        assert_eq!(cursor, egui::CursorIcon::Grab);

        // Press and drag immediately inside the selection box without leaving Pointer::Lasso.
        let (changed, cursor) = run(&mut pad, vec![button(inside.x, inside.y, true)]);
        assert!(!changed);
        assert!(pad.is_grabbed(), "pressing inside lasso selection starts a move grab");
        assert_eq!(cursor, egui::CursorIcon::Grabbing);
        assert_eq!(pick::bounds(&pad.drawing, &pad.held), Some(before), "initial grab frame must not jump");

        let dest = egui::pos2(190.0, 175.0);
        let (changed, cursor) = run(&mut pad, vec![egui::Event::PointerMoved(dest)]);
        assert!(!changed);
        assert_eq!(cursor, egui::CursorIcon::Grabbing);
        let moved = pick::bounds(&pad.drawing, &pad.held).expect("moved bounds");
        assert!((moved.0 - (before.0 + 40.0)).abs() < 0.05 && (moved.1 - (before.1 + 25.0)).abs() < 0.05, "moved {moved:?} vs {before:?}");

        let (changed, cursor) = run(&mut pad, vec![button(dest.x, dest.y, false)]);
        assert!(changed, "releasing lasso drag reports changed = true");
        assert!(!pad.is_grabbed());
        assert!(pad.dirty);
        assert_eq!(pad.held, vec![0]);
        assert_eq!(cursor, egui::CursorIcon::Grab, "hovering moved box returns to Grab cursor");

        assert!(pad.can_undo(), "lasso move settles an undo step");
        assert!(pad.undo());
        assert_eq!(pick::bounds(&pad.drawing, &[0]), Some(before), "undo restores pre-move bounds");
    }

    #[test]
    fn lasso_corner_drag_resizes_held_stroke_and_updates_cursors() {
        use crate::ribbon::Pointer;
        let t = TempDir::new("ink-lasso-corner-resize");
        let mut pad = Pad::of_page(t.path());
        let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        s.add(Dab::new(100.0, 100.0, 1.0));
        s.add(Dab::new(200.0, 200.0, 1.0));
        pad.drawing.add(s);
        pad.held = vec![0];
        let before = pick::bounds(&pad.drawing, &pad.held).expect("bounds");

        let ctx = egui::Context::default();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let pen = Pen { pointer: Pointer::Lasso, ..Pen::default() };

        let run = |pad: &mut Pad, events: Vec<egui::Event>| -> (bool, egui::CursorIcon) {
            let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
            let mut changed = false;
            let mut out = ctx.run_ui(input, |ui| {
                changed |= show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 1.0, &tokens, 1.0, true, false, false);
            });
            out.textures_delta.clear();
            (changed, out.platform_output.cursor_icon)
        };

        run(&mut pad, vec![]);

        let right_top = egui::pos2(before.2 + 3.0, before.1 - 3.0);
        let left_bottom = egui::pos2(before.0 - 3.0, before.3 + 3.0);
        let left_top = egui::pos2(before.0 - 3.0, before.1 - 3.0);
        let right_bottom = egui::pos2(before.2 + 3.0, before.3 + 3.0);

        assert_eq!(run(&mut pad, vec![egui::Event::PointerMoved(right_top)]).1, egui::CursorIcon::ResizeNeSw);
        assert_eq!(run(&mut pad, vec![egui::Event::PointerMoved(left_bottom)]).1, egui::CursorIcon::ResizeNeSw);
        assert_eq!(run(&mut pad, vec![egui::Event::PointerMoved(left_top)]).1, egui::CursorIcon::ResizeNwSe);
        assert_eq!(run(&mut pad, vec![egui::Event::PointerMoved(right_bottom)]).1, egui::CursorIcon::ResizeNwSe);

        let (changed, cursor) = run(&mut pad, vec![button(right_bottom.x, right_bottom.y, true)]);
        assert!(!changed);
        assert!(pad.is_grabbed(), "pressing corner handle in Pointer::Lasso starts resize grab");
        assert_eq!(cursor, egui::CursorIcon::ResizeNwSe);
        assert_eq!(pick::bounds(&pad.drawing, &pad.held), Some(before), "initial corner press must not stretch");

        let drag_to = egui::pos2(right_bottom.x + 40.0, right_bottom.y + 30.0);
        let (_, cursor) = run(&mut pad, vec![egui::Event::PointerMoved(drag_to)]);
        assert_eq!(cursor, egui::CursorIcon::ResizeNwSe);

        let (changed, _) = run(&mut pad, vec![button(drag_to.x, drag_to.y, false)]);
        assert!(changed, "releasing corner drag reports changed = true");
        assert!(!pad.is_grabbed());
        assert!(pad.dirty);

        let after = pick::bounds(&pad.drawing, &pad.held).expect("resized bounds");
        let want_w = (before.2 - before.0) + 40.0;
        let want_h = (before.3 - before.1) + 30.0;
        assert!(((after.2 - after.0) - want_w).abs() < 1.0, "width {after:?} want {want_w}");
        assert!(((after.3 - after.1) - want_h).abs() < 1.0, "height {after:?} want {want_h}");
    }

    #[test]
    fn lasso_press_outside_starts_new_loop_and_tap_outside_clears_selection() {
        use crate::ribbon::Pointer;
        let t = TempDir::new("ink-lasso-outside-loop");
        let mut pad = Pad::of_page(t.path());
        let mut s0 = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        s0.add(Dab::new(100.0, 100.0, 1.0));
        s0.add(Dab::new(180.0, 180.0, 1.0));
        pad.drawing.add(s0);
        let mut s1 = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        s1.add(Dab::new(400.0, 100.0, 1.0));
        s1.add(Dab::new(480.0, 180.0, 1.0));
        pad.drawing.add(s1);
        pad.held = vec![0];
        let before0 = pick::bounds(&pad.drawing, &[0]).expect("bounds 0");

        let ctx = egui::Context::default();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let pen = Pen { pointer: Pointer::Lasso, ..Pen::default() };

        let run = |pad: &mut Pad, events: Vec<egui::Event>| -> (bool, egui::CursorIcon) {
            let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
            let mut changed = false;
            let mut out = ctx.run_ui(input, |ui| {
                changed |= show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 1.0, &tokens, 1.0, true, false, false);
            });
            out.textures_delta.clear();
            (changed, out.platform_output.cursor_icon)
        };

        run(&mut pad, vec![]);

        // Hover outside held box shows Crosshair.
        assert_eq!(run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(350.0, 50.0))]).1, egui::CursorIcon::Crosshair);

        // Press and drag outside stroke 0's box to draw a new lasso loop around stroke 1.
        let (_, cursor) = run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(360.0, 60.0)), button(360.0, 60.0, true)]);
        assert!(!pad.is_grabbed(), "pressing outside held box must not grab");
        assert!(!pad.loop_now.is_empty(), "pressing outside starts a new lasso loop");
        assert_eq!(cursor, egui::CursorIcon::Crosshair);

        run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(520.0, 60.0))]);
        run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(520.0, 220.0))]);
        run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(360.0, 220.0))]);
        let (changed, _) = run(&mut pad, vec![button(360.0, 220.0, false)]);
        assert!(!changed);
        assert_eq!(pad.held, vec![1], "new lasso loop selects stroke 1");
        assert_eq!(pick::bounds(&pad.drawing, &[0]), Some(before0), "previous stroke was not moved");

        // Dragging a new loop started outside across the old held box must not hijack into a grab.
        run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(350.0, 140.0)), button(350.0, 140.0, true)]);
        let (_, cursor) = run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(440.0, 140.0))]);
        assert!(!pad.is_grabbed(), "active lasso loop crossing old selection must not grab");
        assert_eq!(cursor, egui::CursorIcon::Crosshair);
        run(&mut pad, vec![button(440.0, 140.0, false)]);
        assert!(pad.held.is_empty(), "2-point loop clears selection on release");

        // Re-select stroke 1 and tap outside to cleanly deselect.
        pad.held = vec![1];
        run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(20.0, 20.0)), button(20.0, 20.0, true)]);
        let (changed, _) = run(&mut pad, vec![button(20.0, 20.0, false)]);
        assert!(!changed);
        assert!(pad.held.is_empty(), "tapping outside selection box clears held ink");
        assert!(!pad.is_grabbed());
    }

    #[test]
    fn escape_clears_held_selection_in_lasso_and_pick() {
        use crate::ribbon::Pointer;
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();

        for pointer in [Pointer::Lasso, Pointer::Pick] {
            let t = TempDir::new("ink-escape-clear");
            let mut pad = Pad::of_page(t.path());
            let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
            s.add(Dab::new(100.0, 100.0, 1.0));
            s.add(Dab::new(200.0, 200.0, 1.0));
            pad.drawing.add(s);
            pad.held = vec![0];

            let ctx = egui::Context::default();
            let pen = Pen { pointer, ..Pen::default() };
            let run = |pad: &mut Pad, events: Vec<egui::Event>| -> (bool, egui::CursorIcon) {
                let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
                let mut changed = false;
                let mut out = ctx.run_ui(input, |ui| {
                    changed |= show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 1.0, &tokens, 1.0, true, false, false);
                });
                out.textures_delta.clear();
                (changed, out.platform_output.cursor_icon)
            };

            let (_, cursor) = run(&mut pad, vec![egui::Event::PointerMoved(egui::pos2(150.0, 150.0))]);
            if pointer == Pointer::Lasso {
                assert_eq!(cursor, egui::CursorIcon::Grab);
            }

            let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
            let (changed, cursor) = run(&mut pad, vec![esc]);
            assert!(!changed, "{pointer:?}: Escape only deselects and does not delete ink");
            assert!(pad.held.is_empty(), "{pointer:?}: Escape clears pad.held");
            assert!(!pad.is_grabbed(), "{pointer:?}: Escape clears pad.grabbed");
            assert_eq!(pad.strokes(), 1, "{pointer:?}: stroke remains in drawing");
            if pointer == Pointer::Lasso {
                assert_eq!(cursor, egui::CursorIcon::Crosshair, "cursor reverts to Crosshair immediately after Escape");
            }
        }
    }

    #[test]
    fn held_area_is_unexpanded_box_while_handles_cover_corners() {
        use crate::ribbon::Pointer;
        let t = TempDir::new("ink-held-area-unexpanded");
        let mut pad = Pad::of_page(t.path());
        let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        s.add(Dab::new(100.0, 100.0, 1.0));
        s.add(Dab::new(200.0, 200.0, 1.0));
        pad.drawing.add(s);
        pad.held = vec![0];
        let b = pick::bounds(&pad.drawing, &pad.held).expect("bounds");
        let expected_box = egui::Rect::from_min_max(egui::pos2(b.0, b.1), egui::pos2(b.2, b.3)).expand(3.0);

        let ctx = egui::Context::default();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        for pointer in [Pointer::Write, Pointer::Lasso, Pointer::Pick] {
            let pen = Pen { pointer, ..Pen::default() };
            let input = egui::RawInput { screen_rect: Some(body), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, &mut pad, pen, 1.0, &tokens, 1.0, true, false, true);
            });
            out.textures_delta.clear();

            assert_eq!(held_area(&ctx), Some(expected_box), "{pointer:?}: held_area must be unexpanded held_box");
            let edge_outside = egui::pos2(expected_box.center().x, expected_box.min.y - 10.0);
            assert!(!held_area(&ctx).is_some_and(|r| r.contains(edge_outside)), "{pointer:?}: 10pt outside top edge must not be inside held_area");
            assert!(!held_handle_at(&ctx, edge_outside), "{pointer:?}: 10pt outside top edge midpoint must not hit a corner handle");

            let outer_corner = expected_box.right_bottom() + vec2(10.0, 10.0);
            assert!(
                !held_area(&ctx).is_some_and(|r| r.contains(outer_corner)),
                "{pointer:?}: outer corner reach is in held_handles_id, not held_area"
            );
            assert!(held_handle_at(&ctx, outer_corner), "{pointer:?}: outer corner handle must still hit via held_handle_at");

            let inside = expected_box.center();
            assert!(held_area(&ctx).is_some_and(|r| r.contains(inside)));
            assert!(held_handle_at(&ctx, inside));
        }
    }

    #[test]
    fn zero_movement_click_on_held_ink_does_not_mark_dirty() {
        use crate::ribbon::Pointer;
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let center = egui::pos2(150.0, 150.0);

        for pointer in [Pointer::Lasso, Pointer::Pick, Pointer::Write] {
            let t = TempDir::new("ink-zero-drag-clean");
            let mut pad = Pad::of_page(t.path());
            let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
            s.add(Dab::new(100.0, 100.0, 1.0));
            s.add(Dab::new(200.0, 200.0, 1.0));
            pad.drawing.add(s);
            pad.kept = pad.drawing.strokes.clone();
            pad.held = vec![0];
            let before = pick::bounds(&pad.drawing, &pad.held).expect("bounds");

            let ctx = egui::Context::default();
            let pen = Pen { pointer, ..Pen::default() };
            let run = |pad: &mut Pad, events: Vec<egui::Event>, allow: bool, cancel: bool| -> bool {
                let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
                let mut changed = false;
                let mut out = ctx.run_ui(input, |ui| {
                    changed |= show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 1.0, &tokens, 1.0, allow, cancel, false);
                });
                out.textures_delta.clear();
                changed
            };

            assert!(!run(&mut pad, vec![], true, false));
            assert!(!run(&mut pad, vec![egui::Event::PointerMoved(center), button(center.x, center.y, true)], true, false));
            let changed = run(&mut pad, vec![button(center.x, center.y, false)], true, false);
            assert!(!changed, "{pointer:?}: zero-movement click on held ink must not report changed");
            assert!(!pad.dirty, "{pointer:?}: zero-movement click must not mark pad dirty");
            assert!(!pad.can_undo(), "{pointer:?}: zero-movement click must not record an undo step");
            assert_eq!(pick::bounds(&pad.drawing, &pad.held), Some(before));

            // Also verify cutting short a grab before any movement does not mark dirty.
            assert!(!run(&mut pad, vec![egui::Event::PointerMoved(center), button(center.x, center.y, true)], true, false));
            let changed_cancel = run(&mut pad, vec![], false, true);
            assert!(!changed_cancel, "{pointer:?}: canceling an unmoved grab must not report changed");
            assert!(!pad.dirty, "{pointer:?}: canceling an unmoved grab must not mark dirty");
        }
    }

    #[test]
    fn paste_strokes_detailed_pastes_what_fits_and_reports_page_full_and_empty() {
        let t = TempDir::new("ink-paste-limit");
        let mut pad = Pad::of_page(t.path());
        let make_stroke = |x: f32| {
            let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 3.0);
            s.add(Dab::new(x, 10.0, 1.0));
            s.add(Dab::new(x + 5.0, 10.0, 1.0));
            s
        };
        for i in 0..(nocturne_ink::MAX_STROKES - 10) {
            pad.drawing.strokes.push(make_stroke(i as f32));
        }
        let mut clip = Drawing::new(100.0, 100.0);
        for i in 0..20 {
            clip.add(make_stroke(i as f32 * 2.0));
        }

        // 19,990 + 20 -> pastes the 10 that fit and reports partial outcome.
        assert_eq!(pad.paste_strokes_detailed(clip.clone(), (100.0, 100.0)), PasteResult::Added { pasted: 10, total: 20 });
        assert_eq!(pad.drawing.strokes.len(), nocturne_ink::MAX_STROKES);
        assert_eq!(pad.holding(), 10);

        // At 20,000 strokes -> reports PageFull with exact counts.
        assert_eq!(
            pad.paste_strokes_detailed(clip, (100.0, 100.0)),
            PasteResult::PageFull { have: nocturne_ink::MAX_STROKES, max: nocturne_ink::MAX_STROKES }
        );

        // Empty clipboard drawing -> Empty.
        let mut fresh = Pad::of_page(t.path());
        assert_eq!(fresh.paste_strokes_detailed(Drawing::new(10.0, 10.0), (50.0, 50.0)), PasteResult::Empty);
    }

    #[test]
    fn touch_slop_keeps_stationary_finger_hold_from_moving_held_ink() {
        use crate::ribbon::Pointer;
        let t = TempDir::new("ink-touch-slop");
        let mut pad = Pad::of_page(t.path());
        let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, 4.0);
        s.add(Dab::new(100.0, 100.0, 1.0));
        s.add(Dab::new(200.0, 200.0, 1.0));
        pad.drawing.add(s);
        pad.kept = pad.drawing.strokes.clone();
        pad.held = vec![0];
        let before = pick::bounds(&pad.drawing, &pad.held).expect("bounds");

        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0));
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let center = egui::pos2(150.0, 150.0);
        let ctx = egui::Context::default();
        let pen = Pen { pointer: Pointer::Lasso, ..Pen::default() };

        pad.set_grab_touch_slop(crate::touch_ux::LONG_PRESS_MOVE_TOLERANCE_PTS);
        let run = |pad: &mut Pad, events: Vec<egui::Event>| -> bool {
            let input = egui::RawInput { events, screen_rect: Some(body), ..Default::default() };
            let mut changed = false;
            let mut out = ctx.run_ui(input, |ui| {
                changed |= show_with_input_and_handles(ui, body, body, egui::Pos2::ZERO, pad, pen, 1.0, &tokens, 1.0, true, false, true);
            });
            out.textures_delta.clear();
            changed
        };

        assert!(!run(&mut pad, vec![]));
        // Finger lands and jitters by 2 pt (within 10 pt touch slop) -> must NOT move ink.
        assert!(!run(&mut pad, vec![egui::Event::PointerMoved(center), button(center.x, center.y, true)]));
        assert!(!run(&mut pad, vec![egui::Event::PointerMoved(center + vec2(2.0, -1.5))]));
        assert_eq!(pick::bounds(&pad.drawing, &pad.held), Some(before), "finger jitter within slop must not move ink");
        assert!(!pad.gesture_active(), "unmoved grab within slop must not hide the selection pill");
        // Canceling the grab (as long press does) leaves ink untouched.
        pad.cancel_grab();
        assert!(!run(&mut pad, vec![button(center.x + 2.0, center.y - 1.5, false)]));
        assert_eq!(pick::bounds(&pad.drawing, &pad.held), Some(before));

        // Dragging past slop DOES move the ink.
        assert!(!run(&mut pad, vec![egui::Event::PointerMoved(center), button(center.x, center.y, true)]));
        assert!(!run(&mut pad, vec![egui::Event::PointerMoved(center + vec2(30.0, 0.0))]));
        let moved = run(&mut pad, vec![button(center.x + 30.0, center.y, false)]);
        assert!(moved, "dragging past touch slop must commit move");
        let after = pick::bounds(&pad.drawing, &pad.held).expect("bounds after move");
        assert!((after.0 - (before.0 + 30.0)).abs() < 1.0, "{after:?} vs {before:?}");
    }
}
