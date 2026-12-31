//! The same Pencil shortcuts are available from the system action and the on-screen pencil case.

use super::*;
use egui::Stroke;

impl NocturneApp {
    /// Handles the native Pencil palette action using the same shortcuts as the floating pen.
    pub fn open_pencil_wheel(&mut self, ctx: &Context) -> bool {
        let opened = self.request_pencil_wheel();
        if opened {
            ctx.request_repaint();
        }
        opened
    }

    pub(super) fn request_pencil_wheel(&mut self) -> bool {
        if matches!(self.dialog, Some(Dialog::PencilWheel)) {
            self.dialog = None;
            return true;
        }
        if self.has_canvas_blocking_overlay()
            || self.scratchpad.is_some()
            || self.stylus.has_active_stylus()
            || self.pad.as_ref().is_some_and(crate::inkpad::Pad::gesture_active)
        {
            return false;
        }
        if self.run("ui.pencil_wheel", &Params::new()).is_none() {
            return false;
        }
        self.dialog = Some(Dialog::PencilWheel);
        true
    }

    pub(super) fn pencil_wheel_dialog(&mut self, ctx: &Context) -> bool {
        use ribbon::{Act, Pointer};
        let tokens = self.tokens;
        let entries = [
            (Icon::Pen, crate::tl_id!("ui.pencil_wheel.pen"), Act::InkPen(self.nib), self.pointer == Pointer::Draw, true),
            (Icon::Eraser, crate::tl_id!("ui.eraser"), Act::InkPointer(Pointer::Erase), self.pointer == Pointer::Erase, true),
            (Icon::Lasso, crate::tl_id!("ui.lasso_select"), Act::InkPointer(Pointer::Lasso), self.pointer == Pointer::Lasso, true),
            (Icon::ZoomIn, crate::tl_id!("ui.smart_zoom.action"), Act::SmartZoom, self.smart_zoom.snapshot.is_some(), !self.zoom_locked),
            (Icon::Redo, crate::tl_id!("ui.redo"), Act::Redo, false, self.can_redo()),
            (Icon::Undo, crate::tl_id!("ui.undo"), Act::Undo, false, self.can_undo()),
        ];
        let res = crate::modal::Modal::new("pencil-shortcut-wheel", crate::tl_id!("ui.pencil_wheel.title")).width(354.0).show(ctx, &tokens, |ui| {
            let diameter = ui.available_width().clamp(184.0, 296.0);
            let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), diameter), Sense::hover());
            let center = area.center();
            let radius = diameter * 0.33;
            ui.painter().circle_stroke(center, radius, Stroke::new(1.0, tokens.border_subtle));
            ui.painter().circle_filled(center, 20.0, tokens.panel);
            icons::paint(ui.painter(), egui::Rect::from_center_size(center, vec2(23.0, 23.0)), Icon::Pen, tokens.muted);
            let mut action = None;
            for (index, (icon, label, command, selected, enabled)) in entries.iter().enumerate() {
                // The circuit starts at the top and reads clockwise around the Pencil.
                let offset = [vec2(0.0, -1.0), vec2(0.866, -0.5), vec2(0.866, 0.5), vec2(0.0, 1.0), vec2(-0.866, 0.5), vec2(-0.866, -0.5)][index];
                let seat = center + offset * radius;
                let rect = egui::Rect::from_center_size(seat, vec2(48.0, 48.0));
                let response = ui.interact(rect, ui.id().with(("wheel", index)), if *enabled { Sense::click() } else { Sense::hover() });
                response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, *enabled, *selected, *label));
                let active = *enabled && (*selected || response.is_pointer_button_down_on());
                let fill = if active {
                    tokens.btn_primary_bg
                } else if response.hovered() && *enabled {
                    tokens.panel
                } else {
                    tokens.surface_elevated
                };
                let colour = if *enabled { tokens.text } else { tokens.disabled };
                let border = if response.has_focus() { Stroke::new(2.5, tokens.accent) } else { Stroke::new(1.0, tokens.border_subtle) };
                ui.painter().circle(seat, 23.0, fill, border);
                icons::paint(ui.painter(), rect.shrink(12.0), *icon, if active { tokens.btn_primary_text } else { colour });
                let caption = ui.painter().layout_no_wrap((*label).to_owned(), egui::FontId::proportional(12.0), colour);
                if caption.size().x <= (radius * 1.12).max(56.0) && diameter >= 246.0 {
                    let label_at = egui::pos2(seat.x - caption.size().x * 0.5, rect.bottom() + 3.0);
                    let back = egui::Rect::from_min_size(label_at, caption.size());
                    ui.painter().rect_filled(back.expand(1.0), 3.0, tokens.surface_elevated);
                    ui.painter().galley(label_at, caption, colour);
                }
                if *enabled && response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(*label).clicked() {
                    action = Some(command.clone());
                }
            }
            action
        });
        if let Some(action) = res.inner {
            self.ribbon_act(action);
            return false;
        }
        !res.closed && !res.backdrop_clicked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;
    use nocturne_store::{Settings, ops, testing::TempDir};

    #[test]
    fn native_wheel_action_opens_selectable_eraser_on_an_open_page() {
        let temp = TempDir::new("pencil-shortcuts-wheel");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("privacy");
        let notebook = ops::create_notebook(temp.path(), "Notes", None, &settings).expect("notebook");
        let section = ops::create_node(&notebook, "Ideas", NodeKind::Section, None, &settings).expect("section");
        let page = ops::create_blank_page(&section, None, None, &settings).expect("page");
        let mut app = NocturneApp::new(Session::new(temp.path(), settings).expect("session"));
        app.open_page(&page);
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(1024.0, 768.0))
            .with_accessibility_check(false)
            .build_ui_state(|ui, app: &mut NocturneApp| app.show(ui), app);
        h.run_steps(4);
        let ctx = h.ctx.clone();
        assert!(h.state_mut().open_pencil_wheel(&ctx));
        h.run_steps(4);
        h.query_all_by_label("Eraser").last().expect("wheel eraser").click();
        h.run_steps(4);
        assert_eq!(h.state().pointer, ribbon::Pointer::Erase);
        assert!(h.state().dialog.is_none());
    }
}
