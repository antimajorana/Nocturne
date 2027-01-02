//! Compact, context-sensitive layout controls for a held selection.
use super::{Act, Rect, Stroke, TARGET, Tokens, Ui, button, selection_popup, tl_id, vec2};
use crate::inkpad::Pad;
use nocturne_ink::arrange::Arrange::{self, *};

pub(crate) fn arrange_label(op: Arrange) -> &'static str {
    match op {
        Group => tl_id!("ui.ink_group"),
        Ungroup => tl_id!("ui.ink_ungroup"),
        Lock => tl_id!("ui.ink_lock"),
        Unlock => tl_id!("ui.ink_unlock"),
        Front => tl_id!("ui.ink_front"),
        Back => tl_id!("ui.ink_back"),
        Left => tl_id!("ui.ink_left"),
        Centre => tl_id!("ui.ink_center"),
        Right => tl_id!("ui.ink_right"),
        Top => tl_id!("ui.ink_top"),
        Middle => tl_id!("ui.ink_middle"),
        Bottom => tl_id!("ui.ink_bottom"),
        SpaceAcross => tl_id!("ui.ink_across"),
        SpaceDown => tl_id!("ui.ink_down"),
        NudgeLeft => tl_id!("ui.move_left"),
        NudgeRight => tl_id!("ui.move_right"),
        NudgeUp => tl_id!("ui.move_up"),
        NudgeDown => tl_id!("ui.move_down"),
    }
}

fn align_glyph(p: &egui::Painter, rect: Rect, op: Arrange, t: &Tokens) {
    let vertical = matches!(op, Top | Middle | Bottom);
    let at = |x, y| rect.center() + if vertical { vec2(y, x) } else { vec2(x, y) };
    let axis = match op {
        Left | Top => -8.,
        Right | Bottom => 8.,
        _ => 0.,
    };
    p.line_segment([at(axis, -10.), at(axis, 10.)], Stroke::new(1.6, t.accent));
    for (offset, width) in [(-4., 16.), (4., 10.)] {
        let x = axis * (1. - width / 16.);
        p.line_segment([at(x - width / 2., offset), at(x + width / 2., offset)], Stroke::new(4., t.text));
    }
}

pub(super) fn menu(ui: &mut Ui, pad: &Pad, anchor: Rect, view: Rect, t: &Tokens, acts: &mut Vec<Act>) {
    let resp = button(ui, tl_id!("ui.ink_arrange"), |p, rect| {
        let corner = rect.shrink(4.);
        for offset in [-3., 3.] {
            p.rect(corner.translate(vec2(offset, offset)), 2., t.surface_elevated, (1.7, t.text), egui::StrokeKind::Middle);
        }
    });
    let selected = pad.selection();
    selection_popup(&resp, anchor, view, t).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        crate::ribbon::mark_popup_open(ui.ctx());
        let screen = ui.ctx().content_rect().size();
        let width = (screen.x - 40.).clamp(150., 264.);
        ui.set_width(width);
        ui.spacing_mut().interact_size.y = TARGET;
        egui::ScrollArea::vertical().max_height((screen.y - 36.).max(TARGET)).show(ui, |ui| {
            let text_button = |ui: &mut Ui, op, acts: &mut Vec<Act>| {
                if ui.add_sized(vec2(width, TARGET), egui::Button::new(arrange_label(op)).corner_radius(12)).clicked() {
                    acts.push(Act::InkArrangeSelection(op));
                    ui.close();
                }
            };
            for op in [Group, Ungroup, Lock, Front, Back] {
                if op.available(selected) {
                    text_button(ui, op, acts);
                }
            }
            if Left.available(selected) {
                ui.label(tl_id!("ui.alignment"));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = if width >= TARGET * 6. { 0. } else { (width / 3. - TARGET).max(0.) };
                    for op in [Left, Centre, Right, Top, Middle, Bottom] {
                        if button(ui, arrange_label(op), |p, rect| align_glyph(p, rect, op, t)).clicked() {
                            acts.push(Act::InkArrangeSelection(op));
                            ui.close();
                        }
                    }
                });
            }
            if SpaceAcross.available(selected) {
                text_button(ui, SpaceAcross, acts);
                text_button(ui, SpaceDown, acts);
            }
            ui.label(tl_id!("ui.ink_nudge"));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = (width / 4. - TARGET).max(0.);
                for (op, dir) in [(NudgeLeft, vec2(-1., 0.)), (NudgeUp, vec2(0., -1.)), (NudgeDown, vec2(0., 1.)), (NudgeRight, vec2(1., 0.))] {
                    if button(ui, arrange_label(op), |p, rect| p.arrow(rect.center() - dir * 8., dir * 16., Stroke::new(1.8, t.text))).clicked() {
                        // Allow repeated taps in either direction without reopening.
                        acts.push(Act::InkArrangeSelection(op));
                    }
                }
            });
        });
    });
}
