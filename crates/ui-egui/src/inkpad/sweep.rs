//! Erase in page coordinates. Filter through existing bounds, replace only
//! strokes that changed and preserve the meshes of all other strokes.
use super::{InkRenderCache, Pad, STROKES_PER_CHUNK, Stroke, ink_rect, shape_bytes};
use egui::{Rect, pos2};

impl InkRenderCache {
    pub(super) fn append_bounds(&mut self, bounds: [f32; 4], empty: bool) {
        let rect = ink_rect(bounds);
        if self.bounds.len().is_multiple_of(STROKES_PER_CHUNK) {
            self.chunks.push(rect);
        } else if let Some(last) = self.chunks.last_mut() {
            *last = last.union(rect);
        }
        self.bounds.push(bounds);
        if !empty {
            self.content = Some(self.content.map_or(rect, |content| content.union(rect)));
        }
    }

    /// Return indices in paint order. A tap can walk the same list backwards
    /// for the topmost stroke, without testing the outlines of distant ink.
    pub(super) fn nearby(&self, area: Rect) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.chunks
            .iter()
            .enumerate()
            .filter(move |(_, bounds)| bounds.intersects(area))
            .flat_map(move |(i, _)| i * STROKES_PER_CHUNK..((i + 1) * STROKES_PER_CHUNK).min(self.bounds.len()))
            .filter(move |&i| ink_rect(self.bounds[i]).intersects(area))
    }

    fn replacements(&self, strokes: &[Stroke], path: &[(f32, f32)], radius: f32, pixel: bool) -> Vec<(usize, Vec<Stroke>)> {
        let area = path.iter().fold(Rect::NOTHING, |r, &(x, y)| r.union(Rect::from_pos(pos2(x, y)))).expand(radius);
        let mut room = nocturne_ink::MAX_STROKES.saturating_sub(strokes.len());
        let mut edits = Vec::new();
        for i in self.nearby(area) {
            if let Some(parts) = nocturne_ink::erase::sweep(&strokes[i], path, radius, pixel)
                && parts.len() <= room + 1
            {
                room = room + 1 - parts.len();
                edits.push((i, parts));
            }
        }
        edits
    }

    fn replace(&mut self, strokes: &mut Vec<Stroke>, edits: Vec<(usize, Vec<Stroke>)>) {
        // The indices used by placement and visibility can move even for
        // untouched strokes. Only the original page-space geometry survives.
        let mut old = std::mem::take(self);
        self.view = old.view;
        let mut edits = edits.into_iter().peekable();
        self.bounds.reserve(strokes.len());
        self.shapes.reserve(strokes.len());
        let mut updated = Vec::with_capacity(strokes.len());
        for (i, stroke) in std::mem::take(strokes).into_iter().enumerate() {
            if let Some((_, parts)) = edits.next_if(|(at, _)| *at == i) {
                for piece in parts {
                    updated.push(piece);
                    self.update(&updated);
                    self.shapes.push(None);
                }
            } else {
                let shape = old.shapes.get_mut(i).and_then(Option::take);
                self.shape_bytes += shape_bytes(&shape);
                self.shapes.push(shape);
                self.append_bounds(old.bounds[i], stroke.is_empty());
                updated.push(stroke);
            }
        }
        *strokes = updated;
    }
}

impl Pad {
    /// Dragging and resizing keep the stroke indices stable. Drop only the
    /// changed geometry and rebuild just the bounds of its affected chunks.
    pub(super) fn refresh_held(&mut self) {
        self.append_from = None;
        let strokes = &self.drawing.strokes;
        let cache = self.render.get_mut();
        if cache.bounds.len() != strokes.len() {
            *cache = InkRenderCache::default();
            return;
        }
        cache.overview = crate::minimap::Overview::default();
        let mut dirty = vec![false; cache.chunks.len()];
        for &i in &self.held {
            let Some(stroke) = strokes.get(i) else { continue };
            cache.bounds[i] = stroke.bounds().map_or([0.; 4], Into::into);
            if let Some(shape) = cache.shapes.get_mut(i) {
                cache.shape_bytes = cache.shape_bytes.saturating_sub(shape_bytes(shape));
                *shape = None;
            }
            dirty[i / STROKES_PER_CHUNK] = true;
        }
        for (i, _) in dirty.iter().enumerate().filter(|(_, d)| **d) {
            let start = i * STROKES_PER_CHUNK;
            let end = (start + STROKES_PER_CHUNK).min(strokes.len());
            cache.chunks[i] = cache.bounds[start..end].iter().copied().map(ink_rect).fold(Rect::NOTHING, Rect::union);
        }
        cache.content = cache.chunks.iter().copied().reduce(Rect::union);
        cache.placement = None;
        cache.placed.clear();
        cache.placed_bytes = 0;
        cache.visible_clip = None;
        cache.visible.clear();
        cache.visible_through = 0;
    }

    pub(super) fn erase_path(&mut self, path: &[(f32, f32)], radius: f32, pixel: bool) -> bool {
        let cache = self.render.get_mut();
        cache.update(&self.drawing.strokes);
        let edits = cache.replacements(&self.drawing.strokes, path, radius, pixel);
        if edits.is_empty() {
            return false;
        }
        cache.replace(&mut self.drawing.strokes, edits);
        self.append_from = None;
        true
    }

    pub(super) fn pick_at(&self, x: f32, y: f32, radius: f32) -> Option<usize> {
        let mut cache = self.render.borrow_mut();
        cache.update(&self.drawing.strokes);
        let rect = Rect::from_pos(pos2(x, y)).expand(radius);
        cache.nearby(rect).rev().find(|&i| nocturne_ink::shape::touches(&self.drawing.strokes[i], x, y, radius))
    }
}
