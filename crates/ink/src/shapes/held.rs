//! Geometric fits for a single freehand stroke after the pen comes to rest.

use std::f32::consts::TAU;

use super::{ROUND_STEPS, Shape, along};
use crate::Dab;

/// Recognizes held lines, arrows, polygons, five-pointed stars, circles and ellipses.
/// The result is a clean trace in page coordinates, using the supplied pressure throughout.
/// `zoom` converts page coordinates to screen points for the minimum gesture size.
pub fn recognize_held(drawn: &[Dab], zoom: f32, pressure: f32) -> Option<(Shape, Vec<Dab>)> {
    let first = *drawn.first()?;
    let last = *drawn.last()?;
    if !(zoom.is_finite() && zoom > 0.0) || drawn.iter().any(|&d| xy(d) != xy(d.sane())) {
        return None;
    }
    let farthest = |from: Dab| drawn.iter().enumerate().max_by(|(_, a), (_, b)| from.distance_to(**a).total_cmp(&from.distance_to(**b)));
    let (anchor, opposite) = farthest(first)?;
    let size = opposite.distance_to(*farthest(*opposite)?.1);
    if !size.is_finite() || size * zoom < 12.0 {
        return None;
    }
    let chord = first.distance_to(last);
    if size * zoom >= 28.0 {
        if drawn.len() >= 4 && chord <= size * 0.18 {
            // Start the closed polygon search on an extreme of the outline so the pen's
            // start and end along a side are treated as part of that side.
            let outline: Vec<_> = drawn[anchor..].iter().chain(&drawn[..=anchor]).copied().collect();
            return rounded_box(&outline, pressure)
                .or_else(|| polygon(&outline, size, pressure))
                .or_else(|| regular_outline(&outline, size, pressure))
                .or_else(|| oval(&outline, zoom, pressure));
        }
        if let Some(arrow) = arrow(drawn, size, zoom, pressure) {
            return Some((Shape::Arrow, arrow));
        }
    }
    let tolerance = (2.0 / zoom + chord * 0.025).min(chord * 0.065);
    (chord * zoom >= 12.0 && straight(drawn, tolerance))
        .then(|| (Shape::Line, vec![Dab::new(first.x, first.y, pressure), Dab::new(last.x, last.y, pressure)]))
}

