//! Explicit shape cleanup for ink that has already been drawn.

use super::{Shape, recognize_held};
use crate::{Dab, Drawing, MAX_DABS, Stroke};

/// Fit a gesture, a multi-stroke arrow or a polygon drawn in up to six pieces.
/// This is an edit in page coordinates: zooming the canvas does not change the result.
/// Replace the topmost selected stroke, keeping unrelated ink in its original order.
/// Returns the new selection index, or leaves the drawing unchanged on failure.
pub fn fit_selection(drawing: &mut Drawing, held: &[usize]) -> Option<usize> {
    if !matches!(held.len(), 1..=6) {
        return None;
    }
    let mut indices = held.to_vec();
    indices.sort_unstable();
    if indices.windows(2).any(|w| w[0] == w[1]) {
        return None;
    }
    let (&top, rest) = indices.split_last()?;
    let template = drawing.strokes.get(top)?;
    let mut pressures = Vec::new();
    for &index in &indices {
        let stroke = &drawing.strokes[index];
        if stroke.locked
            || stroke.group != 0
            || !same_style(template, stroke)
            || !(2..=MAX_DABS).contains(&stroke.dabs.len())
            || stroke.dabs.iter().any(|d| *d != d.sane())
        {
            return None;
        }
        pressures.extend(stroke.dabs.iter().map(|d| d.pressure));
    }
    let middle = pressures.len() / 2;
    let pressure = *pressures.select_nth_unstable_by(middle, f32::total_cmp).1;
    let dabs = if rest.is_empty() { recognize_held(&template.dabs, 1., pressure)?.1 } else { fit_edges(drawing, &indices, pressure)? };
    if (rest.is_empty() && *template.dabs == dabs) || dabs.len() > MAX_DABS || dabs.iter().any(|d| *d != d.sane()) {
        return None;
    }
    let fitted = Stroke { dabs: dabs.into(), ..template.clone() };
    let bounds = fitted.bounds()?;
    drawing.include_bounds(bounds);
    drawing.strokes[top] = fitted;
    for &index in rest.iter().rev() {
        drawing.strokes.remove(index);
    }
    Some(top - rest.len())
}

fn same_style(a: &Stroke, b: &Stroke) -> bool {
    a.tool == b.tool && a.colour == b.colour && a.width == b.width && a.gain == b.gain && a.curve == b.curve && a.opacity == b.opacity
}

/// A shaft with a V drawn over its tip, or two shorter sides meeting
/// that tip. The head can come first and its sides can run either way.
fn arrow(ends: &[Dab], pressure: f32) -> Option<Vec<Dab>> {
    let mut segments = ends.as_chunks::<2>().0.iter().map(|p| (p[0], p[1])).collect::<Vec<_>>();
    segments.sort_by(|(a, b), (c, d)| a.distance_to(*b).total_cmp(&c.distance_to(*d)));
    let [a, b, (start, end)] = segments.as_slice() else { return None };
    let length = start.distance_to(*end);
    let gap = (length * 0.07).clamp(2., 12.);
    for (tail, tip) in [(*start, *end), (*end, *start)] {
        let away = |&(a, b): &(Dab, Dab)| match (a.distance_to(tip) <= gap, b.distance_to(tip) <= gap) {
            (true, false) => Some(b),
            (false, true) => Some(a),
            _ => None,
        };
        let (Some(left), Some(right)) = (away(a), away(b)) else { continue };
        let barbs = [tail, tip, left, tip, right];
        if let Some((Shape::Arrow, dabs)) = recognize_held(&barbs, 1., pressure) {
            return Some(dabs);
        }
    }
    None
}

