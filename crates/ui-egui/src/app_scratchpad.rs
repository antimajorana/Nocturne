use super::*;
use crate::inkpad::Pad;
use crate::ribbon::Pointer;

pub(super) struct Scratchpad {
    pub(super) pad: Pad,
    parent: PathBuf,
    pub(super) confirming_discard: bool,
    pub(super) finger_drawing: bool,
    close_after_discard: bool,
    was_source: bool,
    previous_pointer: Pointer,
    previous_pan: egui::Vec2,
    previous_zoom: u32,
    previous_scroll_y: f32,
    previous_fit_width: bool,
    previous_fit_bounds: Option<egui::Rect>,
}

impl NocturneApp {
    pub fn scratchpad_active(&self) -> bool {
        self.scratchpad.is_some()
    }

    pub fn toggle_scratchpad(&mut self, ctx: &Context) {
        if self.scratchpad.is_some() {
            self.discard_scratchpad(ctx);
            return;
        }
        let Some(parent) = self.editor.as_ref().and_then(|ed| ed.dir.parent()).map(Path::to_path_buf) else { return };
        self.save_now();
        if self.is_dirty() {
            return;
        }
        let was_source = self.show_source;
        self.set_show_source(false);
        self.scratchpad = Some(Scratchpad {
            pad: Pad::temporary(),
            parent,
            confirming_discard: false,
            finger_drawing: self.session.finger_drawing(),
            close_after_discard: false,
            was_source,
            previous_pointer: self.pointer,
            previous_pan: self.canvas_pan,
            previous_zoom: self.zoom_percent,
            previous_scroll_y: self.pending_scroll_offset_y.unwrap_or(self.page_scroll_y),
            previous_fit_width: std::mem::take(&mut self.fit_page_width),
            previous_fit_bounds: self.pending_fit_bounds.take(),
        });
        self.pointer = Pointer::Draw;
        self.space_tool = false;
        self.collect_pending = false;
        self.tool_settings_open = false;
        self.finger_pan = FingerPanState::Idle;
        self.finger_handle_drag = None;
        self.keyboard_paste = None;
        self.pencil_pill_rect = None;
        self.header_pill_rect = None;
        self.page_scroll_strip = None;
        self.say(crate::tl_id!("ui.scratchpad"));
        ctx.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
        ctx.request_repaint();
    }

    pub fn discard_scratchpad(&mut self, ctx: &Context) {
        if let Some(scratchpad) = self.scratchpad.as_mut() {
            if scratchpad.pad.strokes() > 0 || scratchpad.pad.gesture_active() {
                scratchpad.confirming_discard = true;
            } else {
                self.finish_scratchpad();
            }
            ctx.request_repaint();
        }
    }

    fn finish_scratchpad(&mut self) {
        if let Some(scratchpad) = self.scratchpad.take() {
            self.pointer = scratchpad.previous_pointer;
            self.canvas_pan = scratchpad.previous_pan;
            self.set_zoom_percent(scratchpad.previous_zoom);
            self.pending_scroll_offset_y = Some(scratchpad.previous_scroll_y);
            self.fit_page_width = scratchpad.previous_fit_width;
            self.pending_fit_bounds = scratchpad.previous_fit_bounds;
            self.pending_external_scroll_y = 0.0;
            self.canvas_drag = None;
            self.set_show_source(scratchpad.was_source);
        }
    }

    pub fn save_scratchpad(&mut self, ctx: &Context) {
        let Some(scratchpad) = self.scratchpad.as_ref().filter(|scratchpad| scratchpad.pad.strokes() > 0 && !scratchpad.pad.gesture_active()) else {
            return;
        };
        let parent = path_str(&scratchpad.parent);
        let title = crate::tl_id!("ui.scratchpad");
        let Some(Output::Path(page)) = self.run("node.create", &params(&[("parent", &parent), ("kind", "page"), ("title", title)])) else {
            return;
        };
        let Some(scratchpad) = self.scratchpad.as_ref() else { return };
        if let Err(error) = write_scratchpad_page(&scratchpad.pad, &page) {
            if let Err(cleanup) = nocturne_store::ops::remove_tree(&page) {
                log::warn!("could not clean up incomplete scratchpad page {page:?}: {cleanup}");
            }
            self.session.refresh();
            self.complain(&crate::i18n::format_message_id("ui.scratchpad_save_failed", &[("error", &error)]));
            return;
        }
        self.finish_scratchpad();
        self.show_source = false;
        self.expand_to(&page);
        self.open_page(&page);
        self.say(crate::tl_id!("ui.scratchpad_saved"));
        ctx.request_repaint();
    }