fn polygon(outline: &[Dab], size: f32, pressure: f32) -> Option<(Shape, Vec<Dab>)> {
    let tolerance = size * 0.05;
    let corners = bends(outline, tolerance, 4)?;
    let count = corners.len() - 1;
    if !(3..=4).contains(&count) {
        return None;
    }
    let mut sides = [0.0; 4];
    let mut winding = 0.0;
    let mut smallest_turn = 1.0_f32;
    for i in 0..count {
        let edge = &outline[corners[i]..=corners[i + 1]];
        let [a, b, c] = [i, i + 1, (i + 2) % count].map(|j| outline[corners[j]]);
        let side = a.distance_to(b);
        let turn = cross(a, b, c) / (side * b.distance_to(c));
        if side < size * 0.16 || turn.abs() < 0.32 || turn * winding < 0.0 || !straight(edge, tolerance) {
            return None;
        }
        sides[i] = side;
        winding = turn.signum();
        smallest_turn = smallest_turn.min(turn.abs());
    }
    if count == 3 {
        let points: Vec<_> = corners.iter().map(|&i| xy(outline[i])).collect();
        return Some((Shape::Triangle, along(&points, pressure)));
    }

    let [a, b, c, d, _] = corners.as_slice() else { return None };
    let [a, b, c, d] = [a, b, c, d].map(|&i| outline[i]);
    let [ab, bc, cd, da] = sides;
    let center_ac = ((a.x + c.x) * 0.5, (a.y + c.y) * 0.5);
    let center_bd = ((b.x + d.x) * 0.5, (b.y + d.y) * 0.5);
    let (cx, cy) = ((center_ac.0 + center_bd.0) * 0.5, (center_ac.1 + center_bd.1) * 0.5);
    if ab.max(cd) > ab.min(cd) * 1.35 || bc.max(da) > bc.min(da) * 1.35 || (center_ac.0 - center_bd.0).hypot(center_ac.1 - center_bd.1) > size * 0.10
    {
        return None;
    }
    let half_u = (ab + cd) * 0.25;
    let half_v = (bc + da) * 0.25;
    let ac = a.distance_to(c);
    let bd = b.distance_to(d);
    let diagonal_ratio = ac.max(bd) / ac.min(bd);
    let side_ratio = half_u.max(half_v) / half_u.min(half_v);
    if diagonal_ratio > 1.20 && side_ratio <= 1.25 {
        // A non-square diamond has perpendicular diagonals of unequal length.
        let ax = (a.x - c.x) / ac;
        let ay = (a.y - c.y) / ac;
        let ortho = (ax * (b.x - d.x) + ay * (b.y - d.y)) / bd;
        if ortho.abs() > 0.30 {
            return None;
        }
        let (ux, uy) = (ax * ac * 0.5, ay * ac * 0.5);
        let (vx, vy) = (-winding * ay * bd * 0.5, winding * ax * bd * 0.5);
        let points = [(cx + ux, cy + uy), (cx + vx, cy + vy), (cx - ux, cy - uy), (cx - vx, cy - vy), (cx + ux, cy + uy)];
        return Some((Shape::Diamond, along(&points, pressure)));
    }
    if diagonal_ratio > 1.20 || smallest_turn < 0.85 {
        return None;
    }
    let (shape, half_u, half_v) = if side_ratio <= 1.25 {
        let half_side = (half_u + half_v) * 0.5;
        (Shape::Square, half_side, half_side)
    } else {
        (Shape::Rectangle, half_u, half_v)
    };
    // Average each side with its opposite and rotate the second pair to the first axis.
    let ux = b.x - a.x + c.x - d.x + winding * (c.y - b.y + d.y - a.y);
    let uy = b.y - a.y + c.y - d.y - winding * (c.x - b.x + d.x - a.x);
    let len = ux.hypot(uy);
    let (ax, ay) = (ux / len, uy / len);
    let (ux, uy) = (ax * half_u, ay * half_u);
    let (vx, vy) = (-winding * ay * half_v, winding * ax * half_v);
    let points = [
        (cx - ux - vx, cy - uy - vy),
        (cx + ux - vx, cy + uy - vy),
        (cx + ux + vx, cy + uy + vy),
        (cx - ux + vx, cy - uy + vy),
        (cx - ux - vx, cy - uy - vy),
    ];
    Some((shape, along(&points, pressure)))
}

/// A five-pointed star can be drawn by crossing the middle or following
/// its perimeter. Match the actual order of the corners in both cases.
/// Fitting the orientation from every vertex avoids an axis-aligned snap.
fn regular_outline(outline: &[Dab], size: f32, pressure: f32) -> Option<(Shape, Vec<Dab>)> {
    let tolerance = size * 0.032;
    // A whole side can be parallel to the chord. A tiny rounding error can
    // then pick the middle of that side as a bend. Remove such extra points
    // only when the complete merged edge passes the same straightness test.
    let mut corners = bends(outline, tolerance, 15)?;
    let mut i = 1;
    while i + 1 < corners.len() {
        if straight(&outline[corners[i - 1]..=corners[i + 1]], tolerance) {
            corners.remove(i);
        } else {
            i += 1;
        }
    }
    let count = corners.len().checked_sub(1)?;
    if !matches!(count, 5 | 6 | 10) || corners.windows(2).any(|w| !straight(&outline[w[0]..=w[1]], tolerance)) {
        return None;
    }
    let vertices: Vec<_> = corners[..count].iter().map(|&i| outline[i]).collect();
    let n = count as f32;
    let cx = vertices.iter().map(|v| v.x).sum::<f32>() / n;
    let cy = vertices.iter().map(|v| v.y).sum::<f32>() / n;
    let candidates: &[(Shape, f32)] = match count {
        5 => &[(Shape::Pentagon, 1.), (Shape::Star, 2.)],
        6 => &[(Shape::Hexagon, 1.)],
        _ => &[(Shape::Star, 1.)],
    };
    for &(shape, steps) in candidates {
        for direction in [-1., 1.] {
            let unit = |i: usize| {
                let angle = direction * TAU * steps * i as f32 / n;
                let scale = if count == 10 && i % 2 == 1 { 0.382 } else { 1. };
                (scale * angle.cos(), scale * angle.sin())
            };
            // Least squares rotation and uniform scale about the centroid.
            let (mut dot, mut det, mut weight) = (0., 0., 0.);
            for (i, p) in vertices.iter().enumerate() {
                let (u, v) = unit(i);
                let (x, y) = (p.x - cx, p.y - cy);
                dot += u * x + v * y;
                det += u * y - v * x;
                weight += u * u + v * v;
            }
            let mut points = Vec::with_capacity(count + 1);
            for (i, p) in vertices.iter().enumerate() {
                let (u, v) = unit(i);
                let (x, y) = (cx + (u * dot - v * det) / weight, cy + (u * det + v * dot) / weight);
                if (p.x - x).hypot(p.y - y) > size * 0.075 {
                    break;
                }
                points.push((x, y));
            }
            if points.len() == count {
                points.push(points[0]);
                return Some((shape, along(&points, pressure)));
            }
        }
    }
    None
}

