//! Map the painted editor to UIKit view points and UTF-16 grapheme boundaries.
//! Keep the visual runs separate. A single logical selection can cover several
//! disjoint rectangles, even on a single line of mixed-direction text.

use super::{MIN_CARET_WIDTH_PTS, TextDocumentModel, sanitize_zoom_factor};
use egui::{Pos2, Rect, pos2, vec2};
use nocturne_ui_egui::app::platform_text::{PlatformTextLayout, PlatformTextTarget};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
struct Edge {
    offset: usize,
    x: f32,
}

struct Run {
    edges: Vec<Edge>,
    top: f32,
    height: f32,
    rtl: bool,
}

impl Run {
    fn rect(&self, x1: f32, x2: f32) -> Rect {
        Rect::from_min_size(pos2(x1.min(x2), self.top), vec2((x2 - x1).abs().max(MIN_CARET_WIDTH_PTS), self.height))
    }

    fn distance(&self, point: Pos2, x: f32) -> (f32, f32) {
        let y = point.y.clamp(self.top, self.top + self.height);
        ((y - point.y).abs(), (x - point.x).abs())
    }
}

/// One UIKit selection rectangle, in view points.
pub struct SelectionRect {
    pub rect: Rect,
    pub rtl: bool,
    pub contains_start: bool,
    pub contains_end: bool,
}

/// A keyboard snapshot for a rendered block, table cell or page title. Never
/// reuse these offsets after an edit or a move to a different document window.
pub struct TextGeometry {
    target: PlatformTextTarget,
    window_start: usize,
    text: String,
    runs: Vec<Run>,
    visual: Vec<usize>,
    len: usize,
}

impl TextGeometry {
    /// Build edges only at extended grapheme boundaries inside the native window.
    pub fn from_layout(doc: &TextDocumentModel, layout: &PlatformTextLayout, zoom: f32) -> Option<Self> {
        if doc.marked.is_some() {
            return None;
        }
        let target = doc.target.clone()?;
        let scale = sanitize_zoom_factor(zoom);
        let mut boundaries = vec![(0, 0)];
        let (mut chars, mut len) = (0, 0);
        for cluster in doc.text.graphemes(true) {
            chars += cluster.chars().count();
            len += cluster.encode_utf16().count();
            boundaries.push((chars, len));
        }
        let mut runs = Vec::new();
        for row in layout.runs(doc.window_start, chars) {
            let at = boundaries.partition_point(|(c, _)| *c < row.start);
            let edges: Vec<_> = boundaries[at..]
                .iter()
                .map_while(|&(c, offset)| {
                    let x = *row.x.get(c - row.start)? * scale;
                    x.is_finite().then_some(Edge { offset, x })
                })
                .collect();
            let top = row.top * scale;
            let height = row.height * scale;
            if !edges.is_empty() && top.is_finite() && height.is_finite() && height > 0.0 {
                runs.push(Run { edges, top, height, rtl: row.rtl });
            }
        }
        if runs.is_empty() {
            return None;
        }
        runs.sort_by(|a, b| a.top.total_cmp(&b.top));
        let mut visual: Vec<_> = boundaries.into_iter().map(|(_, offset)| offset).collect();
        if runs.iter().any(|r| r.rtl) {
            Self::order_visual_stops(&runs, &mut visual, len, nocturne_model::direction(&doc.text).is_rtl());
        }
        Some(Self { target, window_start: doc.window_start, text: doc.text.clone(), runs, visual, len })
    }

    /// UITextPosition carries a logical offset without directional affinity.
    /// Keep a single stop for each grapheme boundary. Like locate(), prefer a
    /// run's leading edge over a preceding run's trailing edge at the same offset.
    fn order_visual_stops(runs: &[Run], offsets: &mut [usize], len: usize, rtl: bool) {
        let mut positions = vec![None; len + 1];
        for run in runs {
            for (index, edge) in run.edges.iter().enumerate() {
                let terminal = index + 1 == run.edges.len();
                let slot = &mut positions[edge.offset];
                if slot.is_none() || (!terminal && matches!(slot, Some((_, _, true)))) {
                    *slot = Some((run.top, edge.x, terminal));
                }
            }
        }
        // The painter leaves the spaces between words as physical gaps. Keep
        // their logical offsets even if they have no separate glyph positions.
        let mut previous = positions.iter().flatten().next().copied();
        for &offset in offsets.iter() {
            previous = positions[offset].or(previous);
            positions[offset] = previous;
        }
        // Rightward movement goes to the previous row in an RTL paragraph.
        // Tied glyph advances are ordered by logical offset, never run order.
        offsets.sort_by(|&a, &b| {
            let (Some((ay, ax, _)), Some((by, bx, _))) = (positions[a], positions[b]) else { return a.cmp(&b) };
            let rows = if rtl { by.total_cmp(&ay) } else { ay.total_cmp(&by) };
            rows.then(ax.total_cmp(&bx)).then_with(|| if rtl { b.cmp(&a) } else { a.cmp(&b) })
        });
    }

    /// The responder can edit its text before egui paints the next frame.
    pub fn matches(&self, doc: &TextDocumentModel) -> bool {
        doc.marked.is_none() && doc.target.as_ref() == Some(&self.target) && doc.window_start == self.window_start && doc.text == self.text
    }

    fn locate(&self, offset: usize) -> Option<(&Run, Edge)> {
        // At a soft wrap prefer the beginning of the following row.
        self.runs
            .iter()
            .filter_map(|run| {
                let index = run.edges.partition_point(|e| e.offset < offset).min(run.edges.len() - 1);
                let edge = *run.edges.get(index)?;
                Some((run, edge, (offset.abs_diff(edge.offset), index + 1 == run.edges.len())))
            })
            .min_by_key(|(_, _, rank)| *rank)
            .map(|(run, edge, _)| (run, edge))
    }

