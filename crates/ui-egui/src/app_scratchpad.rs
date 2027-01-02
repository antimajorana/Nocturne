use super::*;
use crate::inkpad::Pad;
use crate::ribbon::Pointer;

// iOS keeps drafts inside the private application container. Reserve them
// within this process so a suspended window never holds a filesystem lock.
// The browser's in-memory notebook has no host filesystem locks either.
#[cfg(any(test, target_os = "ios", target_arch = "wasm32"))]
mod private_draft {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static OPEN: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

    pub(super) struct Lock(PathBuf);

    impl Lock {
        pub(super) fn acquire(path: &Path) -> std::io::Result<Self> {
            let mut open = OPEN.lock().map_err(|_| std::io::Error::other("scratchpad registry unavailable"))?;
            if !open.insert(path.to_path_buf()) {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
            Ok(Self(path.to_path_buf()))
        }
    }

    impl Drop for Lock {
        fn drop(&mut self) {
            if let Ok(mut open) = OPEN.lock() {
                open.remove(&self.0);
            }
        }
    }

    #[test]
    fn suspended_scratchpad_reserves_only_its_own_draft_until_the_window_closes() {
        let temp = nocturne_store::testing::TempDir::new("private-draft");
        let path = temp.path().join("draft.svg");
        let first = Lock::acquire(&path).expect("first window");
        assert!(Lock::acquire(&path).is_err());
        let _other = Lock::acquire(&temp.path().join("other.svg")).expect("another notebook");
        drop(first);
        assert!(Lock::acquire(&path).is_ok());
        assert_eq!(std::fs::read_dir(temp.path()).expect("read folder").count(), 0);
    }
}

#[cfg(any(target_os = "ios", target_arch = "wasm32"))]
use private_draft::Lock as DraftLock;
#[cfg(not(any(target_os = "ios", target_arch = "wasm32")))]
type DraftLock = std::fs::File;

pub(super) struct Scratchpad {
    pub(super) pad: Pad,
    _draft_lock: Option<DraftLock>,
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

impl Drop for Scratchpad {
    fn drop(&mut self) {
        // Even when a window is torn down without going through the close
        // dialog, join the writer and flush edits made while it was busy
        // before the next window can recover the draft.
        if !self.pad.file.as_os_str().is_empty()
            && self.pad.has_unsaved_changes()
            && let Err(error) = self.pad.save()
        {
            log::warn!("Could not flush a scratchpad draft on window teardown: {error}");
        }
    }
}

fn open_draft(file: PathBuf) -> std::io::Result<(Pad, Option<DraftLock>)> {
    #[cfg(any(target_os = "ios", target_arch = "wasm32"))]
    let lock = DraftLock::acquire(&file)?;
    // The SVG is atomically replaced on every save. Lock a stable sidecar
    // instead, so another window cannot recover and then discard a stale copy.
    // The OS releases this lock on process exit, including a forced shutdown.
    #[cfg(not(any(target_os = "ios", target_arch = "wasm32")))]
    let lock = {
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let path = file.with_extension("lock");
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true);
        let lock = match options.clone().create_new(true).open(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if !std::fs::symlink_metadata(&path)?.is_file() {
                    return Err(std::io::Error::other("invalid scratchpad lock file"));
                }
                options.open(&path)?
            }
            other => other?,
        };
        lock.try_lock().map_err(std::io::Error::other)?;
        lock
    };
    Ok((Pad::scratchpad(file)?, Some(lock)))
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