/// Use the four parallel/perpendicular sides to infer rotation. Multiplying
/// tangent angles by four makes all four directions vote for the same axis,
/// even on a square where a principal-axis estimate would be ambiguous.
fn rounded_box(outline: &[Dab], pressure: f32) -> Option<(Shape, Vec<Dab>)> {
    if outline.len() < 16 {
        return None;
    }
    const N: usize = 96;
    let samples = evenly_spaced(outline, N);
    if samples.len() != N {
        return None;
    }
    let mut vote = (0., 0.);
    for i in 0..N {
        let ((ax, ay), (bx, by)) = (samples[i], samples[(i + 2) % N]);
        let angle = (by - ay).atan2(bx - ax) * 4.;
        vote.0 += angle.cos();
        vote.1 += angle.sin();
    }
    if vote.0.hypot(vote.1) < N as f32 * 0.45 {
        return None;
    }
    let (sin, cos) = (vote.1.atan2(vote.0) * 0.25).sin_cos();
    let project = |d: &Dab| {
        let (x, y) = (d.x - outline[0].x, d.y - outline[0].y);
        (x * cos + y * sin, y * cos - x * sin)
    };
    let (mut l, mut r, mut t, mut b) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    for (x, y) in outline.iter().map(project) {
        l = l.min(x);
        r = r.max(x);
        t = t.min(y);
        b = b.max(y);
    }
    let (w, h) = (r - l, b - t);
    let short = w.min(h);
    if short < w.max(h) * 0.22 {
        return None;
    }
    // A circular corner comes closest to the bounding box corner at 45°.
    // Require comparable radii at all four corners and one circuit only.
    let mut radii = [0.; 4];
    for (i, (cx, cy)) in [(l, t), (l, b), (r, t), (r, b)].into_iter().enumerate() {
        let gap = outline.iter().map(project).map(|(x, y)| (x - cx).hypot(y - cy)).fold(f32::INFINITY, f32::min);
        radii[i] = gap / (std::f32::consts::SQRT_2 - 1.);
    }
    let radius = radii.iter().sum::<f32>() * 0.25;
    if !(0.09 * short..=0.36 * short).contains(&radius) || radii.iter().any(|r| (r - radius).abs() > radius * 0.52) {
        return None;
    }
    let perimeter = 2. * (w + h) - (8. - TAU) * radius;
    if (path_length(outline) - perimeter).abs() > perimeter * 0.13 {
        return None;
    }
    for (x, y) in outline.iter().map(project) {
        let dx = x - x.clamp(l + radius, r - radius);
        let dy = y - y.clamp(t + radius, b - radius);
        if (dx.hypot(dy) - radius).abs() > short * 0.045 {
            return None;
        }
    }
    let points = super::rounded_with_radius(l, t, r, b, radius)
        .into_iter()
        .map(|(x, y)| (outline[0].x + x * cos - y * sin, outline[0].y + x * sin + y * cos))
        .collect::<Vec<_>>();
    Some((Shape::RoundedRectangle, along(&points, pressure)))
}