    /// The caret at a logical UTF-16 offset, in UIKit view points.
    pub fn caret(&self, offset: usize) -> Option<Rect> {
        let (run, edge) = self.locate(offset)?;
        Some(run.rect(edge.x, edge.x))
    }

    /// Selection fragments, in logical order, with endpoints for UIKit handles.
    pub fn selection(&self, start: usize, end: usize) -> Vec<SelectionRect> {
        let mut pieces = Vec::new();
        for run in &self.runs {
            let Some(first) = run.edges.iter().rev().find(|e| e.offset <= start).or_else(|| run.edges.first()) else { continue };
            let Some(last) = run.edges.iter().find(|e| e.offset >= end).or_else(|| run.edges.last()) else { continue };
            if start < end && first.offset < last.offset {
                pieces.push((
                    first.offset,
                    SelectionRect { rect: run.rect(first.x, last.x), rtl: run.rtl, contains_start: false, contains_end: false },
                ));
            }
        }
        pieces.sort_by_key(|(offset, _)| *offset);
        if let Some((_, piece)) = pieces.first_mut() {
            piece.contains_start = true;
        }
        if let Some((_, piece)) = pieces.last_mut() {
            piece.contains_end = true;
        }
        pieces.into_iter().map(|(_, piece)| piece).collect()
    }

    /// Point queries prefer the row under the pointer, then the closest glyph edge.
    pub fn closest(&self, point: Pos2, range: Option<(usize, usize)>) -> Option<usize> {
        if !point.is_finite() {
            return None;
        }
        let (a, b) = range.unwrap_or((0, self.len));
        let mut best = None;
        for run in &self.runs {
            for edge in &run.edges {
                if edge.offset < a.min(b) || edge.offset > a.max(b) {
                    continue;
                }
                let rank = run.distance(point, edge.x);
                if best.is_none_or(|(old, _)| rank < old) {
                    best = Some((rank, edge.offset));
                }
            }
        }
        best.map(|(_, offset)| offset)
    }

    /// The logical start and end swap sides for a right-to-left selection.
    pub fn horizontal_endpoint(&self, range: (usize, usize), right: bool) -> Option<usize> {
        let (lo, hi) = range;
        let edges = self.runs.iter().flat_map(|run| run.edges.iter()).filter(|e| lo <= e.offset && e.offset <= hi);
        let edge = if right { edges.max_by(|a, b| a.x.total_cmp(&b.x)) } else { edges.min_by(|a, b| a.x.total_cmp(&b.x)) }?;
        Some(edge.offset)
    }

    /// The entire character cluster beneath the pointer, including combining marks.
    pub fn character_at(&self, point: Pos2) -> Option<(usize, usize)> {
        if !point.is_finite() {
            return None;
        }
        let mut best = None;
        for run in &self.runs {
            for pair in run.edges.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let rank = run.distance(point, point.x.clamp(a.x.min(b.x), a.x.max(b.x)));
                if best.is_none_or(|(old, _)| rank < old) {
                    best = Some((rank, (a.offset, b.offset)));
                }
            }
        }
        best.map(|(_, range)| range)
    }

    /// Repeated single steps and a multi-character move follow the same path.
    pub fn horizontal(&self, offset: usize, delta: isize) -> Option<usize> {
        let index = self.visual.iter().position(|at| *at == offset).or_else(|| {
            let (_, edge) = self.locate(offset)?;
            self.visual.iter().position(|at| *at == edge.offset)
        })?;
        self.visual.get(index.checked_add_signed(delta)?).copied()
    }

    /// Move by rendered lines, preserving the insertion column across soft wraps.
    pub fn vertical(&self, offset: usize, delta: isize) -> Option<usize> {
        let (run, edge) = self.locate(offset)?;
        let mut y = run.top + run.height / 2.0;
        for _ in 0..delta.unsigned_abs() {
            let next = if delta < 0 { self.runs.iter().rev().find(|r| r.top + r.height <= y) } else { self.runs.iter().find(|r| r.top > y) };
            let Some(next) = next else {
                return Some(if delta < 0 { 0 } else { self.len });
            };
            y = next.top + next.height / 2.0;
        }
        self.closest(pos2(edge.x, y), None)
    }

    /// The rendered text area, clipped to the visible responder. Never hand off
    /// offscreen lines to the Pencil's indirect Scribble interaction.
    pub fn visible_bounds(&self, bounds: Rect) -> Option<Rect> {
        let mut area = Rect::NOTHING;
        for run in &self.runs {
            let rect = run.rect(run.edges.first()?.x, run.edges.last()?.x).intersect(bounds);
            if rect.is_positive() {
                area = area.union(rect);
            }
        }
        area.is_positive().then_some(area)
    }
}

impl TextDocumentModel {
    /// Directional keyboard movement is measured in characters. UITextInput's
    /// storage API (positionFromPosition:offset:) continues to use UTF-16 units.
    pub fn move_graphemes(&self, position: usize, delta: isize) -> Option<usize> {
        let mut boundaries = vec![0_usize];
        let mut n = 0;
        for cluster in self.text.graphemes(true) {
            n += cluster.encode_utf16().count();
            boundaries.push(n);
        }
        let at = boundaries.partition_point(|p| *p < position);
        let origin = if delta > 0 && boundaries.get(at) != Some(&position) { at.saturating_sub(1) } else { at };
        boundaries.get(origin.checked_add_signed(delta)?).copied()
    }
}
