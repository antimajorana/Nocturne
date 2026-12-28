//! Folio's dotted paper, aligned to the canvas and painted only within the visible view.

use egui::{Color32, Painter, Pos2, Rect, Shape, pos2};

pub(crate) const SPACING: f32 = 22.0;
const MIN_VISIBLE_SPACING: f32 = 14.0;

pub(crate) fn paint(painter: &Painter, viewport: Rect, origin: Pos2, zoom: f32, colour: Color32) {
    let clip = viewport.intersect(painter.clip_rect());
    if colour == Color32::TRANSPARENT || !clip.is_finite() || !clip.is_positive() || !origin.is_finite() || !zoom.is_finite() || zoom <= 0.0 {
        return;
    }

    // At overview zoom, keep every nth row and column of the paper's grid.
    let pitch = SPACING * zoom;
    let min_spacing = MIN_VISIBLE_SPACING.max(clip.width().max(clip.height()) / 200.0);
    let step = pitch * (min_spacing / pitch).ceil().max(1.0);
    if !step.is_finite() || step <= 0.0 {
        return;
    }
    let radius = (zoom * 0.92).clamp(0.6, 1.15);
    let mut dots = Vec::new();
    for y in visible_axis(clip.min.y, clip.max.y, origin.y, step) {
        for x in visible_axis(clip.min.x, clip.max.x, origin.x, step) {
            dots.push(Shape::circle_filled(pos2(x, y), radius, colour));
        }
    }
    painter.with_clip_rect(clip).add(Shape::Vec(dots));
}

fn visible_axis(min: f32, max: f32, origin: f32, step: f32) -> impl Iterator<Item = f32> {
    let first = min + (origin - min).rem_euclid(step);
    std::iter::successors(Some(first), move |at| {
        let next = *at + step;
        (next > *at).then_some(next)
    })
    .take_while(move |at| *at <= max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dots_follow_the_origin_and_only_visit_the_visible_view() {
        let visible = |origin| visible_axis(8.0, 60.0, origin, SPACING).collect::<Vec<_>>();
        assert_eq!(visible(2.0), [24.0, 46.0]);
        assert_eq!(visible(9.0), [9.0, 31.0, 53.0]);
        assert_eq!(visible(9.0 - 10_000.0 * SPACING), visible(9.0));
    }
}