fn oval(outline: &[Dab], zoom: f32, pressure: f32) -> Option<(Shape, Vec<Dab>)> {
    const SAMPLE_COUNT: usize = 64;
    let samples = evenly_spaced(outline, SAMPLE_COUNT);
    let (sx, sy) = samples.iter().fold((0.0, 0.0), |(sx, sy), &(x, y)| (sx + x, sy + y));
    let (mx, my) = (sx / SAMPLE_COUNT as f32, sy / SAMPLE_COUNT as f32);
    let (difference, covariance) = samples.iter().fold((0.0, 0.0), |(difference, covariance), &(x, y)| {
        let (dx, dy) = (x - mx, y - my);
        (difference + dx * dx - dy * dy, covariance + 2.0 * dx * dy)
    });
    let (sin, cos) = (covariance.atan2(difference) * 0.5).sin_cos();
    let project = |(x, y): (f32, f32)| ((x - mx) * cos + (y - my) * sin, -(x - mx) * sin + (y - my) * cos);
    let (left, top, right, bottom) = outline
        .iter()
        .map(|&d| project(xy(d)))
        .fold((f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY), |(left, top, right, bottom), (x, y)| {
            (left.min(x), top.min(y), right.max(x), bottom.max(y))
        });
    let (rx, ry) = ((right - left) * 0.5, (bottom - top) * 0.5);
    if rx.min(ry) * zoom < 6.0 || rx.min(ry) < rx.max(ry) * 0.23 {
        return None;
    }
    let (cx, cy) = ((right + left) * 0.5, (bottom + top) * 0.5);
    let normalize = |p| {
        let (x, y) = project(p);
        ((x - cx) / rx, (y - cy) / ry)
    };
    let (mut prev_x, mut prev_y) = normalize(*samples.last()?);
    let mut sweep = 0.0_f32;
    let mut travel = 0.0_f32;
    let mut error = 0.0;
    for sample in samples {
        let (x, y) = normalize(sample);
        let radius_error = (x.hypot(y) - 1.0).abs();
        if radius_error > 0.19 {
            return None;
        }
        error += radius_error * radius_error;
        let turn = (prev_x * y - prev_y * x).atan2(prev_x * x + prev_y * y);
        sweep += turn;
        travel += turn.abs();
        (prev_x, prev_y) = (x, y);
    }
    // A fitted oval must make exactly one circuit, with little angular backtracking.
    if (sweep.abs() - TAU).abs() > 0.1 || travel - sweep.abs() > 0.40 || error > SAMPLE_COUNT as f32 * 0.09_f32.powi(2) {
        return None;
    }
    let (shape, rx, ry) = if rx.max(ry) <= rx.min(ry) * 1.12 {
        let radius = (rx + ry) * 0.5;
        (Shape::Circle, radius, radius)
    } else {
        (Shape::Ellipse, rx, ry)
    };
    let (start_x, start_y) = normalize(xy(*outline.first()?));
    let start = start_y.atan2(start_x);
    let mut points: Vec<_> = (0..ROUND_STEPS)
        .map(|i| {
            let angle = start + sweep.signum() * TAU * i as f32 / ROUND_STEPS as f32;
            let (x, y) = (cx + rx * angle.cos(), cy + ry * angle.sin());
            (mx + x * cos - y * sin, my + x * sin + y * cos)
        })
        .collect();
    points.push(*points.first()?);
    Some((shape, along(&points, pressure)))
}