    /// The note is displayed using the ordinary page renderer. Only the scratchpad tools
    /// and temporary ink layer receive input while it is active.
    pub(super) fn scratchpad_workspace(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let Some(scratchpad) = self.scratchpad.as_ref() else { return };
        let confirm = scratchpad.confirming_discard;
        let can_save = scratchpad.pad.strokes() > 0 && !scratchpad.pad.gesture_active();
        let (can_undo, can_redo) = (scratchpad.pad.can_undo(), scratchpad.pad.can_redo());
        let mut finger_drawing = scratchpad.finger_drawing;
        let (mut save, mut discard) = (false, false);
        let (mut undo, mut redo) = (false, false);
        let touch = self.touch_controls(&ctx);
        let height = if touch { 44.0 } else { ui.spacing().interact_size.y };
        let tokens = self.tokens;
        egui::Panel::top("scratchpad-tools").show(ui, |ui| {
            ui.add_enabled_ui(!confirm && self.dialog.is_none(), |ui| {
                ui.spacing_mut().interact_size.y = height;
                ui.horizontal_wrapped(|ui| {
                    ui.strong(crate::tl_id!("ui.scratchpad"));
                    ui.selectable_value(&mut self.pointer, Pointer::Draw, crate::tl_id!("ui.pen"));
                    ui.selectable_value(&mut self.pointer, Pointer::Erase, crate::tl_id!("ui.eraser"));
                    ui.selectable_value(&mut self.pointer, Pointer::Pan, crate::tl_id!("ui.panning_hand_2").replace('\n', " "));
                    undo = ui.add_enabled(can_undo, egui::Button::new(crate::tl_id!("ui.undo"))).clicked();
                    redo = ui.add_enabled(can_redo, egui::Button::new(crate::tl_id!("ui.redo"))).clicked();
                    if touch {
                        ui.checkbox(&mut finger_drawing, crate::tl_id!("ui.draw_with_finger"));
                    }
                    discard = crate::modal::secondary_button(ui, crate::tl_id!("ui.scratchpad_discard"), &tokens).clicked();
                    save = crate::modal::primary_button_enabled(ui, crate::tl_id!("ui.scratchpad_save"), can_save, &tokens).clicked();
                });
            });
            if self.status_is_error {
                ui.colored_label(tokens.warn, &self.status);
            }
        });
        if !confirm && self.dialog.is_none() {
            discard |= ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
            save |= ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::S));
            redo |= ctx
                .input_mut(|input| input.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || input.consume_key(Modifiers::COMMAND, Key::Y));
            undo |= ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Z));
        }
        if let Some(scratchpad) = self.scratchpad.as_mut() {
            scratchpad.finger_drawing = finger_drawing;
            if undo {
                scratchpad.pad.undo();
            }
            if redo {
                scratchpad.pad.redo();
            }
        }
        self.central(ui);
        if save {
            self.save_scratchpad(&ctx);
        } else if discard {
            self.discard_scratchpad(&ctx);
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            self.save_now();
            if let Some(scratchpad) = self.scratchpad.as_mut().filter(|scratchpad| scratchpad.pad.strokes() > 0 || scratchpad.pad.gesture_active()) {
                scratchpad.close_after_discard = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.discard_scratchpad(&ctx);
            }
        }
        self.confirm_scratchpad_discard(&ctx);
    }

    fn confirm_scratchpad_discard(&mut self, ctx: &Context) {
        let Some(scratchpad) = self.scratchpad.as_mut().filter(|scratchpad| scratchpad.confirming_discard) else { return };
        let (mut discard, mut cancel) = (false, false);
        let tokens = self.tokens;
        let result = crate::modal::Modal::new("discard-scratchpad", crate::tl_id!("ui.scratchpad")).show_with_footer(
            ctx,
            &tokens,
            |ui| {
                ui.label(crate::tl_id!("ui.scratchpad_close_confirm"));
            },
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    cancel = crate::modal::secondary_button(ui, crate::tl_id!("ui.cancel"), &tokens).clicked();
                    discard = crate::modal::primary_button(ui, crate::tl_id!("ui.scratchpad_discard"), &tokens).clicked();
                });
            },
        );
        if discard {
            let close = scratchpad.close_after_discard;
            self.finish_scratchpad();
            if close {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else if cancel || result.closed {
            scratchpad.confirming_discard = false;
            scratchpad.close_after_discard = false;
        }
    }
}

fn write_scratchpad_page(pad: &Pad, page: &Path) -> Result<(), String> {
    let created = nocturne_store::page::load_page(page).map_err(|error| error.to_string())?;
    let (mut blocks, _) = nocturne_formats::boxes::read(created.format, &created.body);
    blocks.push(nocturne_formats::Block::Image { alt: "Ink".into(), src: crate::inkpad::FILE.into(), width: None, height: None });
    let body = nocturne_formats::boxes::write(created.format, &blocks, None);
    pad.write_scratchpad_to_page(page).map_err(|error| error.to_string())?;
    nocturne_store::page::save_body(page, &body).map_err(|error| error.to_string())?;
    Ok(())
}
