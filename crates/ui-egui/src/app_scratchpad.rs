use super::*;
use crate::inkpad::Pad;
use crate::ribbon::Pointer;

pub(super) struct Scratchpad {
    pub(super) pad: Pad,
    parent: PathBuf,
    pub(super) confirming_discard: bool,
    pub(super) finger_drawing: bool,
    close_after_discard: bool,
    retry_after: Option<Instant>,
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

    /// Never offer private ink from an external notebook over whichever
    /// local page happens to be remembered on the next launch. An external
    /// copy of a library notebook can carry the very same notebook ID.
    pub(super) fn scratchpad_file(&self, page: &Path) -> PathBuf {
        let book = self.session.tree().iter().filter(|b| page.starts_with(&b.path)).max_by_key(|b| b.path.components().count());
        let identity = match book {
            Some(book) if book.path.parent() == Some(self.session.root()) && !book.info.id.is_empty() => book.info.id.as_bytes(),
            Some(book) => book.path.as_os_str().as_encoded_bytes(),
            None => page.as_os_str().as_encoded_bytes(),
        };
        let key = nocturne_engine::sync::sha256_bytes(identity);
        self.recovery.draft_path(&self.session.settings).with_extension(format!("{key}.svg"))
    }

    fn open_scratchpad_ink(&mut self) -> Option<Pad> {
        if self.session_only_storage {
            return Some(Pad::temporary());
        }
        let file = self.scratchpad_file(&self.editor.as_ref()?.dir);
        match Pad::scratchpad(file) {
            Ok(pad) => Some(pad),
            Err(error) => {
                log::warn!("Could not restore a scratchpad draft: {error}");
                self.complain(crate::tl_id!("ui.scratchpad_draft_unreadable"));
                self.studio_notice = Some((self.status.clone(), Instant::now()));
                None
            }
        }
    }

    /// Checkpoint finished gestures without blocking drawing on a previous
    /// writer. The first stroke commits immediately, just like ordinary ink.
    /// On suspend or close, join the writer and flush any later changes.
    pub(super) fn checkpoint_scratchpad(&mut self, frame: Option<&Context>) {
        let Some(scratchpad) = self.scratchpad.as_mut() else { return };
        let pad = &mut scratchpad.pad;
        if pad.file.as_os_str().is_empty() || !pad.has_unsaved_changes() {
            return;
        }
        let result = if let Some(ctx) = frame {
            if let Some(wait) = scratchpad.retry_after.and_then(|time| time.checked_duration_since(Instant::now())) {
                ctx.request_repaint_after(wait);
                return;
            }
            if let Some(Err(error)) = pad.finish_save(false) {
                Some(Err(error))
            } else if pad.gesture_active() || !pad.has_unsaved_changes() || pad.save_pending() {
                None
            } else {
                pad.save_in_background(ctx)
            }
        } else {
            Some(pad.save())
        };
        // The worker requests a frame just before its thread exits. If that
        // frame wins the race, poll once more to pick up any newer strokes.
        if pad.save_pending()
            && let Some(ctx) = frame
        {
            ctx.request_repaint_after(Duration::from_millis(35));
        }
        if let Some(Err(error)) = result {
            scratchpad.retry_after = Some(Instant::now() + Duration::from_secs(5));
            if let Some(ctx) = frame {
                ctx.request_repaint_after(Duration::from_secs(5));
            }
            self.complain(&crate::i18n::format_message_id("ui.scratchpad_draft_failed", &[("error", &error.to_string())]));
        }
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
        let Some(pad) = self.open_scratchpad_ink() else { return };
        let bounds = pad.bounds();
        let was_source = self.show_source;
        self.set_show_source(false);
        self.scratchpad = Some(Scratchpad {
            pad,
            retry_after: None,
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
        if let Some([left, top, right, bottom]) = bounds {
            self.pending_fit_bounds = Some(egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom)));
            self.say(crate::tl_id!("ui.scratchpad_recovered"));
        } else {
            self.say(crate::tl_id!("ui.scratchpad"));
        }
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

    fn finish_scratchpad(&mut self) -> bool {
        let mut cleared = true;
        if let Some(mut scratchpad) = self.scratchpad.take() {
            // A late background writer must never resurrect a discarded draft.
            let _ = scratchpad.pad.finish_save(true);
            let file = &scratchpad.pad.file;
            if !file.as_os_str().is_empty()
                && let Err(error) = nocturne_store::page::remove_ink_file(file)
            {
                self.complain(&crate::i18n::format_message_id("ui.scratchpad_draft_failed", &[("error", &error.to_string())]));
                self.studio_notice = Some((self.status.clone(), Instant::now()));
                cleared = false;
            }
            self.scratchpad_draft_exists = !cleared;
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
        cleared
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
        let cleared = self.finish_scratchpad();
        self.show_source = false;
        self.expand_to(&page);
        self.open_page(&page);
        if cleared {
            self.say(crate::tl_id!("ui.scratchpad_saved"));
        }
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
                    ui.strong(if self.scratchpad_draft_exists { crate::tl_id!("ui.scratchpad_recovered") } else { crate::tl_id!("ui.scratchpad") });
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
        self.checkpoint_scratchpad(Some(&ctx));
        if save {
            self.save_scratchpad(&ctx);
        } else if discard {
            self.discard_scratchpad(&ctx);
        }
        if self.save_for_close(&ctx)
            && let Some(scratchpad) = self.scratchpad.as_mut().filter(|scratchpad| scratchpad.pad.strokes() > 0 || scratchpad.pad.gesture_active())
        {
            scratchpad.close_after_discard = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.discard_scratchpad(&ctx);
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
            if self.finish_scratchpad() && close {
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