fn evenly_spaced(outline: &[Dab], count: usize) -> Vec<(f32, f32)> {
    // Resample by distance so a slow or stationary part of the stroke can't skew the axes.
    let path = path_length(outline);
    let mut samples = Vec::with_capacity(count);
    let mut traveled = 0.0;
    for edge in outline.windows(2) {
        let (a, b) = (edge[0], edge[1]);
        let length = a.distance_to(b);
        if length == 0.0 {
            continue;
        }
        while samples.len() < count {
            let at = path * samples.len() as f32 / count as f32;
            if at > traveled + length {
                break;
            }
            let t = (at - traveled) / length;
            samples.push((a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t));
        }
        traveled += length;
    }
    samples
}

fn arrow(drawn: &[Dab], size: f32, zoom: f32, pressure: f32) -> Option<Vec<Dab>> {
    let corners = bends(drawn, size * 0.027, 4)?;
    let [tail, tip, barb, revisit, last] = corners.as_slice() else { return None };
    let fit = |indices: [usize; 5]| {
        let [tail, tip, barb, revisit, last] = indices.map(|i| drawn[i]);
        let shaft = tail.distance_to(tip);
        if shaft * zoom < 28.0 || tip.distance_to(revisit) > shaft * 0.08 {
            return None;
        }
        let barbs = [barb, last];
        let behind = |point: Dab| ((point.x - tip.x) * (tail.x - tip.x) + (point.y - tip.y) * (tail.y - tip.y)) / shaft;
        if barbs.into_iter().any(|b| {
            !(shaft * 0.08..=shaft * 0.48).contains(&tip.distance_to(b))
                || behind(b) < shaft * 0.05
                || cross(tail, tip, b).abs() < shaft * shaft * 0.025
        }) || cross(tail, tip, barb) * cross(tail, tip, last) >= 0.0
            || indices.windows(2).any(|w| !straight(&drawn[w[0].min(w[1])..=w[0].max(w[1])], size * 0.027))
        {
            return None;
        }
        let (ux, uy) = ((tail.x - tip.x) / shaft, (tail.y - tip.y) / shaft);
        let head = (behind(barb) + behind(last)) * 0.5;
        let wing = (cross(tail, tip, barb).abs() + cross(tail, tip, last).abs()) / (2.0 * shaft);
        let (bx, by) = (tip.x + ux * head, tip.y + uy * head);
        let (vx, vy) = (-uy * wing, ux * wing);
        let points = [xy(tail), xy(tip), (bx + vx, by + vy), xy(tip), (bx - vx, by - vy)];
        Some(along(&points, pressure))
    };
    fit([*tail, *tip, *barb, *revisit, *last]).or_else(|| fit([*last, *revisit, *barb, *tip, *tail]))
}

/// Retains the furthest bend from each chord until the path has the required straight edges.
pub(super) fn bends(points: &[Dab], tolerance: f32, max_edges: usize) -> Option<Vec<usize>> {
    let mut corners = vec![0, points.len().checked_sub(1)?];
    let mut edge = 0;
    while edge + 1 < corners.len() {
        let (start, end) = (corners[edge], corners[edge + 1]);
        let (a, b) = (points[start], points[end]);
        let farthest = (start + 1..end).map(|i| (i, segment_distance(a, b, points[i]))).max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, _)) = farthest.filter(|(_, error)| *error > tolerance) {
            if corners.len() > max_edges {
                return None;
            }
            corners.insert(edge + 1, i);
        } else {
            edge += 1;
        }
    }
    Some(corners)
}

fn straight(points: &[Dab], tolerance: f32) -> bool {
    let (Some(&a), Some(&b)) = (points.first(), points.last()) else { return false };
    path_length(points) <= a.distance_to(b) * 1.18 && points.iter().all(|&p| segment_distance(a, b, p) <= tolerance)
}

fn path_length(points: &[Dab]) -> f32 {
    points.windows(2).map(|edge| edge[0].distance_to(edge[1])).sum()
}

fn segment_distance(a: Dab, b: Dab, p: Dab) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let squared = dx * dx + dy * dy;
    let dot = (p.x - a.x) * dx + (p.y - a.y) * dy;
    if dot <= 0.0 {
        a.distance_to(p)
    } else if dot >= squared {
        b.distance_to(p)
    } else {
        cross(a, b, p).abs() / squared.sqrt()
    }
}

