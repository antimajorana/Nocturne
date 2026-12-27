//! Pencil-case artwork and the default order of tools in the case.

use crate::tablet_chrome::{STUDIO_TARGET, paint_studio_btn_chrome, shown_nib_color};
use crate::theme::{Tokens, mix};
use egui::{Color32, Painter, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};
use nocturne_engine::{DockRoster, DockTool, ToolbarDock};
use nocturne_ink::{Tool, rack::Nib};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Slot {
    Nib(usize),
    Tool(DockTool),
}

/// The case opens on the everyday tools. A customized roster keeps its own ordering.
pub(super) fn slots(roster: DockRoster, rack: &[Nib], history_in_header: bool) -> Vec<Slot> {
    if roster != DockRoster::default() {
        return roster
            .shown()
            .filter(|&tool| !history_in_header || tool != DockTool::History)
            .flat_map(|tool| {
                let nibs = if tool == DockTool::Pens { rack.len() } else { 0 };
                (0..nibs).map(Slot::Nib).chain((tool != DockTool::Pens).then_some(Slot::Tool(tool)))
            })
            .collect();
    }

    let featured: Vec<_> = rack.iter().enumerate().filter(|(_, nib)| nib.tool != Tool::Highlighter).map(|(index, _)| index).take(3).collect();
    let marker = rack.iter().position(|nib| nib.tool == Tool::Highlighter);
    let mut slots: Vec<_> = featured.iter().copied().chain(marker).map(Slot::Nib).collect();
    slots.extend([DockTool::Eraser, DockTool::Write].map(Slot::Tool));
    if !history_in_header {
        slots.push(Slot::Tool(DockTool::History));
    }
    slots.extend((0..rack.len()).filter(|index| !featured.contains(index) && Some(*index) != marker).map(Slot::Nib));
    slots.extend([DockTool::Lasso, DockTool::Select, DockTool::Shapes, DockTool::Picture, DockTool::MathOcr].map(Slot::Tool));
    slots
}

/// Draw the pencil extending from the sleeve. The right dock mirrors the left dock.
pub(super) fn paint_pencil(painter: &Painter, slot: Rect, dock: ToolbarDock, nib: Nib, active: bool, hovered: bool, t: &Tokens) {
    let direction = if dock == ToolbarDock::Right { -1.0 } else { 1.0 };
    let reveal = if active {
        0.0
    } else if hovered {
        4.0
    } else {
        9.0
    };
    let tip_x = slot.center().x + direction * (reveal - 21.0);
    let y = slot.center().y - 2.0;
    let pt = |along: f32, across: f32| pos2(tip_x + direction * along, y + across);
    let painter = painter.with_clip_rect(slot.expand2(vec2(5.0, 0.0)));
    let polygon = |points: &[(f32, f32)], fill: Color32| {
        painter.add(Shape::convex_polygon(points.iter().map(|&(x, y)| pt(x, y)).collect(), fill, Stroke::NONE));
    };
    let line = |from: (f32, f32), to: (f32, f32), stroke: Stroke| painter.line_segment([pt(from.0, from.1), pt(to.0, to.1)], stroke);

    let ink = shown_nib_color(nib.colour, t.surface_elevated);
    let marker = nib.tool == Tool::Highlighter;
    let lacquer = if marker { t.surface_elevated } else { mix(ink, t.strong, 0.14) };
    let highlight = mix(lacquer, t.surface_elevated, 0.32);
    let shaded = mix(lacquer, t.strong, 0.26);
    let wood = mix(t.surface_elevated, t.muted, 0.34);
    let y_edge = if marker { 8.0 } else { 9.0 };
    let collar = 17.0;
    let cap = 58.0;
    polygon(&[(collar, -y_edge), (cap, -y_edge), (cap, y_edge), (collar, y_edge)], lacquer);
    polygon(&[(collar, -y_edge), (cap, -y_edge), (cap, -y_edge / 2.0), (collar, -y_edge / 2.0)], highlight);
    polygon(&[(collar, y_edge / 2.0), (cap, y_edge / 2.0), (cap, y_edge), (collar, y_edge)], shaded);
    let profile = Stroke::new(0.9, t.border);
    line((collar, -y_edge), (cap, -y_edge), profile);
    line((collar, y_edge), (cap, y_edge), profile);
    if marker {
        polygon(&[(1.0, -4.5), (9.0, -7.0), (collar, -y_edge), (collar, y_edge), (9.0, 6.0), (1.0, 2.0)], ink);
    } else {
        polygon(&[(0.0, 0.0), (collar, -y_edge), (collar, y_edge)], wood);
        polygon(&[(0.0, 0.0), (7.0, -3.7), (7.0, 3.7)], ink);
        line((0.0, 0.0), (collar, -y_edge), profile);
        line((0.0, 0.0), (collar, y_edge), profile);
    }
    line((collar, -y_edge), (collar, y_edge), profile);
    line((22.0, -y_edge), (22.0, y_edge), Stroke::new(2.5, if marker { ink } else { highlight }));
    line((25.0, -y_edge), (25.0, y_edge), Stroke::new(0.8, shaded));
    if active || marker {
        line((18.0, 15.0), (29.0, 15.0), Stroke::new(if active { 2.5 } else { 1.5 }, if active { t.accent } else { ink }));
    }
}

/// The serif T marks the writing tool without relying on glyph availability.
pub(super) fn type_button(ui: &mut Ui, active: bool, label: &str, t: &Tokens) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(STUDIO_TARGET, STUDIO_TARGET), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, label));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    paint_studio_btn_chrome(ui, rect, &response, active, true, t);
    let c = rect.center();
    let stroke = Stroke::new(1.7, t.text);
    for (from, to) in
        [((-8.0, -7.0), (8.0, -7.0)), ((0.0, -7.0), (0.0, 8.0)), ((-3.5, 8.0), (3.5, 8.0)), ((-8.0, -7.0), (-8.0, -3.5)), ((8.0, -7.0), (8.0, -3.5))]
    {
        ui.painter().line_segment([c + vec2(from.0, from.1), c + vec2(to.0, to.1)], stroke);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folio_places_featured_tools_first_and_preserves_every_rack_slot() {
        let rack = nocturne_ink::rack::fresh();
        let sequence = slots(DockRoster::default(), &rack, true);
        assert_eq!(
            &sequence[..6],
            &[Slot::Nib(0), Slot::Nib(1), Slot::Nib(2), Slot::Nib(5), Slot::Tool(DockTool::Eraser), Slot::Tool(DockTool::Write)]
        );
        assert!(!sequence.contains(&Slot::Tool(DockTool::History)));
        for index in 0..rack.len() {
            assert_eq!(sequence.iter().filter(|&&slot| slot == Slot::Nib(index)).count(), 1);
        }
        let mut customized = DockRoster::default();
        customized.set_shown(DockTool::Eraser, false);
        let sequence = slots(customized, &rack, false);
        assert_eq!(sequence.first(), Some(&Slot::Tool(DockTool::History)));
        assert!(!sequence.contains(&Slot::Tool(DockTool::Eraser)));
    }
}
