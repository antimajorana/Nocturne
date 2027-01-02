//! Layout and editing protection for strokes and flat, page-local ink groups.
//! Grouping never combines outlines or changes the paint order.

use crate::{Drawing, pick};
use std::collections::{BTreeMap, BTreeSet};

/// Include an entire group when any member is selected. Keep paint order.
pub fn expand(drawing: &Drawing, indices: &[usize]) -> Vec<usize> {
    let groups = indices.iter().filter_map(|&i| drawing.strokes.get(i)).map(|s| s.group).filter(|&g| g != 0).collect::<BTreeSet<_>>();
    let mut expanded = indices.to_vec();
    if !groups.is_empty() {
        expanded.extend(drawing.strokes.iter().enumerate().filter(|(_, s)| groups.contains(&s.group)).map(|(i, _)| i));
    }
    expanded.sort_unstable();
    expanded.dedup();
    expanded
}

/// Rebase a clipboard selection against the destination, even when it came
/// from the same page. Every duplicate must be independent of its original.
pub fn remap_groups(destination: &Drawing, incoming: &mut Drawing) {
    if !incoming.strokes.iter().any(|s| s.group != 0) {
        return;
    }
    let mut names = free_groups(destination);
    let mut ids = BTreeMap::new();
    for stroke in &mut incoming.strokes {
        if stroke.group != 0 {
            stroke.group = *ids.entry(stroke.group).or_insert_with(|| names.next().unwrap_or_default());
        }
    }
}

fn free_groups(drawing: &Drawing) -> impl Iterator<Item = u32> {
    let taken = drawing.strokes.iter().map(|s| s.group).collect::<BTreeSet<_>>();
    (1..=u32::MAX).filter(move |g| !taken.contains(g))
}

/// Information needed by the contextual menu and command search.
#[derive(Clone, Copy, Debug, Default)]
pub struct Selection {
    pub locked: bool,
    pub grouped: bool,
    units: usize,
    strokes: usize,
    total: usize,
}