fn cross(a: Dab, b: Dab, p: Dab) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

fn xy(dab: Dab) -> (f32, f32) {
    (dab.x, dab.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_rough_polygons_started_on_a_side_in_either_direction() {
        let rectangle: &[(f32, f32)] = &[
            (30.0, 0.0),
            (57.0, -2.0),
            (94.0, 0.5),
            (97.0, 10.0),
            (96.0, 12.0),
            (98.0, 37.0),
            (70.0, 38.0),
            (46.0, 39.0),
            (0.0, 37.0),
            (2.0, 29.0),
            (-1.0, 0.0),
            (22.0, 1.0),
        ];
        let triangle: &[(f32, f32)] = &[
            (48.0, 55.0),
            (77.0, 56.0),
            (92.0, 54.0),
            (85.0, 42.0),
            (64.0, 21.0),
            (51.0, 0.0),
            (35.0, 14.0),
            (34.0, 15.0),
            (1.0, 55.0),
            (11.0, 53.0),
            (39.0, 55.0),
        ];
        let diamond: &[(f32, f32)] = &[
            (13.0, -20.0),
            (23.0, -3.0),
            (25.0, 1.0),
            (20.0, 12.0),
            (0.0, 41.0),
            (-8.0, 30.0),
            (-25.0, 0.0),
            (-22.0, -6.0),
            (-16.0, -17.0),
            (-2.0, -41.0),
            (10.0, -25.0),
        ];
        for (shape, points, count) in [(Shape::Rectangle, rectangle, 4), (Shape::Triangle, triangle, 3), (Shape::Diamond, diamond, 4)] {
            for angle in [0.0, 0.48, -1.02] {
                let mut drawn = tilted(points, angle);
                for _ in 0..2 {
                    let fitted = fitted(&drawn, shape);
                    let vertices: Vec<_> = fitted.windows(3).filter_map(|w| (w[0] == w[1] && w[1] == w[2]).then_some(w[0])).collect();
                    assert_eq!(vertices.len(), count + 1);
                    assert_eq!(vertices.first(), vertices.last());
                    if shape == Shape::Rectangle {
                        let (a, b, c) = (vertices[0], vertices[1], vertices[2]);
                        assert!((cross(a, b, c).abs() - a.distance_to(b) * b.distance_to(c)).abs() < 0.01);
                        let aspect = a.distance_to(b).max(b.distance_to(c)) / a.distance_to(b).min(b.distance_to(c));
                        assert!((2.3..=2.8).contains(&aspect));
                    }
                    drawn.reverse();
                }
            }
        }
    }

    #[test]
    fn rounded_rectangles_keep_rotation_and_distinguish_corners_from_ovals() {
        for width in [72., 145.] {
            let mut corners = super::super::rounded(0., 0., width, 72.);
            for (i, (x, y)) in corners.iter_mut().enumerate() {
                *x += 0.5 * (i as f32 * 2.).sin();
                *y += 0.35 * (i as f32 * 4.).cos();
            }
            for angle in [0., 0.33, -0.85] {
                let mut drawn = tilted(&corners, angle);
                for _ in 0..2 {
                    let result = fitted(&drawn, Shape::RoundedRectangle);
                    let slope = (result[8].y - result[0].y).atan2(result[8].x - result[0].x);
                    assert!(((slope - angle) * 2.).sin().abs() < 0.1);
                    assert_eq!(result.first(), result.last());
                    drawn.reverse();
                }
            }
        }
        let sharp = super::super::trace(Shape::Rectangle, (0., 0.), (130., 60.), 0.7);
        fitted(&sharp, Shape::Rectangle);
        let mut repeated = super::super::trace(Shape::RoundedRectangle, (0., 0.), (130., 60.), 0.7);
        repeated.extend_from_within(..);
        assert!(recognize_held(&repeated, 1., 0.6).is_none());
    }

    #[test]
    fn ovals_keep_their_center_and_ellipse_axes_despite_a_slow_section() {
        for (shape, rx, ry) in [(Shape::Ellipse, 65.0, 25.0), (Shape::Circle, 36.0, 34.0)] {
            for angle in [0.34, -1.21] {
                let points: Vec<_> = (0..=45)
                    .map(|i| {
                        let phase = 0.34 + (i as f32 / 45.0).powf(2.2) * (TAU - 0.22);
                        let wobble = (phase * 3.0).sin();
                        ((rx + wobble * 2.0) * phase.cos(), (ry + wobble) * phase.sin())
                    })
                    .collect();
                let mut drawn = tilted(&points, angle);
                drawn.splice(7..7, std::iter::repeat_n(drawn[7], 70));
                let fitted = fitted(&drawn, shape);
                assert_eq!(fitted.first(), fitted.last());
                let (sin, cos) = angle.sin_cos();
                let (mut width, mut height) = (0.0_f32, 0.0_f32);
                for dab in fitted {
                    let (x, y) = (dab.x - 100.0, dab.y - 60.0);
                    width = width.max((x * cos + y * sin).abs());
                    height = height.max((-x * sin + y * cos).abs());
                }
                assert!((width - rx).abs() < 3.0, "major radius {width}");
                assert!((height - ry).abs() < 3.0, "minor radius {height}");
            }
        }
    }

    #[test]
    fn arrows_with_short_barbs_take_priority_over_a_line() {
        let points = [(0.0, 0.0), (19.0, 0.7), (72.0, -1.2), (103.0, 0.0), (93.0, 6.0), (101.0, 0.5), (94.0, -6.0)];
        for angle in [0.0, 0.65, -1.21] {
            let mut drawn = tilted(&points, angle);
            let base = fitted(&drawn, Shape::Arrow);
            assert_eq!(base.first().copied(), Some(Dab { pressure: 0.6, ..drawn[0] }));
            drawn.reverse();
            let reverse = fitted(&drawn, Shape::Arrow);
            assert_eq!(base.first(), reverse.first());
        }
    }

    #[test]
    fn lines_keep_their_endpoints_and_use_screen_size() {
        let drawn = tilted(&[(0.0, 0.0), (20.0, 1.1), (55.0, -1.6), (108.0, 2.1)], 0.62);
        let line = fitted(&drawn, Shape::Line);
        assert_eq!(line, vec![Dab { pressure: 0.6, ..drawn[0] }, Dab { pressure: 0.6, ..drawn[3] }]);
        assert!(recognize_held(&drawn, 0.1, 0.6).is_none());
        assert!(recognize_held(&drawn, 0.2, 0.6).is_some());
    }

    #[test]
    fn handwriting_open_curves_and_overtraced_loops_stay_freehand() {
        let cases: &[(&str, &[(f32, f32)])] = &[
            ("check", &[(0.0, 19.0), (14.0, 36.0), (24.0, 22.0), (56.0, 0.0)]),
            ("shallow arc", &[(0.0, 0.0), (20.0, 9.0), (50.0, 14.0), (80.0, 10.0), (100.0, 0.0)]),
            ("retraced line", &[(0.0, 0.0), (40.0, 0.0), (13.0, 1.0), (60.0, 0.0)]),
            ("one-sided arrowhead", &[(0.0, 0.0), (85.0, 0.0), (68.0, 8.0), (85.0, 1.0), (68.0, 12.0)]),
            ("open square", &[(0.0, 0.0), (52.0, 0.0), (55.0, 52.0), (0.0, 53.0), (0.0, 25.0)]),
            (
                "cursive loop with tail",
                &[
                    (0.0, 8.0),
                    (12.0, -7.0),
                    (24.0, -3.0),
                    (25.0, 8.0),
                    (13.0, 14.0),
                    (1.0, 7.0),
                    (8.0, -6.0),
                    (22.0, -9.0),
                    (30.0, -2.0),
                    (47.0, -13.0),
                ],
            ),
        ];
        for (name, points) in cases {
            assert!(recognize_held(&tilted(points, 0.51), 1.0, 0.6).is_none(), "{name}");
        }
        let small_o: Vec<_> = (0..=32)
            .map(|i| {
                let phase = i as f32 / 32.0 * TAU;
                (8.0 * phase.cos(), 8.0 * phase.sin())
            })
            .collect();
        assert!(recognize_held(&tilted(&small_o, -0.83), 1.0, 0.6).is_none());
        let figure_eight: Vec<_> = (0..=64)
            .map(|i| {
                let phase = i as f32 / 64.0 * TAU;
                (44.0 * phase.cos(), 27.0 * (phase * 2.0).sin())
            })
            .collect();
        assert!(recognize_held(&tilted(&figure_eight, -0.83), 1.0, 0.6).is_none());
        let twice: Vec<_> = (0..=64)
            .map(|i| {
                let phase = i as f32 / 32.0 * TAU;
                (44.0 * phase.cos(), 37.0 * phase.sin())
            })
            .collect();
        assert!(recognize_held(&tilted(&twice, -0.33), 1.0, 0.6).is_none());
    }

    #[test]
    fn a_zoomed_out_fit_keeps_the_whole_outline_within_the_ink_limit() {
        let drawn = tilted(&[(0.0, 0.0), (200_000.0, 0.0), (200_000.0, 80_000.0), (0.0, 80_000.0), (0.0, 0.0)], 0.63);
        let (shape, fitted) = recognize_held(&drawn, 0.0005, 0.6).expect("a large rectangle seen at small zoom");
        assert_eq!(shape, Shape::Rectangle);
        assert!(fitted.len() <= crate::MAX_DABS);
        assert_eq!(fitted.first(), fitted.last());
    }

    #[test]
    fn fits_regular_polygons_and_both_star_paths_in_either_direction() {
        for (shape, sides, step) in [(Shape::Pentagon, 5, 1), (Shape::Hexagon, 6, 1), (Shape::Star, 5, 2), (Shape::Star, 10, 1)] {
            let mut points: Vec<_> = (0..=sides)
                .map(|i| {
                    let a = TAU * (i * step) as f32 / sides as f32;
                    let r = if sides == 10 && i % 2 == 1 { 19. } else { 50. };
                    (r * a.cos() + (i % 3) as f32 * 0.65, r * a.sin())
                })
                .collect();
            for turn in [0.39, -0.75] {
                let dabs = fitted(&tilted(&points, turn), shape);
                assert_eq!(dabs.first(), dabs.last());
                points.reverse();
            }
        }
        let irregular = [(0., -70.), (50., -21.), (18., 36.), (-23., 38.), (-37., -19.), (0., -70.)];
        assert!(recognize_held(&tilted(&irregular, 0.1), 1., 0.6).is_none());
    }

    #[test]
    fn invalid_inputs_do_not_fit() {
        let mut drawn = tilted(&[(0.0, 0.0), (80.0, 0.0)], 0.37);
        for zoom in [0.0, -1.0, f32::INFINITY, f32::NAN] {
            assert!(recognize_held(&drawn, zoom, 0.6).is_none());
        }
        drawn[1].x = f32::NAN;
        assert!(recognize_held(&drawn, 1.0, 0.6).is_none());
        assert!(recognize_held(&drawn[0..1], 1.0, 0.6).is_none());
        assert!(recognize_held(&[], 1.0, 0.6).is_none());
    }

    fn tilted(points: &[(f32, f32)], angle: f32) -> Vec<Dab> {
        let (sin, cos) = angle.sin_cos();
        points.iter().map(|&(x, y)| Dab::new(100.0 + x * cos - y * sin, 60.0 + x * sin + y * cos, 0.4)).collect()
    }

    fn fitted(drawn: &[Dab], want: Shape) -> Vec<Dab> {
        let (shape, fitted) = recognize_held(drawn, 1.0, 0.6).unwrap_or_else(|| panic!("expected {want:?} for {drawn:?}"));
        assert_eq!(shape, want);
        assert!(fitted.iter().all(|d| d.x.is_finite() && d.y.is_finite() && d.pressure == 0.6));
        fitted
    }
}
