//! Text actions beside the active selection, outside the canvas input layer.
use crate::{ribbon::Act, theme::Tokens, tl_id};
use egui::{Context, Id, Order, Pos2, Rect, vec2};

const BUTTON: f32 = 44.0;
const GAP: f32 = 8.0;
const SIZE: egui::Vec2 = vec2(3.0 * BUTTON + 8.0, BUTTON + 8.0);

fn place(anchor: Rect, view: Rect, occupied: &[Rect]) -> Option<Pos2> {
    let room = view.shrink(4.0);
    if room.width() < SIZE.x || room.height() < SIZE.y || !view.intersects(anchor) {
        return None;
    }
    let center = anchor.center();
    let near = [center.x - SIZE.x * 0.5, anchor.right() + GAP, anchor.left() - SIZE.x - GAP];
    let alongside = occupied.iter().flat_map(|rect| [rect.right() + GAP, rect.left() - SIZE.x - GAP]);
    for x in near.into_iter().chain(alongside) {
        let x = x.clamp(room.left(), room.right() - SIZE.x);
        for y in [anchor.top() - SIZE.y - GAP, anchor.bottom() + GAP] {
            let at = egui::pos2(x, y);
            let pill = Rect::from_min_size(at, SIZE);
            if room.contains_rect(pill) && !occupied.iter().any(|r| r.expand(3.0).intersects(pill)) {
                return Some(at);
            }
        }
    }
    None
}

pub(super) fn show(ctx: &Context, anchor: Rect, view: Rect, occupied: &[Rect], writable: bool, tokens: &Tokens) -> Option<Act> {
    let at = place(anchor, view, occupied)?;
    egui::Area::new(Id::new("folio-text-selection"))
        .order(Order::Foreground)
        .fixed_pos(at)
        .constrain_to(view)
        .movable(false)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(tokens.surface_elevated)
                .stroke((1.0, tokens.border))
                .shadow(tokens.shadow_popup())
                .corner_radius(18)
                .inner_margin(3)
                .show(ui, |ui| {
                    let mut action = None;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let copy = tl_id!("ui.copy");
                        if ui.add_sized(vec2(BUTTON, BUTTON), egui::Button::new(copy).frame(false)).clicked() {
                            action = Some(Act::Clipboard("copy"));
                        }
                        if writable {
                            for (symbol, label, command) in
                                [("B", tl_id!("ui.bold"), Act::Mark("bold")), ("I", tl_id!("ui.italic"), Act::Mark("italic"))]
                            {
                                let glyph = if symbol == "B" { egui::RichText::new(symbol).strong() } else { egui::RichText::new(symbol).italics() };
                                let response = ui.add_sized(vec2(BUTTON, BUTTON), egui::Button::new(glyph.size(17.0)).frame(false));
                                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                                if response.on_hover_text(label).clicked() {
                                    action = Some(command);
                                }
                            }
                        }
                    });
                    action
                })
                .inner
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_actions_can_move_below_a_header_or_out_of_the_dock() {
        let view = Rect::from_min_size(Pos2::ZERO, vec2(420.0, 620.0));
        let selection = Rect::from_min_size(egui::pos2(105.0, 85.0), vec2(2.0, 24.0));
        let header = Rect::from_min_size(egui::pos2(10.0, 12.0), vec2(270.0, 48.0));
        let at = place(selection, view, &[header]).expect("below selection");
        assert!(at.y > selection.bottom());
        let dock = Rect::from_min_size(egui::pos2(4.0, 112.0), vec2(145.0, 440.0));
        let moved = Rect::from_min_size(place(selection, view, &[header, dock]).expect("move beside selection"), SIZE);
        assert!(view.contains_rect(moved));
        assert!(!moved.intersects(dock) && !moved.intersects(header));
        assert!(place(selection.translate(vec2(0.0, -180.0)), view, &[]).is_none());
    }
}