fn fit_edges(drawing: &Drawing, indices: &[usize], pressure: f32) -> Option<Vec<Dab>> {
    let mut ends = Vec::with_capacity(indices.len() * 2);
    let mut shortest = f32::INFINITY;
    // A single press can trace several sides, for example two L shapes
    // making a box. Require each section to qualify as a straight line.
    for &i in indices {
        let points = &drawing.strokes[i].dabs;
        let size = points.iter().map(|d| d.distance_to(points[0])).fold(0., f32::max);
        let corners = super::held::bends(points, (size * 0.035).max(1.5), 10)?;
        for w in corners.windows(2) {
            let segment = &points[w[0]..=w[1]];
            let (Shape::Line, line) = recognize_held(segment, 1., pressure)? else { return None };
            let (a, b) = (*line.first()?, *line.last()?);
            shortest = shortest.min(a.distance_to(b));
            ends.extend([a, b]);
        }
    }
    let count = ends.len() / 2;
    if !matches!(count, 3..=6 | 10) {
        return None;
    }
    if count == 3
        && let Some(dabs) = arrow(&ends, pressure)
    {
        return Some(dabs);
    }
    // Every endpoint must have exactly one neighbour. Never guess at a branch,
    // or force a connection between two distant marks in a lasso.
    let gap = (shortest * 0.16).clamp(3., 16.);
    let mut mates = Vec::with_capacity(ends.len());
    for (i, &end) in ends.iter().enumerate() {
        let mut near = ends.iter().enumerate().filter(|(j, dab)| *j != i && end.distance_to(**dab) <= gap);
        mates.push(near.next()?.0);
        if near.next().is_some() {
            return None;
        }
    }

    // Walk the cycle in either direction, averaging each pair of meeting tips.
    // The two ends of a stroke are consecutive, so toggling bit 0 crosses it.
    let mut outline = Vec::with_capacity(count + 1);
    let mut at = 0;
    loop {
        let mate = mates[at];
        let (a, b) = (ends[at], ends[mate]);
        outline.push(Dab::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5, pressure));
        at = mate ^ 1;
        if at == 0 {
            break;
        }
    }
    if outline.len() != count {
        return None; // Multiple disjoint loops.
    }
    outline.push(outline[0]);
    let (shape, dabs) = recognize_held(&outline, 1., pressure)?;
    matches!(
        (count, shape),
        (3, Shape::Triangle)
            | (4, Shape::Rectangle | Shape::Square | Shape::Diamond)
            | (5, Shape::Pentagon)
            | (6, Shape::Hexagon)
            | (5 | 10, Shape::Star)
    )
    .then_some(dabs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rgb, Tool, svg};

    fn edge(a: (f32, f32), b: (f32, f32)) -> Stroke {
        let mut stroke = Stroke::with_gain(Tool::Pencil, Rgb(60, 33, 99), 4., 1.5);
        stroke.opacity = 0.75;
        stroke.add(Dab::new(a.0, a.1, 0.6));
        stroke.add(Dab::new(b.0, b.1, 0.6));
        stroke
    }

    #[test]
    fn fit_selection_joins_unordered_reversed_edges_and_keeps_interleaved_ink() {
        let mut drawing = Drawing::new(200., 200.);
        let middle = edge((15., 30.), (135., 31.));
        let last = edge((45., 45.), (55., 110.));
        for stroke in [
            edge((140., 20.), (20., 21.)),
            edge((19., 80.), (139., 81.)),
            middle.clone(),
            edge((141., 83.), (140., 19.)),
            edge((21., 20.), (19., 81.)),
            last.clone(),
        ] {
            assert!(drawing.add(stroke));
        }
        drawing.strokes[0].dabs[0].pressure = 0.1;
        let original = drawing.strokes[0].clone();
        assert_eq!(fit_selection(&mut drawing, &[4, 1, 0, 3]), Some(1));
        assert_eq!(drawing.strokes.len(), 3);
        assert_eq!(drawing.strokes[0], middle);
        assert_eq!(drawing.strokes[2], last);
        let fitted = &drawing.strokes[1];
        assert!(same_style(fitted, &original));
        assert!(fitted.dabs.iter().all(|d| d.pressure == 0.6));
        assert_eq!(fitted.dabs.first(), fitted.dabs.last());
        assert_eq!(recognize_held(&fitted.dabs, 1., 1.).map(|r| r.0), Some(Shape::Rectangle));
        let (saved, flat) = svg::read(&svg::write(&drawing, svg::Flavour::Editable)).expect("editable outline");
        assert_eq!(flat, 0);
        assert_eq!(saved.strokes.len(), 3);
        assert_eq!(saved.strokes[1].dabs.len(), fitted.dabs.len());
    }

    #[test]
    fn fit_selection_recognizes_each_closed_polygon() {
        for (n, shape) in [(3, Shape::Triangle), (4, Shape::Square), (5, Shape::Pentagon), (6, Shape::Hexagon)] {
            let mut drawing = Drawing::new(200., 200.);
            let point = |i: usize| {
                let (s, c) = (std::f32::consts::TAU * i as f32 / n as f32).sin_cos();
                (100. + 70. * c, 100. + 70. * s)
            };
            for i in 0..n {
                let (a, b) = (point(i), point((i + 1) % n));
                assert!(drawing.add(if i % 2 == 0 { edge(a, b) } else { edge(b, a) }));
            }
            assert_eq!(fit_selection(&mut drawing, &(0..n).collect::<Vec<_>>()), Some(0), "{shape:?}");
            assert_eq!(drawing.strokes.len(), 1);
            let dabs = &drawing.strokes[0].dabs;
            assert_eq!(recognize_held(dabs, 1., 1.).map(|r| r.0), Some(shape));
        }
    }

    #[test]
    fn fit_selection_rejects_bad_indices_open_loops_mixed_styles_and_curves_atomically() {
        let (a, b, c) = ((20., 20.), (100., 20.), (100., 100.));
        let mut drawing = Drawing::new(150., 150.);
        for stroke in [edge(a, b), edge(b, c), edge(c, a)] {
            assert!(drawing.add(stroke));
        }
        let unchanged = |mut drawing: Drawing, held: &[usize]| {
            let before = drawing.clone();
            assert_eq!(fit_selection(&mut drawing, held), None);
            assert_eq!(drawing, before);
        };
        for indices in [&[][..], &[0, 2], &[0, 2, 2], &[0, 1, usize::MAX]] {
            unchanged(drawing.clone(), indices);
        }
        let mut open = drawing.clone();
        open.strokes[2].dabs[1].y += 30.;
        unchanged(open, &[0, 1, 2]);
        let mut curved = drawing.clone();
        curved.strokes[1].dabs.insert(1, Dab::new(75., 60., 0.6));
        unchanged(curved, &[0, 1, 2]);
        let mut mixed = drawing.clone();
        mixed.strokes[0].opacity = 0.5;
        unchanged(mixed, &[0, 1, 2]);
        let mut branched = drawing.clone();
        branched.add(edge(a, c));
        unchanged(branched, &[0, 1, 2, 3]);
        for stroke in [edge((200., 20.), (300., 20.)), edge((300., 20.), (280., 90.)), edge((280., 90.), (200., 20.))] {
            drawing.add(stroke);
        }
        unchanged(drawing, &[0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn fit_selection_combines_arrow_heads_in_either_direction_and_preserves_unrelated_strokes() {
        let shaft = edge((121., 50.), (10., 50.));
        let mut head = edge((100., 33.), (101., 68.));
        head.dabs.insert(1, Dab::new(120., 51., 0.8));
        let extra = edge((6., 6.), (136., 6.));
        for strokes in [vec![head, shaft.clone()], vec![edge((100., 33.), (120., 51.)), shaft, edge((120., 50.), (101., 68.))]] {
            let mut d = Drawing::new(160., 90.);
            d.strokes.push(extra.clone());
            d.strokes.extend(strokes);
            let held = (1..d.strokes.len()).rev().collect::<Vec<_>>();
            assert_eq!(fit_selection(&mut d, &held), Some(1));
            assert_eq!(d.strokes[0], extra);
            assert_eq!(d.strokes.len(), 2);
            assert_eq!(recognize_held(&d.strokes[1].dabs, 1., 0.6).map(|v| v.0), Some(Shape::Arrow));
        }
    }

    #[test]
    fn fit_selection_joins_two_opposing_corners_but_rejects_a_one_sided_head() {
        let mut first = edge((15., 20.), (120., 80.));
        first.dabs.insert(1, Dab::new(119., 21., 0.6));
        let mut second = edge((121., 81.), (15., 22.));
        second.dabs.insert(1, Dab::new(15., 80., 0.6));
        let mut d = Drawing::new(150., 100.);
        d.strokes = vec![first, second];
        assert_eq!(fit_selection(&mut d, &[1, 0]), Some(0));
        assert_eq!(recognize_held(&d.strokes[0].dabs, 1., 0.6).map(|v| v.0), Some(Shape::Rectangle));
        d.strokes = vec![edge((0., 0.), (100., 0.)), edge((100., 0.), (80., 16.)), edge((98., 1.), (78., 11.))];
        let before = d.clone();
        assert_eq!(fit_selection(&mut d, &[0, 1, 2]), None);
        assert_eq!(d, before);
    }

    #[test]
    fn fit_selection_straightens_one_rough_stroke_only_once() {
        let mut line = edge((2., 4.), (102., 4.));
        line.dabs.insert(1, Dab::new(52., 5., 0.7));
        let mut drawing = Drawing::new(150., 150.);
        drawing.add(line);
        assert_eq!(fit_selection(&mut drawing, &[0]), Some(0));
        assert_eq!(drawing.strokes[0], edge((2., 4.), (102., 4.)));
        assert_eq!(fit_selection(&mut drawing, &[0]), None);
    }
}