    fn open_scratchpad_ink(&mut self) -> Option<(Pad, Option<DraftLock>)> {
        if self.session_only_storage {
            return Some((Pad::temporary(), None));
        }
        let file = self.scratchpad_file(&self.editor.as_ref()?.dir);
        match open_draft(file) {
            Ok(draft) => Some(draft),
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
        let Some((pad, draft_lock)) = self.open_scratchpad_ink() else { return };
        let bounds = pad.bounds();
        let was_source = self.show_source;
        self.set_show_source(false);
        self.scratchpad = Some(Scratchpad {
            pad,
            _draft_lock: draft_lock,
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
                self.finish_scratchpad(false);
            }
            ctx.request_repaint();
        }
    }

    fn finish_scratchpad(&mut self, saved_as_page: bool) -> bool {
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
                if !saved_as_page {
                    // A failed discard must not drop the only in-memory copy.
                    // Keep the draft and its lock until the user can retry.
                    scratchpad.confirming_discard = false;
                    scratchpad.close_after_discard = false;
                    self.scratchpad = Some(scratchpad);
                    return false;
                }
                cleared = false;
            }
            // This draft has been retired deliberately. Drop must not
            // recreate it even if the last background checkpoint failed.
            scratchpad.pad.file.clear();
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
        let cleared = self.finish_scratchpad(true);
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
            if self.finish_scratchpad(false) && close {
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nocturne_ink::{Dab, Drawing, Stroke};
    use nocturne_store::{Settings, testing::TempDir};

    #[test]
    fn scratchpad_keeps_unsaved_ink_on_failed_discard_and_gives_the_next_window_the_last_write() {
        let temp = TempDir::new("scratchpad-two-windows");
        let settings = Settings::at(temp.path().join("settings.toml"));
        settings.set("privacy_welcome_seen", "true").expect("settings");
        let root = temp.path().join("notebooks");
        let mut session = Session::new(&root, settings.clone()).expect("session");
        let page = nocturne_engine::sample::create_sample(&mut session, None).expect("sample").md_page;
        let ctx = Context::default();
        let mut first = NocturneApp::new(session);
        first.open_path(&page.to_string_lossy());
        first.toggle_scratchpad(&ctx);
        let draft = first.scratchpad_file(&page);
        let mut stroke = Stroke::default();
        stroke.dabs.push(Dab::new(1.0, 2.0, 0.6));
        stroke.dabs.push(Dab::new(9.0, 7.0, 0.4));
        let drawing = Drawing { width: 20.0, height: 20.0, strokes: vec![stroke], ..Default::default() };
        assert!(first.scratchpad.as_mut().expect("draft").pad.paste_strokes(drawing.clone(), (25.0, 25.0)));
        first.checkpoint_scratchpad(None);
        let saved = temp.path().join("first.svg");
        std::fs::rename(&draft, &saved).expect("keep first draft");
        std::fs::create_dir(&draft).expect("block draft deletion");
        assert!(first.scratchpad.as_mut().expect("draft").pad.paste_strokes(drawing.clone(), (60.0, 60.0)));
        first.save_now();
        assert!(first.update_blocked(), "a failed draft save must never permit an update restart");
        assert!(!first.finish_scratchpad(false));
        assert_eq!(first.scratchpad.as_ref().expect("still editing").pad.strokes(), 2);
        std::fs::remove_dir(&draft).expect("unblock draft");
        std::fs::rename(saved, &draft).expect("restore first draft");

        first.save_now();
        assert!(!first.update_blocked(), "a successful retry releases the restart guard");
        let mut second = NocturneApp::new(Session::new(&root, settings).expect("second window"));
        second.open_path(&page.to_string_lossy());
        second.toggle_scratchpad(&ctx);
        assert!(!second.scratchpad_active(), "a second window cannot replace the older on-disk copy");
        first.checkpoint_scratchpad(Some(&ctx));
        assert!(first.scratchpad.as_mut().expect("draft").pad.paste_strokes(drawing, (90.0, 90.0)));
        drop(first);
        second.toggle_scratchpad(&ctx);
        assert_eq!(second.scratchpad.as_ref().expect("recovered scratchpad").pad.strokes(), 3);
        assert!(second.finish_scratchpad(false));
        assert!(!draft.exists());
    }
}