impl Selection {
    pub fn new(drawing: &Drawing, selected: &[usize]) -> Self {
        let mut groups = BTreeSet::new();
        let mut info = Self { total: drawing.strokes.len(), ..Self::default() };
        for s in selected.iter().filter_map(|&i| drawing.strokes.get(i)) {
            info.locked |= s.locked;
            info.grouped |= s.group != 0;
            info.strokes += 1;
            if s.group == 0 || groups.insert(s.group) {
                info.units += 1;
            }
        }
        info
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Arrange {
    Lock,
    Unlock,
    Group,
    Ungroup,
    Front,
    Back,
    Left,
    Centre,
    Right,
    Top,
    Middle,
    Bottom,
    SpaceAcross,
    SpaceDown,
    NudgeLeft,
    NudgeRight,
    NudgeUp,
    NudgeDown,
}

impl Arrange {
    pub const COMMANDS: [(Self, &'static str); 18] = [
        (Self::Lock, "lock"),
        (Self::Unlock, "unlock"),
        (Self::Group, "group"),
        (Self::Ungroup, "ungroup"),
        (Self::Front, "front"),
        (Self::Back, "back"),
        (Self::Left, "left"),
        (Self::Centre, "center"),
        (Self::Right, "right"),
        (Self::Top, "top"),
        (Self::Middle, "middle"),
        (Self::Bottom, "bottom"),
        (Self::SpaceAcross, "distribute_x"),
        (Self::SpaceDown, "distribute_y"),
        (Self::NudgeLeft, "nudge_left"),
        (Self::NudgeRight, "nudge_right"),
        (Self::NudgeUp, "nudge_up"),
        (Self::NudgeDown, "nudge_down"),
    ];

    pub fn parse(name: &str) -> Option<Self> {
        Self::COMMANDS.iter().find(|(_, id)| name == *id).map(|&(op, _)| op)
    }

    pub fn available(self, selected: Selection) -> bool {
        if selected.locked {
            return self == Self::Unlock;
        }
        match self {
            Self::Unlock => false,
            Self::Ungroup => selected.grouped,
            Self::Front | Self::Back => selected.strokes > 0 && selected.strokes < selected.total,
            Self::Lock | Self::NudgeLeft | Self::NudgeRight | Self::NudgeUp | Self::NudgeDown => selected.units > 0,
            Self::SpaceAcross | Self::SpaceDown => selected.units >= 3,
            _ => selected.units >= 2,
        }
    }

    /// Keep the same strokes selected after reordering. Every operation checks
    /// the complete edit first and returns false without changing anything on
    /// invalid indices, out-of-bounds readings or a no-op.
    pub fn apply(self, drawing: &mut Drawing, held: &mut Vec<usize>) -> bool {
        use Arrange::*;
        let selected = expand(drawing, held);
        if !self.available(Selection::new(drawing, &selected)) || selected.iter().any(|&i| drawing.strokes.get(i).is_none_or(|s| s.is_empty())) {
            return false;
        }
        let offset = match self {
            Lock | Unlock => {
                for &i in &selected {
                    drawing.strokes[i].locked = self == Lock;
                }
                *held = selected;
                return true;
            }
            Group | Ungroup => {
                let group = if self == Group {
                    let Some(id) = free_groups(drawing).next() else { return false };
                    id
                } else {
                    0
                };
                for &i in &selected {
                    drawing.strokes[i].group = group;
                }
                *held = selected;
                return true;
            }
            Front | Back => return reorder(drawing, held, &selected, self == Front),
            NudgeLeft => (-1., 0.),
            NudgeRight => (1., 0.),
            NudgeUp => (0., -1.),
            NudgeDown => (0., 1.),
            _ => return self.align(drawing, &selected),
        };
        pick::transform(drawing, &selected, |_, d| (d.x + offset.0, d.y + offset.1))
    }

    fn align(self, drawing: &mut Drawing, selected: &[usize]) -> bool {
        use Arrange::*;
        let horizontal = matches!(self, Left | Centre | Right | SpaceAcross);
        let mut spans: Vec<(usize, f32, f32)> = Vec::with_capacity(selected.len());
        let mut groups = BTreeMap::new();
        let mut representatives = vec![0; drawing.strokes.len()];
        let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
        for &i in selected {
            let Some((l, t, r, b)) = drawing.strokes[i].bounds() else { return false };
            let (start, end) = if horizontal { (l, r) } else { (t, b) };
            let group = drawing.strokes[i].group;
            let unit = if group == 0 { spans.len() } else { *groups.entry(group).or_insert(spans.len()) };
            if let Some((rep, left, right)) = spans.get_mut(unit) {
                *left = left.min(start);
                *right = right.max(end);
                representatives[i] = *rep;
            } else {
                spans.push((i, start, end));
                representatives[i] = i;
            }
            low = low.min(start);
            high = high.max(end);
        }
        let mut shifts = vec![0.; drawing.strokes.len()];
        if matches!(self, SpaceAcross | SpaceDown) {
            // Stable ties retain drawing order. The outer centres are anchors.
            let centre = |(_, a, b): (usize, f32, f32)| (a + b) * 0.5;
            spans.sort_by(|&a, &b| centre(a).total_cmp(&centre(b)));
            let last = spans.len() - 1;
            let first = centre(spans[0]);
            let distance = centre(spans[last]) - first;
            for (slot, &span) in spans.iter().enumerate().take(last).skip(1) {
                shifts[span.0] = first + distance * (slot as f32 / last as f32) - centre(span);
            }
        } else {
            for (i, start, end) in spans {
                shifts[i] = match self {
                    Left | Top => low - start,
                    Right | Bottom => high - end,
                    _ => ((low + high) - (start + end)) * 0.5,
                };
            }
        }
        pick::transform(
            drawing,
            selected,
            |i, d| if horizontal { (d.x + shifts[representatives[i]], d.y) } else { (d.x, d.y + shifts[representatives[i]]) },
        )
    }
}

/// Stable partition in a single pass so neither stack changes internally.
fn reorder(drawing: &mut Drawing, held: &mut Vec<usize>, selected: &[usize], front: bool) -> bool {
    let n = drawing.strokes.len();
    let start = if front { n - selected.len() } else { 0 };
    if selected.iter().copied().eq(start..start + selected.len()) {
        return false;
    }
    let mut lifted = Vec::with_capacity(selected.len());
    let mut other = Vec::with_capacity(n);
    let mut indices = selected.iter().copied().peekable();
    for (i, stroke) in std::mem::take(&mut drawing.strokes).into_iter().enumerate() {
        if indices.next_if_eq(&i).is_some() {
            lifted.push(stroke);
        } else {
            other.push(stroke);
        }
    }
    if front {
        other.extend(lifted);
    } else {
        other.splice(..0, lifted);
    }
    drawing.strokes = other;
    held.clear();
    held.extend(start..start + selected.len());
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dab, Rgb, Stroke, Tool};

    fn sheet() -> Drawing {
        let mut drawing = Drawing::new(100., 100.);
        for (x, y, width) in [(12., 22., 4.), (20., 60., 2.), (50., 40., 6.), (100., 0., 8.)] {
            let mut s = Stroke::new(Tool::Pen, Rgb::BLACK, width);
            s.add(Dab::new(x, y, 0.3));
            s.add(Dab::new(x + 6., y + 10., 0.8));
            drawing.strokes.push(s);
        }
        drawing
    }

    #[test]
    fn reorder_retains_internal_order_and_selection_even_after_a_second_move() {
        let mut d = sheet();
        let old = d.strokes.clone();
        let mut held = vec![2, 0, 0];
        assert!(Arrange::Front.apply(&mut d, &mut held));
        assert_eq!(held, [2, 3]);
        assert_eq!(d.strokes, [1, 3, 0, 2].map(|i| old[i].clone()));
        assert!(!Arrange::Front.apply(&mut d, &mut held));
        assert!(Arrange::Back.apply(&mut d, &mut held));
        assert_eq!(held, [0, 1]);
        assert_eq!(d.strokes, [0, 2, 1, 3].map(|i| old[i].clone()));
        assert!(Arrange::NudgeLeft.apply(&mut d, &mut held));
        assert_eq!(d.strokes[0].dabs[0].x, 11.);
        assert_eq!(d.strokes[1].dabs[0].x, 49.);
        assert_eq!(d.strokes[2], old[1]);
    }

    #[test]
    fn aligns_padded_edges_and_centres_without_changing_pressure_or_other_strokes() {
        use Arrange::*;
        for (op, expected) in [(Left, 10.), (Centre, 34.5), (Right, 59.), (Top, 20.), (Middle, 45.5), (Bottom, 71.)] {
            let mut d = sheet();
            let old = d.strokes.clone();
            let mut held = vec![2, 0, 1];
            assert!(op.apply(&mut d, &mut held));
            assert!(!op.apply(&mut d, &mut held));
            for i in held {
                let (l, t, r, b) = d.strokes[i].bounds().expect("bounds");
                let edge = match op {
                    Left => l,
                    Centre => (l + r) / 2.,
                    Right => r,
                    Top => t,
                    Middle => (t + b) / 2.,
                    _ => b,
                };
                assert_eq!(edge, expected);
                assert_eq!(d.strokes[i].dabs[0].pressure, 0.3);
                assert_eq!(d.strokes[i].dabs[1].pressure, 0.8);
                assert_eq!(d.strokes[i].width, old[i].width);
            }
            assert_eq!(d.strokes[3], old[3]);
        }
    }

    #[test]
    fn distribution_anchors_outer_centres_and_preserves_layer_order() {
        let mut d = sheet();
        let mut held = vec![2, 0, 1];
        assert!(Arrange::SpaceAcross.apply(&mut d, &mut held));
        assert!(Arrange::SpaceDown.apply(&mut d, &mut held));
        let points = d.strokes.iter().map(|s| (s.dabs[0].x, s.dabs[0].y)).collect::<Vec<_>>();
        assert_eq!(points, [(12., 22.), (31., 60.), (50., 41.), (100., 0.)]);
        assert!(!Arrange::SpaceAcross.apply(&mut d, &mut vec![0, 1]));
    }

    #[test]
    fn grouped_ink_aligns_and_copies_as_distinct_units_including_clipboard_and_svg() {
        use crate::svg;
        let mut d = sheet();
        let mut held = vec![0, 2];
        assert!(Arrange::Group.apply(&mut d, &mut held));
        assert_eq!(expand(&d, &[2]), [0, 2]);
        assert!(!Arrange::Right.apply(&mut d, &mut held));
        let before = d.strokes[2].dabs[0].x - d.strokes[0].dabs[0].x;
        assert!(Arrange::Right.apply(&mut d, &mut vec![0, 2, 3]));
        assert_eq!(d.strokes[2].dabs[0].x - d.strokes[0].dabs[0].x, before);
        let clipboard = svg::write_selection(&[d.strokes[0].clone(), d.strokes[2].clone()]);
        let (mut pasted, _) = svg::read(&clipboard).expect("clipboard");
        assert_eq!(pasted.strokes[0].group, d.strokes[0].group);
        remap_groups(&d, &mut pasted);
        d.strokes.extend(pasted.strokes);
        assert_eq!(expand(&d, &[5]), [4, 5]);
        assert_eq!(expand(&d, &[2]), [0, 2]);
        assert!(Arrange::Ungroup.apply(&mut d, &mut held));
        assert_eq!(expand(&d, &[2]), [2]);
    }

    #[test]
    fn locked_groups_roundtrip_and_resist_mutations_until_unlocked() {
        use crate::svg;
        let mut d = sheet();
        assert!(Arrange::Group.apply(&mut d, &mut vec![0, 2]));
        assert!(Arrange::Lock.apply(&mut d, &mut vec![2]));
        let xml = svg::write(&d, svg::Flavour::Editable);
        let (mut restored, omitted) = svg::read(&xml).expect("locked ink");
        assert_eq!(omitted, 0);
        assert_eq!(restored.strokes, d.strokes);
        assert!(!svg::write(&d, svg::Flavour::Plain).contains("nc:"));
        assert!(!Arrange::Front.apply(&mut restored, &mut vec![0]));
        assert!(!pick::rotate(&mut restored, &[0, 2], 45));
        assert_eq!(pick::remove(&mut restored, &[0, 2]), 0);
        assert_eq!(restored.erase_at(12., 22., 3.), 0);
        assert!(!restored.erase_pixel_segment((12., 20.), (12., 26.), 2.));
        assert_eq!(restored.strokes, d.strokes);
        assert!(Arrange::Unlock.apply(&mut restored, &mut vec![0]));
        assert!(Arrange::NudgeLeft.apply(&mut restored, &mut vec![2]));
        assert_eq!(restored.strokes[0].dabs[0].x, 11.);
    }

    #[test]
    fn rejects_bad_indices_and_off_sheet_nudges_atomically() {
        let mut d = sheet();
        d.strokes[1].dabs[1].x = 1.0e6;
        let old = d.clone();
        assert!(!Arrange::NudgeRight.apply(&mut d, &mut vec![0, 1]));
        assert!(!Arrange::Back.apply(&mut d, &mut vec![2, 5]));
        assert_eq!(d, old);
        for (op, name) in Arrange::COMMANDS {
            assert_eq!(Arrange::parse(name), Some(op));
        }
    }
}
