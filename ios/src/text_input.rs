//! Native iPadOS / iOS `UITextInput`, `UIKeyInput`, and Scribble responder bridge.
//!
//! Splits platform-neutral text window modeling, newline splitting, caret sanitization,
//! and Scribble target-rect gating from the `#[cfg(target_os = "ios")]` UIKit classes so
//! core invariants compile and run in `cargo test -p nocturne-ios` on all hosts.

#[cfg(any(test, target_os = "ios"))]
mod changes;
pub mod geometry;
mod private;

use nocturne_ui_egui::app::platform_text::PlatformTextTarget;
use nocturne_ui_egui::{NocturneApp, PlatformEditAction};
use std::cmp::Ordering;
use std::collections::{BTreeSet, VecDeque};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Maximum UTF-16 code units kept in the local `TextDocumentModel` window.
const MAX_WINDOW_UTF16: usize = 4096;

/// Minimum caret width in logical UIKit points.
const MIN_CARET_WIDTH_PTS: f32 = 2.0;

/// Minimum caret height in logical UIKit points.
const MIN_CARET_HEIGHT_PTS: f32 = 18.0;

/// Horizontal padding around the active caret for `UIIndirectScribbleInteraction`.
const SCRIBBLE_PAD_X_PTS: f32 = 160.0;

/// Vertical padding around the active caret for `UIIndirectScribbleInteraction`.
const SCRIBBLE_PAD_Y_PTS: f32 = 48.0;

/// Standard UIKit edit-menu / responder actions dispatched from `NocturneTextInputView`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextEditAction {
    Cut,
    Copy,
    Paste,
    SelectAll,
    Delete,
}

/// Platform-neutral text editing commands emitted by UIKit `UIKeyInput`/`UITextInput` callbacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextEditCommand {
    InsertText(String),
    CommitText(String),
    PressEnter,
    MoveCursor(isize),
    SetSelection { target: PlatformTextTarget, window_start: usize, window: String, document_chars: usize, chars: (usize, usize) },
    DeleteBackward,
    EditAction(TextEditAction),
    SetMarkedText { text: String, selected_utf16: (usize, usize) },
    UnmarkText,
}

fn is_whole_page_fallback(cr: egui::Rect, page_rect: Option<egui::Rect>) -> bool {
    page_rect.is_some_and(|pr| {
        (cr.min.x - pr.min.x).abs() < 0.5
            && (cr.min.y - pr.min.y).abs() < 0.5
            && (cr.width() - pr.width()).abs() < 0.5
            && (cr.height() - pr.height()).abs() < 0.5
    })
}

/// Returns `true` when `PlatformOutput::ime` belongs to an external `egui::TextEdit`
/// (dialogs, popups, modals, source view, or top-bar search / ribbon inputs)
/// rather than `NocturneApp`'s own page block or page title caret.
#[must_use]
pub fn should_route_ime_to_egui(
    ime_cursor_rect: Option<egui::Rect>,
    caret_rect: Option<egui::Rect>,
    page_rect: Option<egui::Rect>,
    ctx: &egui::Context,
) -> bool {
    let Some(ime_rect) = ime_cursor_rect else {
        return false;
    };
    let Some(cr) = caret_rect else {
        return true;
    };
    if ctx.memory(|m| m.top_modal_layer().is_some()) {
        return true;
    }
    let ime_center = ime_rect.center();
    if ime_center.is_finite() && ctx.layer_id_at(ime_center).is_some_and(|layer| layer.order >= egui::Order::Middle) {
        return true;
    }
    if !is_whole_page_fallback(cr, page_rect) {
        // `caret_rect` is a localized caret (not the whole-page `page_rect` fallback).
        // Never fall back to `page_rect` containment here: scrolling a long page down
        // translates `page_rect` upward behind the top bar and ribbon. Checked before
        // `ctx.any_popup_open()` so an unrelated non-text popup (e.g. Theme menu) does
        // not hijack a localized block/title caret, while popups containing a `TextEdit`
        // on `Order::Foreground` are already matched by `layer.order >= Order::Middle`.
        return !cr.expand(8.0).intersects(ime_rect);
    }
    if ctx.any_popup_open() {
        return true;
    }
    if ime_center.is_finite() {
        let band_id = ctx.viewport_id().root_ui_id().with("band");
        if let Some(band) = egui::containers::panel::PanelState::load(ctx, band_id)
            && band.outer_rect.contains(ime_center)
        {
            return true;
        }
    }
    if cr.expand(16.0).intersects(ime_rect) {
        return false;
    }
    if let Some(pr) = page_rect
        && !pr.expand(4.0).contains(ime_center)
    {
        return true;
    }
    false
}

/// Whether the keyboard's text goes to egui's own text box this frame.
///
/// As [`should_route_ime_to_egui`], and the page title as well. The title is an egui text box.
/// It used to be typed into by the app instead, through a path that trimmed each piece of
/// text, and a space typed on its own was trimmed to nothing. The text box types its own
/// letters, spaces included.
#[must_use]
pub fn route_ime_to_egui(
    title_focused: bool,
    ime_cursor_rect: Option<egui::Rect>,
    caret_rect: Option<egui::Rect>,
    page_rect: Option<egui::Rect>,
    ctx: &egui::Context,
) -> bool {
    ime_cursor_rect.is_some() && (title_focused || should_route_ime_to_egui(ime_cursor_rect, caret_rect, page_rect, ctx))
}

/// Maps a [`TextEditAction`] to [`PlatformEditAction`].
#[must_use]
pub const fn map_text_edit_action(action: TextEditAction) -> PlatformEditAction {
    match action {
        TextEditAction::Cut => PlatformEditAction::Cut,
        TextEditAction::Copy => PlatformEditAction::Copy,
        TextEditAction::Paste => PlatformEditAction::Paste,
        TextEditAction::SelectAll => PlatformEditAction::SelectAll,
        TextEditAction::Delete => PlatformEditAction::Delete,
    }
}

fn utf16_range_to_char_range(text: &str, selected_utf16: (usize, usize)) -> Range<usize> {
    let (u16_lo, u16_hi) = (selected_utf16.0.min(selected_utf16.1), selected_utf16.0.max(selected_utf16.1));
    let mut u16_pos = 0usize;
    let mut char_pos = 0usize;
    let mut char_lo = None;
    let mut char_hi = None;
    for ch in text.chars() {
        let ch_u16 = ch.len_utf16();
        if char_lo.is_none() && (u16_pos >= u16_lo || u16_lo < u16_pos + ch_u16) {
            char_lo = Some(char_pos);
        }
        if char_hi.is_none() && (u16_pos >= u16_hi || u16_hi < u16_pos + ch_u16) {
            char_hi = Some(char_pos);
        }
        u16_pos += ch_u16;
        char_pos += 1;
    }
    let lo = char_lo.unwrap_or(char_pos);
    let hi = char_hi.unwrap_or(char_pos);
    lo.min(hi)..lo.max(hi)
}

/// Pushes a synthetic key press and release pair onto `events`.
pub fn push_key_press_release(events: &mut Vec<egui::Event>, key: egui::Key, modifiers: egui::Modifiers) {
    events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
    events.push(egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers });
}

/// Pushes a [`PlatformEditAction`] onto `egui::RawInput::events` for `egui`-owned text fields.
pub fn push_edit_action_to_egui(events: &mut Vec<egui::Event>, action: PlatformEditAction, clipboard_text: Option<String>) {
    match action {
        PlatformEditAction::Cut => events.push(egui::Event::Cut),
        PlatformEditAction::Copy => events.push(egui::Event::Copy),
        PlatformEditAction::Paste => {
            if let Some(text) = clipboard_text {
                events.push(egui::Event::Paste(text));
            }
        }
        PlatformEditAction::SelectAll => push_key_press_release(events, egui::Key::A, egui::Modifiers::COMMAND),
        PlatformEditAction::Delete => push_key_press_release(events, egui::Key::Delete, egui::Modifiers::NONE),
    }
}

/// Locks horizontal and vertical arrow-key focus on the currently focused widget once egui
/// confirms it already held focus on the previous frame (`had_focus_last_frame`).
///
/// Returns `true` when focus is locked and arrow keys can be safely delivered without
/// egui's `Focus::begin_pass` navigating focus away to an adjacent widget.
pub fn lock_arrow_focus_if_ready(ctx: &egui::Context) -> bool {
    ctx.memory_mut(|m| {
        let Some(focused_id) = m.focused() else {
            return false;
        };
        if !m.had_focus_last_frame(focused_id) {
            return false;
        }
        m.set_focus_lock_filter(focused_id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() });
        true
    })
}

/// Drains `queue` in strict FIFO order into `app` / `raw_input`.
///
/// When `!egui_wants_ime`, synchronous commands (`InsertText`, `CommitText`, `DeleteBackward`,
/// `EditAction`) run immediately until `PressEnter` or `MoveCursor` is reached, at which point
/// the key event is pushed into `raw_input.events` and draining stops for this frame so
/// `NocturneApp::show` can process the structural/cursor change before remaining commands run.
/// Returns `true` when remaining commands require a repaint on the next frame.
pub fn dispatch_pending_text_commands(
    queue: &mut VecDeque<TextEditCommand>,
    egui_wants_ime: bool,
    egui_ime_preedit: &mut bool,
    app: &mut NocturneApp,
    raw_input: &mut egui::RawInput,
    read_clipboard_text: impl FnMut() -> Option<String>,
) -> bool {
    let mut focus_wait_frames = 0u8;
    dispatch_pending_text_commands_with_context(
        None,
        &mut focus_wait_frames,
        queue,
        egui_wants_ime,
        egui_ime_preedit,
        app,
        raw_input,
        read_clipboard_text,
    )
}

/// Context-aware variant of [`dispatch_pending_text_commands`] that locks arrow-key focus before
/// emitting `Key::ArrowLeft` / `Key::ArrowRight` for [`TextEditCommand::MoveCursor`], deferring
/// cursor movement up to 3 frames if egui has not yet recorded `had_focus_last_frame`.
#[allow(clippy::too_many_arguments)]
pub fn dispatch_pending_text_commands_with_context(
    ctx: Option<&egui::Context>,
    focus_wait_frames: &mut u8,
    queue: &mut VecDeque<TextEditCommand>,
    egui_wants_ime: bool,
    egui_ime_preedit: &mut bool,
    app: &mut NocturneApp,
    raw_input: &mut egui::RawInput,
    mut read_clipboard_text: impl FnMut() -> Option<String>,
) -> bool {
    let mut mutated_app_caret = false;
    let mut moved_app_selection = false;
    let original_events = raw_input.events.len();
    while let Some(cmd) = queue.pop_front() {
        if let TextEditCommand::SetSelection { target, window_start, window, document_chars, chars } = &cmd {
            // egui must apply any preceding text/composition events before an absolute
            // range can be checked against the field and installed in its cursor state.
            if target.is_field() && raw_input.events.len() != original_events {
                queue.push_front(cmd);
                return true;
            }
            *focus_wait_frames = 0;
            if target.is_field() != egui_wants_ime || !app.apply_platform_text_selection(ctx, target, *window_start, window, *document_chars, *chars)
            {
                // The user switched fields or the app changed the text. Do not follow a
                // stale selection with a replacement or paste at an unrelated insertion point.
                queue.clear();
                return false;
            }
            mutated_app_caret |= !egui_wants_ime;
            moved_app_selection |= !egui_wants_ime;
            continue;
        }
        if egui_wants_ime {
            match cmd {
                TextEditCommand::InsertText(text) | TextEditCommand::CommitText(text) => {
                    *focus_wait_frames = 0;
                    if !text.is_empty() {
                        if *egui_ime_preedit {
                            raw_input.events.push(egui::Event::Ime(egui::ImeEvent::Commit(text)));
                            *egui_ime_preedit = false;
                        } else {
                            raw_input.events.push(egui::Event::Text(text));
                        }
                    }
                }
                TextEditCommand::PressEnter => {
                    *focus_wait_frames = 0;
                    push_key_press_release(&mut raw_input.events, egui::Key::Enter, egui::Modifiers::NONE);
                    if !queue.is_empty() {
                        return true;
                    }
                }
                TextEditCommand::MoveCursor(delta) if delta != 0 => {
                    if let Some(ctx) = ctx
                        && !lock_arrow_focus_if_ready(ctx)
                        && *focus_wait_frames < 3
                    {
                        *focus_wait_frames += 1;
                        queue.push_front(TextEditCommand::MoveCursor(delta));
                        return true;
                    }
                    *focus_wait_frames = 0;
                    // All of the move in this frame. An egui text box takes its key events in
                    // order within a frame, so the text queued behind a move lands in the same
                    // frame. One step a frame held a typed space back behind every move.
                    let key = if delta > 0 { egui::Key::ArrowRight } else { egui::Key::ArrowLeft };
                    for _ in 0..delta.unsigned_abs().min(MAX_WINDOW_UTF16) {
                        push_key_press_release(&mut raw_input.events, key, egui::Modifiers::NONE);
                    }
                }
                TextEditCommand::MoveCursor(_) => {
                    *focus_wait_frames = 0;
                }
                TextEditCommand::DeleteBackward => {
                    *focus_wait_frames = 0;
                    push_key_press_release(&mut raw_input.events, egui::Key::Backspace, egui::Modifiers::NONE);
                }
                TextEditCommand::EditAction(action) => {
                    *focus_wait_frames = 0;
                    let mapped = map_text_edit_action(action);
                    let clip = if mapped == PlatformEditAction::Paste { read_clipboard_text() } else { None };
                    push_edit_action_to_egui(&mut raw_input.events, mapped, clip);
                }
                TextEditCommand::SetMarkedText { text, selected_utf16 } => {
                    *focus_wait_frames = 0;
                    let active_range_chars = (!text.is_empty()).then(|| utf16_range_to_char_range(&text, selected_utf16));
                    *egui_ime_preedit = !text.is_empty();
                    raw_input.events.push(egui::Event::Ime(egui::ImeEvent::Preedit { text, active_range_chars }));
                }
                TextEditCommand::UnmarkText => {
                    *focus_wait_frames = 0;
                    if *egui_ime_preedit {
                        *egui_ime_preedit = false;
                        raw_input.events.push(egui::Event::Ime(egui::ImeEvent::Preedit { text: String::new(), active_range_chars: None }));
                    }
                }
                TextEditCommand::SetSelection { .. } => {}
            }
        } else {
            match cmd {
                TextEditCommand::InsertText(text) => {
                    *focus_wait_frames = 0;
                    if app.keyboard_caret_rect().is_some() {
                        app.insert_platform_text(&text);
                        mutated_app_caret = true;
                    }
                }
                TextEditCommand::CommitText(text) => {
                    *focus_wait_frames = 0;
                    if app.keyboard_caret_rect().is_some() {
                        let parts = split_insert_text_commands(&text);
                        for sub in parts.into_iter().rev() {
                            queue.push_front(sub);
                        }
                    }
                }
                TextEditCommand::PressEnter => {
                    *focus_wait_frames = 0;
                    if app.keyboard_caret_rect().is_some() {
                        if moved_app_selection {
                            queue.push_front(TextEditCommand::PressEnter);
                            return true;
                        }
                        push_key_press_release(&mut raw_input.events, egui::Key::Enter, egui::Modifiers::NONE);
                        if !queue.is_empty() {
                            return true;
                        }
                    }
                }
                TextEditCommand::MoveCursor(delta) if delta != 0 => {
                    if app.keyboard_caret_rect().is_some() {
                        if mutated_app_caret {
                            queue.push_front(TextEditCommand::MoveCursor(delta));
                            return true;
                        }
                        if let Some(ctx) = ctx
                            && !lock_arrow_focus_if_ready(ctx)
                            && *focus_wait_frames < 3
                        {
                            *focus_wait_frames += 1;
                            queue.push_front(TextEditCommand::MoveCursor(delta));
                            return true;
                        }
                        *focus_wait_frames = 0;
                        let key = if delta > 0 { egui::Key::ArrowRight } else { egui::Key::ArrowLeft };
                        push_key_press_release(&mut raw_input.events, key, egui::Modifiers::NONE);
                        let rem = if delta > 0 { delta - 1 } else { delta + 1 };
                        if rem != 0 {
                            queue.push_front(TextEditCommand::MoveCursor(rem));
                        }
                        if !queue.is_empty() {
                            return true;
                        }
                    } else {
                        *focus_wait_frames = 0;
                    }
                }
                TextEditCommand::MoveCursor(_) => {
                    *focus_wait_frames = 0;
                }
                TextEditCommand::DeleteBackward => {
                    *focus_wait_frames = 0;
                    if app.keyboard_caret_rect().is_some() {
                        app.delete_backward_platform();
                        mutated_app_caret = true;
                    }
                }
                TextEditCommand::EditAction(action) => {
                    *focus_wait_frames = 0;
                    app.apply_platform_edit_action(map_text_edit_action(action));
                    mutated_app_caret = true;
                }
                TextEditCommand::SetMarkedText { .. } | TextEditCommand::UnmarkText => {
                    *focus_wait_frames = 0;
                }
                TextEditCommand::SetSelection { .. } => {}
            }
        }
    }
    false
}

/// Splits incoming UIKit `insertText:` payloads on `\r\n`, `\n`, and `\r`.
///
/// `NocturneApp::insert_platform_text` replaces `\r`/`\n` with spaces, so line breaks
/// from software/hardware keyboards or dictation must become [`TextEditCommand::PressEnter`].
pub fn split_insert_text_commands(text: &str) -> Vec<TextEditCommand> {
    let mut commands = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                if i > start {
                    commands.push(TextEditCommand::InsertText(text[start..i].to_owned()));
                }
                commands.push(TextEditCommand::PressEnter);
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i += 2;
                } else {
                    i += 1;
                }
                start = i;
            }
            b'\n' => {
                if i > start {
                    commands.push(TextEditCommand::InsertText(text[start..i].to_owned()));
                }
                commands.push(TextEditCommand::PressEnter);
                i += 1;
                start = i;
            }
            _ => {
                i += 1;
            }
        }
    }
    if start < text.len() {
        commands.push(TextEditCommand::InsertText(text[start..].to_owned()));
    }
    commands
}

/// Returns the UTF-16 code-unit length of `text`.
#[must_use]
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Maps a UTF-16 code-unit offset to a valid `(byte_index, snapped_utf16_offset)` scalar boundary.
fn utf16_offset_to_byte_index(text: &str, utf16_offset: usize) -> (usize, usize) {
    let mut u16_pos = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        let ch_u16 = ch.len_utf16();
        if u16_pos >= utf16_offset || utf16_offset < u16_pos + ch_u16 {
            return (byte_idx, u16_pos);
        }
        u16_pos += ch_u16;
    }
    (text.len(), u16_pos)
}

fn grapheme_range_utf16(text: &str, start: usize, end: usize) -> (usize, usize) {
    let length = utf16_len(text);
    let (lo, hi) = (start.min(end).min(length), start.max(end).min(length));
    let (mut lower, mut upper) = (lo, hi);
    let mut at = 0;
    for cluster in text.graphemes(true) {
        let next = at + utf16_len(cluster);
        if at <= lo && lo < next {
            lower = at;
        }
        if at < hi && hi <= next {
            upper = next;
            break;
        }
        at = next;
    }
    if lo == hi { (lower, lower) } else { (lower, upper) }
}

/// Validates and sanitizes an optional caret rect `[x, y, w, h]` into UIKit points.
///
/// Enforces finite non-negative dimensions and at least `2.0 x 18.0` size when
/// zero-sized. Falls back inside `view_bounds` when `caret_rect` is `None` or invalid.
#[must_use]
pub fn caret_rect_or_fallback(caret_rect: Option<[f32; 4]>, view_bounds: [f32; 4]) -> [f32; 4] {
    if let Some([x, y, w, h]) = caret_rect
        && x.is_finite()
        && y.is_finite()
        && w.is_finite()
        && h.is_finite()
        && w >= 0.0
        && h >= 0.0
    {
        return [x, y, w.max(MIN_CARET_WIDTH_PTS), h.max(MIN_CARET_HEIGHT_PTS)];
    }

    let [vx, vy, vw, vh] = view_bounds;
    if vx.is_finite() && vy.is_finite() && vw.is_finite() && vh.is_finite() && vw >= 0.0 && vh >= 0.0 {
        let fx = vx + vw * 0.5;
        let fy = vy + vh * 0.25;
        if fx.is_finite() && fy.is_finite() {
            return [fx, fy, MIN_CARET_WIDTH_PTS, MIN_CARET_HEIGHT_PTS];
        }
    }

    [0.0, 0.0, MIN_CARET_WIDTH_PTS, MIN_CARET_HEIGHT_PTS]
}

/// Computes an expanded Scribble target rect around `caret_rect` only in Write mode.
///
/// Returns `None` when `pointer_is_write` is `false` (so Apple Pencil always inks directly
/// on the canvas) or when `caret_rect` is `None` or non-finite/negative.
#[must_use]
pub fn indirect_scribble_target_rect(caret_rect: Option<[f32; 4]>, pointer_is_write: bool) -> Option<[f32; 4]> {
    if !pointer_is_write {
        return None;
    }
    let [x, y, w, h] = caret_rect?;
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || w < 0.0 || h < 0.0 {
        return None;
    }
    let safe_w = w.max(MIN_CARET_WIDTH_PTS);
    let safe_h = h.max(MIN_CARET_HEIGHT_PTS);
    let min_x = (x - SCRIBBLE_PAD_X_PTS).max(0.0);
    let min_y = (y - SCRIBBLE_PAD_Y_PTS).max(0.0);
    let max_x = x + safe_w + SCRIBBLE_PAD_X_PTS;
    let max_y = y + safe_h + SCRIBBLE_PAD_Y_PTS;
    let out_w = (max_x - min_x).max(MIN_CARET_WIDTH_PTS);
    let out_h = (max_y - min_y).max(MIN_CARET_HEIGHT_PTS);
    if min_x.is_finite() && min_y.is_finite() && out_w.is_finite() && out_h.is_finite() { Some([min_x, min_y, out_w, out_h]) } else { None }
}

/// Maximum finger drift (in egui logical points) for a single-finger tap to re-summon the
/// dismissed software keyboard.
pub const RESUMMON_TAP_MAX_DRIFT_PTS: f32 = 12.0;

/// Maximum hold duration (in seconds) for a single-finger tap to re-summon the dismissed
/// software keyboard (strictly shorter than `TouchLongPress`'s 0.50 s long-press threshold).
pub const RESUMMON_TAP_MAX_SECS: f64 = 0.45;

const RESUMMON_CARET_HIT_PAD_X_PTS: f32 = 320.0;
const RESUMMON_CARET_HIT_PAD_Y_PTS: f32 = 36.0;
const RESUMMON_PAGE_CARET_PAD_Y_PTS: f32 = 48.0;

/// Sanitizes `egui::Context::zoom_factor()`, falling back to `1.0` for non-finite or non-positive values.
#[must_use]
pub fn sanitize_zoom_factor(zoom_factor: f32) -> f32 {
    if zoom_factor.is_finite() && zoom_factor > 0.0 { zoom_factor } else { 1.0 }
}

/// Converts a rectangle `[x, y, w, h]` from egui logical points into UIKit view points using
/// `zoom_factor` (`uikit_pts = egui_pts * zoom_factor`).
///
/// Returns `None` if `rect` has non-finite components, negative dimensions, or overflows when scaled.
#[must_use]
pub fn egui_rect_to_uikit_points(rect: [f32; 4], zoom_factor: f32) -> Option<[f32; 4]> {
    let [x, y, w, h] = rect;
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || w < 0.0 || h < 0.0 {
        return None;
    }
    let z = sanitize_zoom_factor(zoom_factor);
    let out = [x * z, y * z, w * z, h * z];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// Converts a rectangle `[x, y, w, h]` from UIKit view points into egui logical points using
/// `zoom_factor` (`egui_pts = uikit_pts / zoom_factor`).
#[must_use]
pub fn uikit_rect_to_egui_points(rect: [f32; 4], zoom_factor: f32) -> Option<[f32; 4]> {
    let [x, y, w, h] = rect;
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || w < 0.0 || h < 0.0 {
        return None;
    }
    let z = sanitize_zoom_factor(zoom_factor);
    let out = [x / z, y / z, w / z, h / z];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// Converts a point `[x, y]` from UIKit view points into egui logical points using `zoom_factor`.
#[must_use]
pub fn uikit_point_to_egui_points(point: [f32; 2], zoom_factor: f32) -> Option<[f32; 2]> {
    let [x, y] = point;
    if !(x.is_finite() && y.is_finite()) {
        return None;
    }
    let z = sanitize_zoom_factor(zoom_factor);
    let out = [x / z, y / z];
    (out[0].is_finite() && out[1].is_finite()).then_some(out)
}

/// Converts an optional egui-logical caret/selection rect `[x, y, w, h]` into UIKit view points
/// and enforces minimum caret dimensions or `view_bounds_uikit` fallback.
#[must_use]
pub fn caret_rect_in_uikit_points(caret_rect_egui: Option<[f32; 4]>, view_bounds_uikit: [f32; 4], zoom_factor: f32) -> [f32; 4] {
    let scaled = caret_rect_egui.and_then(|r| egui_rect_to_uikit_points(r, zoom_factor));
    caret_rect_or_fallback(scaled, view_bounds_uikit)
}

/// Converts an egui-logical caret rect into UIKit view points and expands it for
/// `UIIndirectScribbleInteraction` when `pointer_is_write` is `true`.
#[must_use]
pub fn indirect_scribble_target_rect_in_uikit_points(
    caret_rect_egui: Option<[f32; 4]>,
    pointer_is_write: bool,
    zoom_factor: f32,
) -> Option<[f32; 4]> {
    let scaled = caret_rect_egui.and_then(|r| egui_rect_to_uikit_points(r, zoom_factor));
    indirect_scribble_target_rect(scaled, pointer_is_write)
}

/// Action `TextInputBridge::sync_state` should take on `NocturneTextInputView`'s UIKit
/// first-responder state for the current frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponderFocusAction {
    /// Leave UIKit responder ownership unchanged.
    None,
    /// Acquire first responder (`becomeFirstResponder`) to summon the software keyboard.
    BecomeFirstResponder,
    /// UIKit refused the previous request. Try once after the next layout.
    RetryFirstResponder,
    /// Cycle `resignFirstResponder` followed by `becomeFirstResponder` when UIKit retained
    /// first-responder ownership after the user manually dismissed the software keyboard and
    /// then tapped the focused text surface again.
    CycleFirstResponder,
    /// Release first responder (`resignFirstResponder`) when focus leaves text editing.
    ResignFirstResponder,
}

impl ResponderFocusAction {
    /// Retry a refused acquisition once. A successful acquisition followed by a
    /// dismissal never schedules a retry, even if the field still has focus.
    #[must_use]
    pub fn with_retry(self, retry_pending: bool, still_wanted: bool, active: bool) -> Self {
        if self == Self::None && retry_pending && still_wanted && !active { Self::RetryFirstResponder } else { self }
    }

    /// The retry action itself cannot schedule a further attempt.
    #[must_use]
    pub fn needs_retry(self, acquired: bool) -> bool {
        !acquired && matches!(self, Self::BecomeFirstResponder | Self::CycleFirstResponder)
    }
}

/// Resolves the UIKit first-responder transition for the current frame.
///
/// Crucially, when `prev_should_focus && should_focus` (already focused):
/// - If `!resummon_requested`, returns [`ResponderFocusAction::None`] so a manual keyboard
///   dismiss by the user is respected instead of fighting to re-open the keyboard every frame.
/// - If `resummon_requested` (a fresh single-finger tap landed on the focused text target):
///   - `!is_first_responder` -> [`ResponderFocusAction::BecomeFirstResponder`].
///   - `is_first_responder && !soft_keyboard_visible` -> [`ResponderFocusAction::CycleFirstResponder`].
///   - `is_first_responder && soft_keyboard_visible` -> [`ResponderFocusAction::None`] (avoids
///     keyboard flicker when repositioning the caret while the keyboard is already open).
#[must_use]
pub const fn resolve_responder_focus_action(
    prev_should_focus: bool,
    should_focus: bool,
    is_first_responder: bool,
    resummon_requested: bool,
    soft_keyboard_visible: bool,
) -> ResponderFocusAction {
    match (prev_should_focus, should_focus) {
        (false, true) => {
            if !is_first_responder {
                ResponderFocusAction::BecomeFirstResponder
            } else if resummon_requested && !soft_keyboard_visible {
                ResponderFocusAction::CycleFirstResponder
            } else {
                ResponderFocusAction::None
            }
        }
        (true, false) | (false, false) => {
            if is_first_responder {
                ResponderFocusAction::ResignFirstResponder
            } else {
                ResponderFocusAction::None
            }
        }
        (true, true) => {
            if !resummon_requested {
                ResponderFocusAction::None
            } else if !is_first_responder {
                ResponderFocusAction::BecomeFirstResponder
            } else if !soft_keyboard_visible {
                ResponderFocusAction::CycleFirstResponder
            } else {
                ResponderFocusAction::None
            }
        }
    }
}

/// Returns `true` when `tap_pos` (in egui logical points) targeted the currently focused text
/// surface so a dismissed software keyboard should be re-summoned.
#[must_use]
pub fn is_tap_in_resummon_target(tap_pos: egui::Pos2, caret_rect: Option<egui::Rect>, page_rect: Option<egui::Rect>, egui_wants_ime: bool) -> bool {
    if !tap_pos.is_finite() {
        return false;
    }
    if egui_wants_ime {
        return caret_rect
            .filter(|r| r.is_finite())
            .is_some_and(|r| r.expand2(egui::vec2(RESUMMON_CARET_HIT_PAD_X_PTS, RESUMMON_CARET_HIT_PAD_Y_PTS)).contains(tap_pos));
    }
    if page_rect.filter(|r| r.is_finite()).is_some_and(|pr| pr.contains(tap_pos)) {
        return true;
    }
    caret_rect
        .filter(|r| r.is_finite())
        .is_some_and(|r| r.expand2(egui::vec2(RESUMMON_CARET_HIT_PAD_X_PTS, RESUMMON_PAGE_CARET_PAD_Y_PTS)).contains(tap_pos))
}

#[derive(Clone, Copy, Debug)]
struct PendingResummonTap {
    id: egui::TouchId,
    start_pos: egui::Pos2,
    start_time: f64,
}

/// Tracks quick, stationary single-finger taps from `egui::RawInput::events` so tapping an
/// already-focused text field after manually dismissing the iPadOS software keyboard cleanly
/// re-summons the keyboard without re-opening it during drags, scrolls, long-presses,
/// multi-touch gestures, or Apple Pencil strokes.
#[derive(Clone, Debug, Default)]
pub struct KeyboardResummonTapTracker {
    active_touches: BTreeSet<egui::TouchId>,
    pending: Option<PendingResummonTap>,
    completed_tap: Option<egui::Pos2>,
}

impl KeyboardResummonTapTracker {
    /// Creates an idle [`KeyboardResummonTapTracker`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all in-flight and completed tap state.
    pub fn reset(&mut self) {
        self.active_touches.clear();
        self.pending = None;
        self.completed_tap = None;
    }

    /// Observes a frame's filtered `egui::Event` batch at timestamp `now_secs`.
    ///
    /// Call this in `raw_input_hook` after native gesture and long-press consumption filters have
    /// stripped or cancelled non-tap touches.
    pub fn observe_events(&mut self, now_secs: f64, events: &[egui::Event]) {
        for event in events {
            let egui::Event::Touch { id, phase, pos, force, .. } = event else {
                continue;
            };
            match phase {
                egui::TouchPhase::Start => {
                    self.active_touches.insert(*id);
                    self.completed_tap = None;
                    if force.is_some() || self.active_touches.len() > 1 || !now_secs.is_finite() || !pos.is_finite() {
                        self.pending = None;
                    } else {
                        self.pending = Some(PendingResummonTap { id: *id, start_pos: *pos, start_time: now_secs });
                    }
                }
                egui::TouchPhase::Move => {
                    if let Some(pending) = self.pending {
                        let dist = pos.distance(pending.start_pos);
                        let within_drift = dist.is_finite() && dist <= RESUMMON_TAP_MAX_DRIFT_PTS;
                        if force.is_some() || *id != pending.id || self.active_touches.len() != 1 || !within_drift {
                            self.pending = None;
                        }
                    }
                }
                egui::TouchPhase::End => {
                    self.active_touches.remove(id);
                    if let Some(pending) = self.pending.take()
                        && pending.id == *id
                        && force.is_none()
                        && self.active_touches.is_empty()
                        && now_secs.is_finite()
                        && pos.is_finite()
                    {
                        let dt = now_secs - pending.start_time;
                        let dist = pos.distance(pending.start_pos);
                        if (0.0..=RESUMMON_TAP_MAX_SECS).contains(&dt) && dist.is_finite() && dist <= RESUMMON_TAP_MAX_DRIFT_PTS {
                            self.completed_tap = Some(*pos);
                        }
                    }
                }
                egui::TouchPhase::Cancel => {
                    self.active_touches.remove(id);
                    if self.pending.is_some_and(|pending| pending.id == *id) {
                        self.pending = None;
                    }
                }
            }
        }
    }

    /// Consumes and returns the latest completed single-finger tap position, if any.
    pub fn take_completed_tap(&mut self) -> Option<egui::Pos2> {
        self.completed_tap.take()
    }

    /// Consumes any completed tap and returns `true` iff `should_focus` is active and the tap
    /// landed inside the focused text surface.
    pub fn take_resummon_request(
        &mut self,
        should_focus: bool,
        caret_rect: Option<egui::Rect>,
        page_rect: Option<egui::Rect>,
        egui_wants_ime: bool,
    ) -> bool {
        let Some(tap_pos) = self.completed_tap.take() else {
            return false;
        };
        should_focus && is_tap_in_resummon_target(tap_pos, caret_rect, page_rect, egui_wants_ime)
    }
}

/// Local UTF-16-addressable text window synchronized with `NocturneApp`'s active caret/selection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextDocumentModel {
    text: String,
    selection: (usize, usize),
    target: Option<PlatformTextTarget>,
    private_preedit: Option<private::Preedit>,
    /// Character offset of the bounded window within the editor target.
    window_start: usize,
    /// Characters omitted from either end of the editor target.
    clipped_chars: usize,
    marked: Option<(usize, usize)>,
    focused: bool,
    last_synced_selection: String,
    /// The text has an editor snapshot rather than only the page's selection.
    mirrored: bool,
    /// The field and selection last mirrored, kept only when the field was longer than the
    /// window and had to be cut to fit it.
    mirror_cut_from: Option<(std::sync::Arc<str>, (usize, usize))>,
}

impl TextDocumentModel {
    /// Creates an empty, unfocused text document window.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the buffered text window as UTF-8.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the total length of the buffered text window in UTF-16 code units.
    #[must_use]
    pub fn utf16_len(&self) -> usize {
        utf16_len(&self.text)
    }

    /// Returns `true` when the buffered window contains at least one character.
    #[must_use]
    pub fn has_text(&self) -> bool {
        !self.text.is_empty()
    }

    /// Returns the ordered `(start, end)` selection range in UTF-16 code units.
    #[must_use]
    pub fn selection_utf16(&self) -> (usize, usize) {
        self.selection
    }

    /// Returns the active IME composition range in UTF-16 code units, if any.
    #[must_use]
    pub fn marked_range_utf16(&self) -> Option<(usize, usize)> {
        self.marked
    }

    /// Clamps a UTF-16 offset into `0..=self.utf16_len()` snapped to a scalar boundary.
    #[must_use]
    pub fn clamp_offset(&self, offset: usize) -> usize {
        let (_, snapped) = utf16_offset_to_byte_index(&self.text, offset);
        snapped
    }

    /// Updates the selection range, clamping and snapping to scalar boundaries.
    pub fn set_selection_utf16(&mut self, start: usize, end: usize) {
        let (lo, hi) = (start.min(end), start.max(end));
        let (_, snapped_lo) = utf16_offset_to_byte_index(&self.text, lo);
        let (_, snapped_hi) = utf16_offset_to_byte_index(&self.text, hi);
        self.selection = (snapped_lo, snapped_hi);
    }

    /// Applies a UIKit selection request to the current editor target.
    pub fn select_platform_range(&mut self, start: usize, end: usize) -> Option<TextEditCommand> {
        if self.is_private() {
            return None;
        }
        if let Some((lo, hi)) = self.marked {
            // Until the IME commits, its range addresses preedit text rather than the
            // editor. Forward a selection within it as an IME update.
            if start.min(end) < lo || start.max(end) > hi {
                return None;
            }
            let previous = self.selection;
            self.set_selection_utf16(start, end);
            return (self.selection != previous).then(|| TextEditCommand::SetMarkedText {
                text: self.text_in_range(lo, hi),
                selected_utf16: (self.selection.0 - lo, self.selection.1 - lo),
            });
        }
        let target = self.target.clone()?;
        let selection = grapheme_range_utf16(&self.text, start, end);
        if self.selection == selection {
            return None;
        }
        self.selection = selection;
        let range = utf16_range_to_char_range(&self.text, selection);
        Some(TextEditCommand::SetSelection {
            target,
            window_start: self.window_start,
            window: self.text.clone(),
            document_chars: self.clipped_chars.saturating_add(self.text.chars().count()),
            chars: (range.start, range.end),
        })
    }

    /// Returns the currently selected substring inside the local window.
    #[must_use]
    pub fn selected_text(&self) -> String {
        self.text_in_range(self.selection.0, self.selection.1)
    }

    /// Extracts text in the UTF-16 range `[start_utf16, end_utf16]`, safely clamping and
    /// snapping surrogate-pair boundaries so slicing never panics.
    #[must_use]
    pub fn text_in_range(&self, start_utf16: usize, end_utf16: usize) -> String {
        let (lo, hi) = (start_utf16.min(end_utf16), start_utf16.max(end_utf16));
        let (lo_byte, _) = utf16_offset_to_byte_index(&self.text, lo);
        let (hi_byte, _) = utf16_offset_to_byte_index(&self.text, hi);
        if lo_byte <= hi_byte && hi_byte <= self.text.len() { self.text[lo_byte..hi_byte].to_owned() } else { String::new() }
    }

    /// Synchronizes external selection/focus state from `NocturneApp`.
    ///
    /// Returns `true` if the document text or selection changed from UIKit's perspective.
    pub fn sync_from_platform(&mut self, selected_text: &str, has_focus: bool, is_writable: bool) -> bool {
        self.target = None;
        self.private_preedit = None;
        self.window_start = 0;
        self.clipped_chars = 0;
        if !has_focus || !is_writable {
            let changed = self.focused || !self.text.is_empty() || self.selection != (0, 0) || self.marked.is_some();
            self.text.clear();
            self.selection = (0, 0);
            self.marked = None;
            self.focused = false;
            self.mirrored = false;
            self.mirror_cut_from = None;
            self.last_synced_selection.clear();
            return changed;
        }

        // The keyboard moved from a field mirrored whole ([`Self::sync_document`]) to the page's
        // own caret without a blur in between: the field's text is not the page's.
        if self.mirrored {
            self.mirrored = false;
            self.mirror_cut_from = None;
            self.focused = false;
        }

        if !self.focused {
            self.focused = true;
            self.text = selected_text.to_owned();
            let len = utf16_len(&self.text);
            self.selection = (0, len);
            self.marked = None;
            self.last_synced_selection = selected_text.to_owned();
            self.enforce_window_bound();
            return true;
        }

        if self.marked.is_some() {
            return false;
        }

        if selected_text == self.last_synced_selection {
            return false;
        }

        let current_selected = self.selected_text();
        let mut changed = false;
        if current_selected != selected_text {
            if selected_text.is_empty() {
                if self.selection.0 != self.selection.1 {
                    let (lo_byte, snapped_lo) = utf16_offset_to_byte_index(&self.text, self.selection.0);
                    let (hi_byte, _) = utf16_offset_to_byte_index(&self.text, self.selection.1);
                    if lo_byte < hi_byte && hi_byte <= self.text.len() {
                        self.text.replace_range(lo_byte..hi_byte, "");
                    }
                    self.selection = (snapped_lo, snapped_lo);
                    self.marked = None;
                    changed = true;
                }
            } else {
                self.text = selected_text.to_owned();
                let len = utf16_len(&self.text);
                self.selection = (0, len);
                self.marked = None;
                self.enforce_window_bound();
                changed = true;
            }
        }
        self.last_synced_selection = selected_text.to_owned();
        changed
    }

    /// Mirrors a focused text field or page block and its character selection.
    ///
    /// Returns `true` when UIKit must be told the selection changed, which is only when the app
    /// changed it: the field has just taken the keyboard, or its text or selection are no longer
    /// what the keyboard's own edits left. Typing never is. UIKit edits this model first
    /// (`insertText:`, `deleteBackward`), the app applies the same edit a frame later, and the
    /// two then agree. Telling UIKit the selection changed after every letter makes it throw
    /// away its suggestions and autocorrection.
    ///
    /// While `pending_commands` is true the app has not yet applied what the keyboard did, so
    /// its text is the older one and is not taken. Marked text is the keyboard's and is left alone.
    pub fn sync_document(&mut self, text: &str, selection_chars: (usize, usize), pending_commands: bool) -> bool {
        let to_utf16 = |chars: usize| text.chars().take(chars).map(char::len_utf16).sum::<usize>();
        let (a, b) = (to_utf16(selection_chars.0), to_utf16(selection_chars.1));
        let selection = (a.min(b), a.max(b));
        if self.focused && self.mirrored {
            if self.marked.is_some() || pending_commands {
                return false;
            }
            if self.text == text && self.selection == selection {
                let window_changed = self.clipped_chars > 0;
                self.window_start = 0;
                self.clipped_chars = 0;
                self.mirror_cut_from = None;
                return window_changed;
            }
            // A field longer than the window is cut to it below; the same field next frame is not news.
            if self.mirror_cut_from.as_ref().is_some_and(|(seen, at)| seen.as_ref() == text && *at == selection) {
                return false;
            }
        }
        self.focused = true;
        self.mirrored = true;
        self.text = text.to_owned();
        self.window_start = 0;
        self.clipped_chars = 0;
        self.selection = selection;
        self.marked = None;
        self.last_synced_selection.clear();
        self.enforce_window_bound();
        self.mirror_cut_from = (self.text != text).then(|| (text.into(), selection));
        true
    }

    /// Mirrors an editor target. Moving focus to another target resets native composition and offsets.
    pub fn sync_platform_document(
        &mut self,
        target: &PlatformTextTarget,
        text: &str,
        selection_chars: (usize, usize),
        pending_commands: bool,
    ) -> bool {
        if self.target.as_ref() != Some(target) {
            self.private_preedit = None;
            self.focused = false;
            self.target = Some(target.clone());
        }
        if self.is_private() {
            let at = usize::from(!text.is_empty());
            return self.sync_document(if at == 0 { "" } else { "•" }, (at, at), pending_commands);
        }
        self.sync_document(text, selection_chars, pending_commands)
    }

    /// Synchronizes local buffer state when an edit action (`Cut`, `Delete`, `SelectAll`) is queued.
    pub fn apply_edit_action(&mut self, action: TextEditAction) {
        match action {
            TextEditAction::Cut => {
                let (sel_lo, sel_hi) = self.selection;
                if sel_lo < sel_hi {
                    let (lo_byte, snapped_lo) = utf16_offset_to_byte_index(&self.text, sel_lo);
                    let (hi_byte, _) = utf16_offset_to_byte_index(&self.text, sel_hi);
                    self.text.replace_range(lo_byte..hi_byte, "");
                    self.selection = (snapped_lo, snapped_lo);
                    self.marked = None;
                    self.last_synced_selection.clear();
                }
            }
            TextEditAction::Delete => {
                let (sel_lo, sel_hi) = self.selection;
                if sel_lo < sel_hi {
                    let (lo_byte, snapped_lo) = utf16_offset_to_byte_index(&self.text, sel_lo);
                    let (hi_byte, _) = utf16_offset_to_byte_index(&self.text, sel_hi);
                    self.text.replace_range(lo_byte..hi_byte, "");
                    self.selection = (snapped_lo, snapped_lo);
                } else {
                    let (lo_byte, snapped_lo) = utf16_offset_to_byte_index(&self.text, sel_lo);
                    if let Some(ch) = self.text[lo_byte..].chars().next() {
                        self.text.replace_range(lo_byte..lo_byte + ch.len_utf8(), "");
                        self.selection = (snapped_lo, snapped_lo);
                    }
                }
                self.marked = None;
                self.last_synced_selection.clear();
            }
            TextEditAction::SelectAll => {
                let end = self.utf16_len();
                self.selection = (0, end);
                self.marked = None;
            }
            TextEditAction::Copy | TextEditAction::Paste => {}
        }
    }

    /// Applies a UIKit `insertText:` commit to the local window and returns platform commands.
    pub fn insert_text(&mut self, text: &str) -> Vec<TextEditCommand> {
        if self.is_private() {
            self.private_preedit = None;
            if !text.is_empty() {
                self.sync_document("•", (1, 1), false);
            }
            return split_insert_text_commands(text);
        }
        let (lo_u16, hi_u16) = self.marked.take().unwrap_or(self.selection);
        let (lo_byte, snapped_lo) = utf16_offset_to_byte_index(&self.text, lo_u16);
        let (hi_byte, _) = utf16_offset_to_byte_index(&self.text, hi_u16);
        self.text.replace_range(lo_byte..hi_byte, text);
        let caret = snapped_lo + utf16_len(text);
        self.selection = (caret, caret);
        self.enforce_window_bound();
        self.last_synced_selection.clear();
        split_insert_text_commands(text)
    }

    /// Applies a UIKit `deleteBackward` action to the local window and returns platform commands.
    ///
    /// Cancelling/deleting an uncommitted IME `marked` composition clears the local marked
    /// span and emits [`TextEditCommand::UnmarkText`] (clearing `egui` preedit without
    /// emitting `DeleteBackward` into `NocturneApp`).
    pub fn delete_backward(&mut self) -> Vec<TextEditCommand> {
        if self.is_private() {
            return vec![if self.private_preedit.take().is_some() { TextEditCommand::UnmarkText } else { TextEditCommand::DeleteBackward }];
        }
        if let Some((m_lo, m_hi)) = self.marked.take() {
            let (lo_byte, snapped_lo) = utf16_offset_to_byte_index(&self.text, m_lo);
            let (hi_byte, _) = utf16_offset_to_byte_index(&self.text, m_hi);
            self.text.replace_range(lo_byte..hi_byte, "");
            self.selection = (snapped_lo, snapped_lo);
            self.last_synced_selection.clear();
            return vec![TextEditCommand::UnmarkText];
        }

        // A collapsed native Backspace deletes the preceding grapheme. Select its
        // complete logical range before reusing the editor's selection delete.
        let mut commands = Vec::new();
        let (lo, hi) = self.selection;
        if self.target.is_some() && lo == hi && lo > 0 {
            let (end_byte, _) = utf16_offset_to_byte_index(&self.text, hi);
            if let Some((start_byte, _)) = self.text[..end_byte].grapheme_indices(true).next_back() {
                commands.extend(self.select_platform_range(utf16_len(&self.text[..start_byte]), hi));
            }
        }
        let (sel_lo, sel_hi) = self.selection;
        if sel_lo < sel_hi {
            let (lo_byte, snapped_lo) = utf16_offset_to_byte_index(&self.text, sel_lo);
            let (hi_byte, _) = utf16_offset_to_byte_index(&self.text, sel_hi);
            self.text.replace_range(lo_byte..hi_byte, "");
            self.selection = (snapped_lo, snapped_lo);
        } else if sel_lo > 0 {
            let (hi_byte, _) = utf16_offset_to_byte_index(&self.text, sel_lo);
            if let Some((prev_byte, _ch)) = self.text[..hi_byte].char_indices().next_back() {
                let new_caret = utf16_len(&self.text[..prev_byte]);
                self.text.replace_range(prev_byte..hi_byte, "");
                self.selection = (new_caret, new_caret);
            }
        }
        self.last_synced_selection.clear();
        commands.push(TextEditCommand::DeleteBackward);
        commands
    }

    /// Replaces `[start_utf16, end_utf16]` with `replacement`, emitting cursor moves and
    /// backward/forward deletes as needed so arbitrary non-caret ranges stay synchronized.
    pub fn replace_range(&mut self, start_utf16: usize, end_utf16: usize, replacement: &str) -> Vec<TextEditCommand> {
        if self.is_private() {
            return if replacement.is_empty() && start_utf16 != end_utf16 { self.delete_backward() } else { self.insert_text(replacement) };
        }
        if self.target.is_some() && self.marked.is_none() {
            let mut commands: Vec<_> = self.select_platform_range(start_utf16, end_utf16).into_iter().collect();
            let has_selection = self.selection.0 < self.selection.1;
            if has_selection && (replacement.is_empty() || replacement.starts_with(['\r', '\n'])) {
                commands.extend(self.delete_backward());
            }
            commands.extend(self.insert_text(replacement));
            return commands;
        }
        let (raw_lo, raw_hi) = (start_utf16.min(end_utf16), start_utf16.max(end_utf16));
        let mut prefix_commands = Vec::new();
        let (adj_lo, adj_hi) = if let Some((raw_m_lo, raw_m_hi)) = self.marked.take() {
            let (m_lo_u16, m_hi_u16) = (raw_m_lo.min(raw_m_hi), raw_m_lo.max(raw_m_hi));
            let (m_lo_byte, m_snapped_lo) = utf16_offset_to_byte_index(&self.text, m_lo_u16);
            let (m_hi_byte, m_snapped_hi) = utf16_offset_to_byte_index(&self.text, m_hi_u16);
            let (lo_byte, snapped_lo) = utf16_offset_to_byte_index(&self.text, raw_lo);
            let (hi_byte, snapped_hi) = utf16_offset_to_byte_index(&self.text, raw_hi);
            self.last_synced_selection.clear();
            if lo_byte <= m_lo_byte && hi_byte >= m_hi_byte {
                // Case A: replacement equals or covers the active marked range.
                // Cancel the uncommitted marked span first, then apply the replacement to committed text.
                self.text.replace_range(m_lo_byte..m_hi_byte, "");
                self.selection = (m_snapped_lo, m_snapped_lo);
                prefix_commands.push(TextEditCommand::UnmarkText);
                let removed_u16 = m_snapped_hi.saturating_sub(m_snapped_lo);
                let next_lo = snapped_lo.min(m_snapped_lo);
                let next_hi = snapped_hi.saturating_sub(removed_u16).max(m_snapped_lo);
                (next_lo, next_hi)
            } else {
                // Case B: disjoint or partially overlapping marked range.
                // Commit the marked text first so platform and local document share the full string.
                let marked_text = self.text[m_lo_byte..m_hi_byte].to_owned();
                if marked_text.is_empty() {
                    prefix_commands.push(TextEditCommand::UnmarkText);
                } else {
                    prefix_commands.push(TextEditCommand::CommitText(marked_text));
                }
                self.selection = (m_snapped_hi, m_snapped_hi);
                (snapped_lo, snapped_hi)
            }
        } else {
            (raw_lo, raw_hi)
        };

        let (lo_byte, snapped_lo) = utf16_offset_to_byte_index(&self.text, adj_lo);
        let (hi_byte, _) = utf16_offset_to_byte_index(&self.text, adj_hi);
        let deleted_chars = self.text[lo_byte..hi_byte].chars().count();
        let (raw_sel_lo, raw_sel_hi) = (self.selection.0.min(self.selection.1), self.selection.0.max(self.selection.1));
        let (sel_lo_byte, _) = utf16_offset_to_byte_index(&self.text, raw_sel_lo);
        let (sel_hi_byte, _) = utf16_offset_to_byte_index(&self.text, raw_sel_hi);
        let has_selection = sel_lo_byte < sel_hi_byte;

        let mut commands = prefix_commands;
        if lo_byte == sel_lo_byte && hi_byte == sel_hi_byte {
            // Case 1: exact match with active selection or caret.
            if replacement.is_empty() {
                if deleted_chars > 0 {
                    commands.push(TextEditCommand::DeleteBackward);
                }
            } else {
                if has_selection && replacement.starts_with(['\r', '\n']) {
                    commands.push(TextEditCommand::DeleteBackward);
                }
                commands.extend(split_insert_text_commands(replacement));
            }
        } else if lo_byte <= sel_lo_byte && hi_byte >= sel_hi_byte {
            // Case 2: replacement range is a strict superset of selection (`lo <= sel_lo <= sel_hi <= hi`).
            if has_selection {
                commands.push(TextEditCommand::DeleteBackward);
            }
            let suffix_chars = self.text[sel_hi_byte..hi_byte].chars().count();
            for _ in 0..suffix_chars {
                commands.push(TextEditCommand::EditAction(TextEditAction::Delete));
            }
            let prefix_chars = self.text[lo_byte..sel_lo_byte].chars().count();
            for _ in 0..prefix_chars {
                commands.push(TextEditCommand::DeleteBackward);
            }
            commands.extend(split_insert_text_commands(replacement));
        } else if lo_byte >= sel_hi_byte {
            // Case 3: range lies strictly at or after `sel_hi` (if non-empty selection, 1 `ArrowRight` collapses to `sel_hi`).
            let gap_chars = self.text[sel_hi_byte..lo_byte].chars().count();
            let steps = gap_chars.saturating_add(usize::from(has_selection));
            if let Ok(steps_i) = isize::try_from(steps)
                && steps_i > 0
            {
                commands.push(TextEditCommand::MoveCursor(steps_i));
            }
            for _ in 0..deleted_chars {
                commands.push(TextEditCommand::EditAction(TextEditAction::Delete));
            }
            commands.extend(split_insert_text_commands(replacement));
        } else if hi_byte <= sel_lo_byte {
            // Case 4: range lies strictly at or before `sel_lo` (if non-empty selection, 1 `ArrowLeft` collapses to `sel_lo`).
            let gap_chars = self.text[hi_byte..sel_lo_byte].chars().count();
            let steps = gap_chars.saturating_add(usize::from(has_selection));
            if let Ok(steps_i) = isize::try_from(steps)
                && steps_i > 0
            {
                commands.push(TextEditCommand::MoveCursor(-steps_i));
            }
            for _ in 0..deleted_chars {
                commands.push(TextEditCommand::DeleteBackward);
            }
            commands.extend(split_insert_text_commands(replacement));
        } else if lo_byte <= sel_lo_byte && hi_byte < sel_hi_byte {
            // Case 5a: left overlap (`lo <= sel_lo < hi < sel_hi`).
            commands.push(TextEditCommand::MoveCursor(-1));
            let suffix_chars = self.text[sel_lo_byte..hi_byte].chars().count();
            for _ in 0..suffix_chars {
                commands.push(TextEditCommand::EditAction(TextEditAction::Delete));
            }
            let prefix_chars = self.text[lo_byte..sel_lo_byte].chars().count();
            for _ in 0..prefix_chars {
                commands.push(TextEditCommand::DeleteBackward);
            }
            commands.extend(split_insert_text_commands(replacement));
        } else if lo_byte > sel_lo_byte && hi_byte >= sel_hi_byte {
            // Case 5b: right overlap (`sel_lo < lo < sel_hi <= hi`).
            commands.push(TextEditCommand::MoveCursor(1));
            let suffix_chars = self.text[sel_hi_byte..hi_byte].chars().count();
            for _ in 0..suffix_chars {
                commands.push(TextEditCommand::EditAction(TextEditAction::Delete));
            }
            let prefix_chars = self.text[lo_byte..sel_hi_byte].chars().count();
            for _ in 0..prefix_chars {
                commands.push(TextEditCommand::DeleteBackward);
            }
            commands.extend(split_insert_text_commands(replacement));
        } else {
            // Case 5c: strictly interior to a non-empty selection (`sel_lo < lo <= hi < sel_hi`).
            commands.push(TextEditCommand::MoveCursor(-1));
            let offset_chars = self.text[sel_lo_byte..lo_byte].chars().count();
            if let Ok(steps_i) = isize::try_from(offset_chars)
                && steps_i > 0
            {
                commands.push(TextEditCommand::MoveCursor(steps_i));
            }
            for _ in 0..deleted_chars {
                commands.push(TextEditCommand::EditAction(TextEditAction::Delete));
            }
            commands.extend(split_insert_text_commands(replacement));
        }

        self.text.replace_range(lo_byte..hi_byte, replacement);
        self.marked = None;
        let new_caret = snapped_lo + utf16_len(replacement);
        self.selection = (new_caret, new_caret);
        self.enforce_window_bound();
        self.last_synced_selection.clear();
        commands
    }

    /// Sets or updates IME marked composition text and relative UTF-16 selection.
    pub fn set_marked_text(&mut self, marked_text: Option<&str>, selected_relative_utf16: (usize, usize)) -> TextEditCommand {
        let replacement = marked_text.unwrap_or("");
        if self.is_private() {
            self.private_preedit = (!replacement.is_empty()).then(|| private::Preedit(replacement.to_owned()));
            return TextEditCommand::SetMarkedText { text: replacement.to_owned(), selected_utf16: selected_relative_utf16 };
        }
        let (lo_u16, hi_u16) = self.marked.unwrap_or(self.selection);
        let (lo_byte, snapped_lo) = utf16_offset_to_byte_index(&self.text, lo_u16);
        let (hi_byte, _) = utf16_offset_to_byte_index(&self.text, hi_u16);
        self.text.replace_range(lo_byte..hi_byte, replacement);

        let marked_len_u16 = utf16_len(replacement);
        let rel_lo = selected_relative_utf16.0.min(marked_len_u16);
        let rel_hi = selected_relative_utf16.1.min(marked_len_u16);
        let (rel_lo, rel_hi) = (rel_lo.min(rel_hi), rel_lo.max(rel_hi));

        if marked_len_u16 == 0 {
            self.marked = None;
            self.selection = (snapped_lo, snapped_lo);
        } else {
            self.marked = Some((snapped_lo, snapped_lo + marked_len_u16));
            self.selection = (snapped_lo + rel_lo, snapped_lo + rel_hi);
        }
        self.enforce_window_bound();
        self.last_synced_selection.clear();

        TextEditCommand::SetMarkedText { text: replacement.to_owned(), selected_utf16: (rel_lo, rel_hi) }
    }

    /// Clears the active IME marked composition range, placing the caret at its end and
    /// emitting [`TextEditCommand::CommitText`] for the finalized marked text.
    pub fn unmark_text(&mut self) -> Option<TextEditCommand> {
        if self.is_private() {
            return self.private_preedit.take().map(|preedit| TextEditCommand::CommitText(preedit.0));
        }
        let (m_lo, m_hi) = self.marked.take()?;
        let committed = self.text_in_range(m_lo, m_hi);
        let clamped_hi = self.clamp_offset(m_hi);
        self.selection = (clamped_hi, clamped_hi);
        self.last_synced_selection.clear();
        if committed.is_empty() { Some(TextEditCommand::UnmarkText) } else { Some(TextEditCommand::CommitText(committed)) }
    }

    /// Computes a new UTF-16 position by adding `delta` to `origin`, returning `None` if out of bounds.
    #[must_use]
    pub fn position_from_offset(&self, origin: usize, delta: isize) -> Option<usize> {
        let len = self.utf16_len();
        let clamped_origin = origin.min(len);
        let target = isize::try_from(clamped_origin).ok()?.checked_add(delta)?;
        if target < 0 {
            return None;
        }
        let target_usize = usize::try_from(target).ok()?;
        (target_usize <= len).then_some(target_usize)
    }

    /// Compares two UTF-16 document offsets.
    #[must_use]
    pub fn compare_positions(a: usize, b: usize) -> Ordering {
        a.cmp(&b)
    }

    /// Returns signed UTF-16 offset `to - from`.
    #[must_use]
    pub fn offset_between(from: usize, to: usize) -> isize {
        let from_i = isize::try_from(from).unwrap_or(isize::MAX);
        let to_i = isize::try_from(to).unwrap_or(isize::MAX);
        to_i.saturating_sub(from_i)
    }

    fn enforce_window_bound(&mut self) {
        let total = utf16_len(&self.text);
        if total <= MAX_WINDOW_UTF16 {
            return;
        }
        let (sel_lo, sel_hi) = self.selection;
        let (keep_lo, keep_hi) = match self.marked {
            Some((m_lo, m_hi)) => (sel_lo.min(m_lo), sel_hi.max(m_hi)),
            None => (sel_lo, sel_hi),
        };
        // Leave context on both sides for keyboard navigation and autocorrection.
        // Shift unused space to the other side near either document edge. If the
        // selection alone exceeds the window, retain its trailing end.
        let (lo, hi) = grapheme_range_utf16(&self.text, keep_lo, keep_hi);
        let spare = MAX_WINDOW_UTF16.saturating_sub(hi - lo);
        let wanted = lo.saturating_sub(spare / 2).max(hi.saturating_sub(MAX_WINDOW_UTF16)).min(total - MAX_WINDOW_UTF16);

        // Snap the start forward to a cluster boundary, then fit as many whole
        // clusters as possible. A single oversized cluster can yield an empty
        // window. Its bytes remain intact in the editor.
        let (mut first, mut last) = (0, 0);
        let (mut start, mut end) = (0, 0);
        for (byte, cluster) in self.text.grapheme_indices(true) {
            let next = end + utf16_len(cluster);
            if end < wanted {
                first = byte + cluster.len();
                start = next;
            } else if next - start > MAX_WINDOW_UTF16 {
                break;
            }
            last = byte + cluster.len();
            end = next;
        }
        let dropped = self.text[..first].chars().count();
        let trailing = self.text[last..].chars().count();
        self.window_start = self.window_start.saturating_add(dropped);
        self.clipped_chars = self.clipped_chars.saturating_add(dropped).saturating_add(trailing);
        self.text.truncate(last);
        self.text.drain(..first);
        let relative = |offset: usize| offset.saturating_sub(start).min(end - start);
        self.selection = (relative(sel_lo), relative(sel_hi));
        self.marked = self.marked.and_then(|(a, b)| {
            let range = (relative(a), relative(b));
            (range.0 < range.1).then_some(range)
        });
    }
}

/// Host-testable decision for `UIResponder::canPerformAction:withSender:`.
///
/// Allows `copy:` and `cut:` when held ink is selected even if no text caret has focus, so
/// Magic Keyboard and native edit actions reach Nocturne's unified ink/text copy/cut path.
#[must_use]
pub fn can_perform_edit_action(
    action: TextEditAction,
    should_focus: bool,
    has_text_selection: bool,
    has_ink_selection: bool,
    is_writable: bool,
    has_text: bool,
    has_pasteboard: bool,
) -> bool {
    match action {
        TextEditAction::Copy => (should_focus && has_text_selection) || has_ink_selection,
        TextEditAction::Cut => is_writable && ((should_focus && has_text_selection) || has_ink_selection),
        TextEditAction::Paste => should_focus && is_writable && has_pasteboard,
        TextEditAction::SelectAll => should_focus,
        TextEditAction::Delete => should_focus && is_writable && has_text,
    }
}

#[cfg(target_os = "ios")]
pub mod ios {
    use super::changes::{Changes, Event};
    use super::geometry::TextGeometry;
    use super::{
        ResponderFocusAction, TextDocumentModel, TextEditAction, TextEditCommand, can_perform_edit_action, caret_rect_or_fallback,
        egui_rect_to_uikit_points, indirect_scribble_target_rect, resolve_responder_focus_action,
    };
    use block2::DynBlock;
    use nocturne_ui_egui::app::platform_text::{PlatformTextLayout, PlatformTextTarget};
    use objc2::rc::{Retained, Weak};
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
    use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
    use objc2_core_foundation::{CGAffineTransform, CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSArray, NSAttributedStringKey, NSComparisonResult, NSDictionary, NSInteger, NSRange, NSString, ns_string};
    use objc2_ui_kit::{
        NSWritingDirection, UIEvent, UIIndirectScribbleInteraction, UIIndirectScribbleInteractionDelegate, UIKeyInput, UIPasteboard, UIResponder,
        UIScribbleElementIdentifier, UITextInput, UITextInputDelegate, UITextInputStringTokenizer, UITextInputTokenizer, UITextInputTraits,
        UITextLayoutDirection, UITextPosition, UITextRange, UITextSelectionRect, UITextStorageDirection, UIView, UIViewAutoresizing,
    };
    use std::cell::RefCell;
    use std::ptr::NonNull;
    use std::rc::Rc;

    const SCRIBBLE_ELEMENT_ID: &str = "nocturne-active-text";

    fn to_cg_rect(r: [f32; 4]) -> CGRect {
        CGRect::new(CGPoint::new(f64::from(r[0]), f64::from(r[1])), CGSize::new(f64::from(r[2]), f64::from(r[3])))
    }

    fn cg_rect_intersects(a: CGRect, b: [f32; 4]) -> bool {
        let a_min_x = a.origin.x;
        let a_min_y = a.origin.y;
        let a_max_x = a.origin.x + a.size.width;
        let a_max_y = a.origin.y + a.size.height;
        let b_min_x = f64::from(b[0]);
        let b_min_y = f64::from(b[1]);
        let b_max_x = b_min_x + f64::from(b[2]);
        let b_max_y = b_min_y + f64::from(b[3]);
        a_min_x <= b_max_x && a_max_x >= b_min_x && a_min_y <= b_max_y && a_max_y >= b_min_y
    }

    fn pos(point: CGPoint) -> egui::Pos2 {
        egui::pos2(point.x as f32, point.y as f32)
    }

    fn rect_array(rect: egui::Rect) -> [f32; 4] {
        [rect.left(), rect.top(), rect.width(), rect.height()]
    }

    struct TextInputBridgeState {
        retry_focus: bool,
        geometry: Option<TextGeometry>,
        document: TextDocumentModel,
        commands: Vec<TextEditCommand>,
        should_focus: bool,
        is_writable: bool,
        has_ink_selection: bool,
        pointer_is_write: bool,
        caret_rect: Option<[f32; 4]>,
        view_bounds: [f32; 4],
        last_selected_text: String,
        writing_direction: NSWritingDirection,
    }

    impl TextInputBridgeState {
        fn geometry(&self) -> Option<&TextGeometry> {
            self.geometry.as_ref().filter(|g| g.matches(&self.document))
        }

        fn scribble_target(&self) -> Option<[f32; 4]> {
            if !self.should_focus || !self.is_writable || !self.pointer_is_write {
                return None;
            }
            if let Some(geometry) = self.geometry().filter(|_| self.document.has_text()) {
                let [x, y, w, h] = self.view_bounds;
                let view = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h));
                return geometry.visible_bounds(view).map(|rect| rect_array(rect.expand(12.0).intersect(view)));
            }
            indirect_scribble_target_rect(self.caret_rect, self.pointer_is_write)
        }

        fn caret_at(&self, offset: usize) -> [f32; 4] {
            self.geometry().and_then(|g| g.caret(offset)).map(rect_array).unwrap_or_else(|| caret_rect_or_fallback(self.caret_rect, self.view_bounds))
        }
    }

    impl Default for TextInputBridgeState {
        fn default() -> Self {
            Self {
                retry_focus: false,
                geometry: None,
                document: TextDocumentModel::new(),
                commands: Vec::new(),
                should_focus: false,
                is_writable: false,
                has_ink_selection: false,
                pointer_is_write: true,
                caret_rect: None,
                view_bounds: [0.0, 0.0, 1024.0, 768.0],
                last_selected_text: String::new(),
                writing_direction: NSWritingDirection::Natural,
            }
        }
    }

    #[allow(unsafe_code)]
    // SAFETY: All classes below (`NocturneTextPosition`, `NocturneTextRange`, `NocturneTextSelectionRect`,
    // `NocturneTextInputView`, `NocturneScribbleDelegate`) are `MainThreadOnly` UIKit subclasses without
    // custom `Drop`; `RefCell` borrows are transient and confined to the UIKit main thread.
    mod classes {
        use super::*;

        fn extract_position(pos: &UITextPosition) -> Option<usize> {
            let obj: &AnyObject = pos.as_super().as_super();
            obj.downcast_ref::<NocturneTextPosition>().map(NocturneTextPosition::offset)
        }

        fn extract_range(range: &UITextRange) -> Option<(usize, usize)> {
            let obj: &AnyObject = range.as_super().as_super();
            if let Some(r) = obj.downcast_ref::<NocturneTextRange>() {
                return Some((r.start_offset(), r.end_offset()));
            }
            let start = extract_position(&range.start())?;
            let end = extract_position(&range.end())?;
            Some((start.min(end), start.max(end)))
        }

        struct TextPositionIvars {
            offset: usize,
        }

        // SAFETY: `UITextPosition` inherits `NSObject` (`MainThreadOnly`) with no extra subclass invariants,
        // and `NocturneTextPosition` does not implement `Drop`.
        define_class!(
            #[unsafe(super(UITextPosition, NSObject))]
            #[ivars = TextPositionIvars]
            struct NocturneTextPosition;

            unsafe impl NSObjectProtocol for NocturneTextPosition {}
        );

        impl NocturneTextPosition {
            fn new(offset: usize, mtm: MainThreadMarker) -> Retained<Self> {
                let this = Self::alloc(mtm).set_ivars(TextPositionIvars { offset });
                // SAFETY: `UITextPosition::init` is the designated initializer of superclass `UITextPosition`.
                unsafe { msg_send![super(this), init] }
            }

            fn offset(&self) -> usize {
                self.ivars().offset
            }
        }

        struct TextRangeIvars {
            start: usize,
            end: usize,
        }

        // SAFETY: `UITextRange` inherits `NSObject` (`MainThreadOnly`) and requires overriding
        // `isEmpty`, `start`, and `end`; `NocturneTextRange` does not implement `Drop`.
        define_class!(
            #[unsafe(super(UITextRange, NSObject))]
            #[ivars = TextRangeIvars]
            struct NocturneTextRange;

            impl NocturneTextRange {
                #[unsafe(method(isEmpty))]
                fn __is_empty(&self) -> bool {
                    self.ivars().start >= self.ivars().end
                }

                #[unsafe(method_id(start))]
                fn __start(&self) -> Retained<UITextPosition> {
                    let mtm = MainThreadMarker::from(self);
                    NocturneTextPosition::new(self.ivars().start, mtm).into_super()
                }

                #[unsafe(method_id(end))]
                fn __end(&self) -> Retained<UITextPosition> {
                    let mtm = MainThreadMarker::from(self);
                    NocturneTextPosition::new(self.ivars().end, mtm).into_super()
                }
            }

            unsafe impl NSObjectProtocol for NocturneTextRange {}
        );

        impl NocturneTextRange {
            fn new(start: usize, end: usize, mtm: MainThreadMarker) -> Retained<Self> {
                let (lo, hi) = (start.min(end), start.max(end));
                let this = Self::alloc(mtm).set_ivars(TextRangeIvars { start: lo, end: hi });
                // SAFETY: `UITextRange::init` is the designated initializer of superclass `UITextRange`.
                unsafe { msg_send![super(this), init] }
            }

            fn start_offset(&self) -> usize {
                self.ivars().start
            }

            fn end_offset(&self) -> usize {
                self.ivars().end
            }
        }

        struct TextSelectionRectIvars {
            rect: CGRect,
            writing_direction: NSWritingDirection,
            contains_start: bool,
            contains_end: bool,
            is_vertical: bool,
        }

        // SAFETY: `UITextSelectionRect` inherits `NSObject` (`MainThreadOnly`) with read-only geometry
        // properties; `NocturneTextSelectionRect` does not implement `Drop`.
        define_class!(
            #[unsafe(super(UITextSelectionRect, NSObject))]
            #[ivars = TextSelectionRectIvars]
            struct NocturneTextSelectionRect;

            impl NocturneTextSelectionRect {
                #[unsafe(method(rect))]
                fn __rect(&self) -> CGRect {
                    self.ivars().rect
                }

                #[unsafe(method(writingDirection))]
                fn __writing_direction(&self) -> NSWritingDirection {
                    self.ivars().writing_direction
                }

                #[unsafe(method(containsStart))]
                fn __contains_start(&self) -> bool {
                    self.ivars().contains_start
                }

                #[unsafe(method(containsEnd))]
                fn __contains_end(&self) -> bool {
                    self.ivars().contains_end
                }

                #[unsafe(method(isVertical))]
                fn __is_vertical(&self) -> bool {
                    self.ivars().is_vertical
                }

                #[unsafe(method(transform))]
                fn __transform(&self) -> CGAffineTransform {
                    CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 }
                }
            }

            unsafe impl NSObjectProtocol for NocturneTextSelectionRect {}
        );

        impl NocturneTextSelectionRect {
            fn new(
                rect: CGRect,
                writing_direction: NSWritingDirection,
                contains_start: bool,
                contains_end: bool,
                is_vertical: bool,
                mtm: MainThreadMarker,
            ) -> Retained<Self> {
                let this = Self::alloc(mtm).set_ivars(TextSelectionRectIvars { rect, writing_direction, contains_start, contains_end, is_vertical });
                // SAFETY: `UITextSelectionRect::init` is the designated initializer of `UITextSelectionRect`.
                unsafe { msg_send![super(this), init] }
            }
        }

        pub(super) struct TextInputViewIvars {
            state: Rc<RefCell<TextInputBridgeState>>,
            tokenizer: RefCell<Option<Retained<ProtocolObject<dyn UITextInputTokenizer>>>>,
            input_delegate: RefCell<Option<Weak<ProtocolObject<dyn UITextInputDelegate>>>>,
            marked_text_style: RefCell<Option<Retained<NSDictionary<NSAttributedStringKey, AnyObject>>>>,
            /// Keyboard, IME and edit-menu calls land on this view, not on winit's, so no winit
            /// event follows them; this wakes eframe for the frame that drains their commands.
            egui_ctx: egui::Context,
        }

        // SAFETY: `NocturneTextInputView` subclasses `UIView` (`MainThreadOnly`), uses `RefCell` only
        // from the UIKit main thread, implements all required `UIKeyInput` and `UITextInput` methods,
        // and does not implement `Drop`.
        define_class!(
            #[unsafe(super(UIView, UIResponder, NSObject))]
            #[ivars = TextInputViewIvars]
            pub(super) struct NocturneTextInputView;

            impl NocturneTextInputView {
                #[unsafe(method(canBecomeFirstResponder))]
                fn __can_become_first_responder(&self) -> bool {
                    true
                }

                #[unsafe(method(pointInside:withEvent:))]
                fn __point_inside_with_event(&self, _point: CGPoint, _event: Option<&UIEvent>) -> bool {
                    false
                }

                #[unsafe(method(canPerformAction:withSender:))]
                fn __can_perform_action_with_sender(&self, action: Sel, _sender: Option<&AnyObject>) -> bool {
                    self.can_perform_action(action)
                }

                #[unsafe(method(cut:))]
                fn __cut(&self, _sender: Option<&AnyObject>) {
                    {
                        let mut state = self.ivars().state.borrow_mut();
                        state.document.apply_edit_action(TextEditAction::Cut);
                        state.commands.push(TextEditCommand::EditAction(TextEditAction::Cut));
                    }
                    self.wake();
                }

                #[unsafe(method(copy:))]
                fn __copy(&self, _sender: Option<&AnyObject>) {
                    self.ivars().state.borrow_mut().commands.push(TextEditCommand::EditAction(TextEditAction::Copy));
                    self.wake();
                }

                #[unsafe(method(paste:))]
                fn __paste(&self, _sender: Option<&AnyObject>) {
                    self.ivars().state.borrow_mut().commands.push(TextEditCommand::EditAction(TextEditAction::Paste));
                    self.wake();
                }

                #[unsafe(method(selectAll:))]
                fn __select_all(&self, _sender: Option<&AnyObject>) {
                    {
                        let mut state = self.ivars().state.borrow_mut();
                        state.document.apply_edit_action(TextEditAction::SelectAll);
                        state.commands.push(TextEditCommand::EditAction(TextEditAction::SelectAll));
                    }
                    self.wake();
                }

                #[unsafe(method(delete:))]
                fn __delete(&self, _sender: Option<&AnyObject>) {
                    {
                        let mut state = self.ivars().state.borrow_mut();
                        state.document.apply_edit_action(TextEditAction::Delete);
                        state.commands.push(TextEditCommand::EditAction(TextEditAction::Delete));
                    }
                    self.wake();
                }
            }

            unsafe impl NSObjectProtocol for NocturneTextInputView {}

            unsafe impl UITextInputTraits for NocturneTextInputView {
                #[unsafe(method(isSecureTextEntry))]
                fn __secure_text_entry(&self) -> bool {
                    self.ivars().state.borrow().document.is_private()
                }
            }

            unsafe impl UIKeyInput for NocturneTextInputView {
                #[unsafe(method(hasText))]
                fn __has_text(&self) -> bool {
                    self.ivars().state.borrow().document.has_text()
                }

                #[unsafe(method(insertText:))]
                fn __insert_text(&self, text: &NSString) {
                    let raw = text.to_string();
                    {
                        let mut state = self.ivars().state.borrow_mut();
                        let cmds = state.document.insert_text(&raw);
                        state.commands.extend(cmds);
                    }
                    self.wake();
                }

                #[unsafe(method(deleteBackward))]
                fn __delete_backward(&self) {
                    {
                        let mut state = self.ivars().state.borrow_mut();
                        let cmds = state.document.delete_backward();
                        state.commands.extend(cmds);
                    }
                    self.wake();
                }
            }

            unsafe impl UITextInput for NocturneTextInputView {
                #[unsafe(method_id(textInRange:))]
                fn __text_in_range(&self, range: &UITextRange) -> Option<Retained<NSString>> {
                    self.text_in_range(range)
                }

                #[unsafe(method(replaceRange:withText:))]
                fn __replace_range_with_text(&self, range: &UITextRange, text: &NSString) {
                    let Some((start, end)) = extract_range(range) else {
                        return;
                    };
                    let replacement = text.to_string();
                    {
                        let mut state = self.ivars().state.borrow_mut();
                        let cmds = state.document.replace_range(start, end, &replacement);
                        state.commands.extend(cmds);
                    }
                    self.wake();
                }

                #[unsafe(method_id(selectedTextRange))]
                fn __selected_text_range(&self) -> Option<Retained<UITextRange>> {
                    let mtm = MainThreadMarker::from(self);
                    let (start, end) = self.ivars().state.borrow().document.selection_utf16();
                    Some(NocturneTextRange::new(start, end, mtm).into_super())
                }

                #[unsafe(method(setSelectedTextRange:))]
                fn __set_selected_text_range(&self, selected_text_range: Option<&UITextRange>) {
                    {
                        let mut state = self.ivars().state.borrow_mut();
                        let (start, end) = match selected_text_range {
                            Some(range) => match extract_range(range) {
                                Some(range) => range,
                                None => return,
                            },
                            None => {
                                let (_, end) = state.document.selection_utf16();
                                (end, end)
                            }
                        };
                        let Some(command) = state.document.select_platform_range(start, end) else { return };
                        state.commands.push(command);
                    }
                    self.wake();
                }

                #[unsafe(method_id(markedTextRange))]
                fn __marked_text_range(&self) -> Option<Retained<UITextRange>> {
                    let mtm = MainThreadMarker::from(self);
                    self.ivars()
                        .state
                        .borrow()
                        .document
                        .marked_range_utf16()
                        .map(|(start, end)| NocturneTextRange::new(start, end, mtm).into_super())
                }

                #[unsafe(method_id(markedTextStyle))]
                fn __marked_text_style(&self) -> Option<Retained<NSDictionary<NSAttributedStringKey, AnyObject>>> {
                    self.ivars().marked_text_style.borrow().clone()
                }

                #[unsafe(method(setMarkedTextStyle:))]
                unsafe fn __set_marked_text_style(&self, marked_text_style: Option<&NSDictionary<NSAttributedStringKey, AnyObject>>) {
                    *self.ivars().marked_text_style.borrow_mut() = marked_text_style.map(|dict| dict.retain());
                }

                #[unsafe(method(setMarkedText:selectedRange:))]
                fn __set_marked_text_selected_range(&self, marked_text: Option<&NSString>, selected_range: NSRange) {
                    let owned = marked_text.map(|s| s.to_string());
                    let sel_end = selected_range.location.saturating_add(selected_range.length);
                    {
                        let mut state = self.ivars().state.borrow_mut();
                        let cmd = state.document.set_marked_text(owned.as_deref(), (selected_range.location, sel_end));
                        state.commands.push(cmd);
                    }
                    self.wake();
                }

                #[unsafe(method(unmarkText))]
                fn __unmark_text(&self) {
                    {
                        let mut state = self.ivars().state.borrow_mut();
                        if let Some(cmd) = state.document.unmark_text() {
                            state.commands.push(cmd);
                        }
                    }
                    self.wake();
                }

                #[unsafe(method_id(beginningOfDocument))]
                fn __beginning_of_document(&self) -> Retained<UITextPosition> {
                    let mtm = MainThreadMarker::from(self);
                    NocturneTextPosition::new(0, mtm).into_super()
                }

                #[unsafe(method_id(endOfDocument))]
                fn __end_of_document(&self) -> Retained<UITextPosition> {
                    let mtm = MainThreadMarker::from(self);
                    let len = self.ivars().state.borrow().document.utf16_len();
                    NocturneTextPosition::new(len, mtm).into_super()
                }

                #[unsafe(method_id(textRangeFromPosition:toPosition:))]
                fn __text_range_from_position_to_position(
                    &self,
                    from_position: &UITextPosition,
                    to_position: &UITextPosition,
                ) -> Option<Retained<UITextRange>> {
                    self.text_range_from_positions(from_position, to_position)
                }

                #[unsafe(method_id(positionFromPosition:offset:))]
                fn __position_from_position_offset(&self, position: &UITextPosition, offset: NSInteger) -> Option<Retained<UITextPosition>> {
                    self.position_from_offset(position, offset)
                }

                #[unsafe(method_id(positionFromPosition:inDirection:offset:))]
                fn __position_from_position_in_direction_offset(
                    &self,
                    position: &UITextPosition,
                    direction: UITextLayoutDirection,
                    offset: NSInteger,
                ) -> Option<Retained<UITextPosition>> {
                    self.position_in_direction(position, direction, offset)
                }

                #[unsafe(method(comparePosition:toPosition:))]
                fn __compare_position_to_position(&self, position: &UITextPosition, other: &UITextPosition) -> NSComparisonResult {
                    let a = extract_position(position).unwrap_or(0);
                    let b = extract_position(other).unwrap_or(0);
                    NSComparisonResult::from(TextDocumentModel::compare_positions(a, b))
                }

                #[unsafe(method(offsetFromPosition:toPosition:))]
                fn __offset_from_position_to_position(&self, from: &UITextPosition, to_position: &UITextPosition) -> NSInteger {
                    let a = extract_position(from).unwrap_or(0);
                    let b = extract_position(to_position).unwrap_or(0);
                    TextDocumentModel::offset_between(a, b)
                }

                #[unsafe(method_id(inputDelegate))]
                fn __input_delegate(&self) -> Option<Retained<ProtocolObject<dyn UITextInputDelegate>>> {
                    self.ivars().input_delegate.borrow().as_ref().and_then(Weak::load)
                }

                #[unsafe(method(setInputDelegate:))]
                fn __set_input_delegate(&self, input_delegate: Option<&ProtocolObject<dyn UITextInputDelegate>>) {
                    *self.ivars().input_delegate.borrow_mut() = input_delegate.map(Weak::new);
                }

                #[unsafe(method_id(tokenizer))]
                fn __tokenizer(&self) -> Retained<ProtocolObject<dyn UITextInputTokenizer>> {
                    self.ensure_tokenizer()
                }

                #[unsafe(method_id(positionWithinRange:farthestInDirection:))]
                fn __position_within_range_farthest_in_direction(
                    &self,
                    range: &UITextRange,
                    direction: UITextLayoutDirection,
                ) -> Option<Retained<UITextPosition>> {
                    self.position_within_range(range, direction)
                }

                #[unsafe(method_id(characterRangeByExtendingPosition:inDirection:))]
                fn __character_range_by_extending_position_in_direction(
                    &self,
                    position: &UITextPosition,
                    direction: UITextLayoutDirection,
                ) -> Option<Retained<UITextRange>> {
                    self.extend_position(position, direction)
                }

                #[unsafe(method(baseWritingDirectionForPosition:inDirection:))]
                fn __base_writing_direction_for_position_in_direction(
                    &self,
                    _position: &UITextPosition,
                    _direction: UITextStorageDirection,
                ) -> NSWritingDirection {
                    self.ivars().state.borrow().writing_direction
                }

                #[unsafe(method(setBaseWritingDirection:forRange:))]
                fn __set_base_writing_direction_for_range(&self, writing_direction: NSWritingDirection, _range: &UITextRange) {
                    self.ivars().state.borrow_mut().writing_direction = writing_direction;
                }

                #[unsafe(method(firstRectForRange:))]
                fn __first_rect_for_range(&self, range: &UITextRange) -> CGRect {
                    let state = self.ivars().state.borrow();
                    let (lo, hi) = extract_range(range).unwrap_or_else(|| state.document.selection_utf16());
                    let first = state.geometry().and_then(|g| g.selection(lo, hi).into_iter().next());
                    to_cg_rect(first.map_or_else(|| state.caret_at(lo), |piece| rect_array(piece.rect)))
                }

                #[unsafe(method(caretRectForPosition:))]
                fn __caret_rect_for_position(&self, position: &UITextPosition) -> CGRect {
                    let state = self.ivars().state.borrow();
                    to_cg_rect(state.caret_at(extract_position(position).unwrap_or_else(|| state.document.selection_utf16().1)))
                }

                #[unsafe(method_id(selectionRectsForRange:))]
                fn __selection_rects_for_range(&self, range: &UITextRange) -> Retained<NSArray<UITextSelectionRect>> {
                    self.selection_rects(range)
                }

                #[unsafe(method_id(closestPositionToPoint:))]
                fn __closest_position_to_point(&self, point: CGPoint) -> Option<Retained<UITextPosition>> {
                    self.closest_position(point, None)
                }

                #[unsafe(method_id(closestPositionToPoint:withinRange:))]
                fn __closest_position_to_point_within_range(&self, point: CGPoint, range: &UITextRange) -> Option<Retained<UITextPosition>> {
                    extract_range(range).and_then(|bounds| self.closest_position(point, Some(bounds)))
                }

                #[unsafe(method_id(characterRangeAtPoint:))]
                fn __character_range_at_point(&self, point: CGPoint) -> Option<Retained<UITextRange>> {
                    let state = self.ivars().state.borrow();
                    let (start, end) = state.geometry().and_then(|g| g.character_at(pos(point))).unwrap_or_else(|| state.document.selection_utf16());
                    Some(NocturneTextRange::new(start, end, MainThreadMarker::from(self)).into_super())
                }

                #[unsafe(method_id(textInputView))]
                fn __text_input_view(&self) -> Retained<UIView> {
                    self.as_super().retain()
                }

                #[unsafe(method(isEditable))]
                fn __is_editable(&self) -> bool {
                    self.ivars().state.borrow().is_writable
                }
            }
        );

        impl NocturneTextInputView {
            pub(super) fn new(
                frame: CGRect,
                state: Rc<RefCell<TextInputBridgeState>>,
                egui_ctx: egui::Context,
                mtm: MainThreadMarker,
            ) -> Retained<Self> {
                let this = Self::alloc(mtm).set_ivars(TextInputViewIvars {
                    state,
                    tokenizer: RefCell::new(None),
                    input_delegate: RefCell::new(None),
                    marked_text_style: RefCell::new(None),
                    egui_ctx,
                });
                // SAFETY: `UIView::initWithFrame:` is the designated initializer of superclass `UIView`.
                let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
                view.setUserInteractionEnabled(false);
                view.setOpaque(false);
                view.setAutoresizingMask(UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight);
                view
            }

            /// Asks eframe for the frame that drains the commands just queued. Called after the
            /// state borrow is released; `request_repaint` does not touch that state.
            pub(super) fn wake(&self) {
                self.ivars().egui_ctx.request_repaint();
            }

            pub(super) fn apply_document_changes(&self, changes: Changes, publish: impl FnOnce()) {
                // Hold the same delegate for both calls without retaining a
                // RefCell borrow while calling out to UIKit.
                let delegate = self.ivars().input_delegate.borrow().as_ref().and_then(Weak::load);
                let Some(delegate) = delegate else { return publish() };
                let input: &ProtocolObject<dyn UITextInput> = ProtocolObject::from_ref(self);
                changes.apply(
                    |event| match event {
                        Event::BeforeText => delegate.textWillChange(Some(input)),
                        Event::BeforeSelection => delegate.selectionWillChange(Some(input)),
                        Event::AfterSelection => delegate.selectionDidChange(Some(input)),
                        Event::AfterText => delegate.textDidChange(Some(input)),
                    },
                    publish,
                );
            }

            fn can_perform_action(&self, action: Sel) -> bool {
                let _mtm = MainThreadMarker::from(self);
                let state = self.ivars().state.borrow();
                let should_focus = state.should_focus;
                if state.document.is_private() && (action == sel!(copy:) || action == sel!(cut:)) {
                    return false;
                }
                let (lo, hi) = state.document.selection_utf16();
                let has_selection = lo < hi || (!state.document.mirrored && !state.last_selected_text.is_empty());
                let has_ink_selection = state.has_ink_selection;
                let is_writable = state.is_writable;
                let has_text = state.document.has_text() || !state.last_selected_text.is_empty();
                drop(state);

                let edit_action = if action == sel!(copy:) {
                    TextEditAction::Copy
                } else if action == sel!(cut:) {
                    TextEditAction::Cut
                } else if action == sel!(paste:) {
                    TextEditAction::Paste
                } else if action == sel!(selectAll:) {
                    TextEditAction::SelectAll
                } else if action == sel!(delete:) {
                    TextEditAction::Delete
                } else {
                    return false;
                };
                let has_pasteboard = if edit_action == TextEditAction::Paste && should_focus && is_writable {
                    let board = UIPasteboard::generalPasteboard();
                    let html_types = NSArray::from_slice(&[ns_string!("public.html")]);
                    // SAFETY: `MainThreadMarker::from(self)` above guarantees main-thread execution.
                    let has_str_or_img = unsafe { board.hasStrings() || board.hasImages() };
                    has_str_or_img || board.containsPasteboardTypes(&html_types)
                } else {
                    false
                };
                can_perform_edit_action(edit_action, should_focus, has_selection, has_ink_selection, is_writable, has_text, has_pasteboard)
            }

            fn text_in_range(&self, range: &UITextRange) -> Option<Retained<NSString>> {
                let (start, end) = extract_range(range)?;
                let text = self.ivars().state.borrow().document.text_in_range(start, end);
                Some(NSString::from_str(&text))
            }

            fn text_range_from_positions(&self, from_position: &UITextPosition, to_position: &UITextPosition) -> Option<Retained<UITextRange>> {
                let mtm = MainThreadMarker::from(self);
                let from_off = extract_position(from_position)?;
                let to_off = extract_position(to_position)?;
                let doc = &self.ivars().state.borrow().document;
                let a = doc.clamp_offset(from_off);
                let b = doc.clamp_offset(to_off);
                Some(NocturneTextRange::new(a, b, mtm).into_super())
            }

            fn position_from_offset(&self, position: &UITextPosition, offset: NSInteger) -> Option<Retained<UITextPosition>> {
                let mtm = MainThreadMarker::from(self);
                let pos = extract_position(position)?;
                let next = self.ivars().state.borrow().document.position_from_offset(pos, offset)?;
                Some(NocturneTextPosition::new(next, mtm).into_super())
            }

            fn position_in_direction(
                &self,
                position: &UITextPosition,
                direction: UITextLayoutDirection,
                offset: NSInteger,
            ) -> Option<Retained<UITextPosition>> {
                let mtm = MainThreadMarker::from(self);
                let pos = extract_position(position)?;
                let state = self.ivars().state.borrow();
                let next = match direction {
                    UITextLayoutDirection::Right | UITextLayoutDirection::Left => {
                        let step = if direction == UITextLayoutDirection::Right { offset } else { offset.saturating_neg() };
                        state.geometry().map_or_else(|| state.document.move_graphemes(pos, step), |g| g.horizontal(pos, step))?
                    }
                    UITextLayoutDirection::Up | UITextLayoutDirection::Down => {
                        let step = if direction == UITextLayoutDirection::Down { offset } else { offset.saturating_neg() };
                        state.geometry().and_then(|g| g.vertical(pos, step)).unwrap_or_else(|| match step.cmp(&0) {
                            std::cmp::Ordering::Less => 0,
                            std::cmp::Ordering::Equal => state.document.clamp_offset(pos),
                            std::cmp::Ordering::Greater => state.document.utf16_len(),
                        })
                    }
                    _ => return None,
                };
                Some(NocturneTextPosition::new(next, mtm).into_super())
            }

            fn ensure_tokenizer(&self) -> Retained<ProtocolObject<dyn UITextInputTokenizer>> {
                if let Some(existing) = self.ivars().tokenizer.borrow().as_ref() {
                    return existing.clone();
                }
                let mtm = MainThreadMarker::from(self);
                let responder: &UIResponder = self.as_super().as_super();
                // SAFETY: `NocturneTextInputView` conforms to `UITextInput` and inherits `UIResponder`.
                let created = unsafe { UITextInputStringTokenizer::initWithTextInput(mtm.alloc(), responder) };
                let proto = ProtocolObject::from_retained(created);
                *self.ivars().tokenizer.borrow_mut() = Some(proto.clone());
                proto
            }

            fn position_within_range(&self, range: &UITextRange, direction: UITextLayoutDirection) -> Option<Retained<UITextPosition>> {
                let mtm = MainThreadMarker::from(self);
                let (start, end) = extract_range(range)?;
                let (lo, hi) = (start.min(end), start.max(end));
                let state = self.ivars().state.borrow();
                let offset = match direction {
                    UITextLayoutDirection::Right | UITextLayoutDirection::Left => {
                        let right = direction == UITextLayoutDirection::Right;
                        state.geometry().and_then(|g| g.horizontal_endpoint((lo, hi), right)).unwrap_or(if right { hi } else { lo })
                    }
                    UITextLayoutDirection::Up => lo,
                    _ => hi,
                };
                Some(NocturneTextPosition::new(offset, mtm).into_super())
            }

            fn extend_position(&self, position: &UITextPosition, direction: UITextLayoutDirection) -> Option<Retained<UITextRange>> {
                let mtm = MainThreadMarker::from(self);
                let pos = extract_position(position)?;
                let end = self.position_in_direction(position, direction, 1)?;
                Some(NocturneTextRange::new(pos, extract_position(&end)?, mtm).into_super())
            }

            fn selection_rects(&self, range: &UITextRange) -> Retained<NSArray<UITextSelectionRect>> {
                let mtm = MainThreadMarker::from(self);
                let Some((start, end)) = extract_range(range) else {
                    return NSArray::new();
                };
                if start >= end {
                    return NSArray::new();
                }
                let state = self.ivars().state.borrow();
                if let Some(layout) = state.geometry() {
                    let rects: Vec<Retained<UITextSelectionRect>> = layout
                        .selection(start, end)
                        .into_iter()
                        .map(|piece| {
                            let dir = if piece.rtl { NSWritingDirection::RightToLeft } else { NSWritingDirection::LeftToRight };
                            NocturneTextSelectionRect::new(
                                to_cg_rect(rect_array(piece.rect)),
                                dir,
                                piece.contains_start,
                                piece.contains_end,
                                false,
                                mtm,
                            )
                            .into_super()
                        })
                        .collect();
                    if !rects.is_empty() {
                        return NSArray::from_retained_slice(&rects);
                    }
                }
                let rect = to_cg_rect(state.caret_at(start));
                let writing_dir = state.writing_direction;
                drop(state);
                let sel_rect = NocturneTextSelectionRect::new(rect, writing_dir, true, true, false, mtm);
                let base_rect: Retained<UITextSelectionRect> = sel_rect.into_super();
                NSArray::from_retained_slice(&[base_rect])
            }

            fn closest_position(&self, point: CGPoint, range: Option<(usize, usize)>) -> Option<Retained<UITextPosition>> {
                let state = self.ivars().state.borrow();
                let offset = state.geometry().and_then(|g| g.closest(pos(point), range)).unwrap_or_else(|| {
                    let end = state.document.selection_utf16().1;
                    range.map_or(end, |(a, b)| end.clamp(a.min(b), a.max(b)))
                });
                Some(NocturneTextPosition::new(offset, MainThreadMarker::from(self)).into_super())
            }

            fn place_scribble_caret(&self, point: CGPoint) {
                let mut state = self.ivars().state.borrow_mut();
                let (lo, hi) = state.document.selection_utf16();
                if lo != hi {
                    return;
                }
                let Some(at) = state.geometry().and_then(|g| g.closest(pos(point), None)) else { return };
                if let Some(selection) = state.document.select_platform_range(at, at) {
                    state.commands.push(selection);
                    drop(state);
                    self.wake();
                }
            }
        }

        pub(super) struct ScribbleDelegateIvars {
            state: Rc<RefCell<TextInputBridgeState>>,
            text_input_view: Retained<NocturneTextInputView>,
        }

        // SAFETY: `NocturneScribbleDelegate` inherits `NSObject` (`MainThreadOnly`), implements all
        // required `UIIndirectScribbleInteractionDelegate` methods, and does not implement `Drop`.
        define_class!(
            #[unsafe(super(NSObject))]
            #[thread_kind = MainThreadOnly]
            #[ivars = ScribbleDelegateIvars]
            pub(super) struct NocturneScribbleDelegate;

            unsafe impl NSObjectProtocol for NocturneScribbleDelegate {}

            unsafe impl UIIndirectScribbleInteractionDelegate for NocturneScribbleDelegate {
                #[unsafe(method(indirectScribbleInteraction:requestElementsInRect:completion:))]
                fn __request_elements_in_rect(
                    &self,
                    _interaction: &UIIndirectScribbleInteraction,
                    rect: CGRect,
                    completion: &DynBlock<dyn Fn(NonNull<NSArray<UIScribbleElementIdentifier>>)>,
                ) {
                    let state = self.ivars().state.borrow();
                    let target = state.scribble_target();
                    drop(state);

                    if let Some(target_rect) = target
                        && cg_rect_intersects(rect, target_rect)
                    {
                        let ident = ns_string!(SCRIBBLE_ELEMENT_ID);
                        let obj: &UIScribbleElementIdentifier = ident.as_super().as_super();
                        let arr: Retained<NSArray<UIScribbleElementIdentifier>> = NSArray::from_slice(&[obj]);
                        completion.call((NonNull::from(&*arr),));
                        return;
                    }

                    let empty: Retained<NSArray<UIScribbleElementIdentifier>> = NSArray::new();
                    completion.call((NonNull::from(&*empty),));
                }

                #[unsafe(method(indirectScribbleInteraction:isElementFocused:))]
                unsafe fn __is_element_focused(
                    &self,
                    _interaction: &UIIndirectScribbleInteraction,
                    _element_identifier: &UIScribbleElementIdentifier,
                ) -> bool {
                    let state = self.ivars().state.borrow();
                    let active = state.should_focus && state.is_writable && state.pointer_is_write;
                    drop(state);
                    active && self.ivars().text_input_view.isFirstResponder()
                }

                #[unsafe(method(indirectScribbleInteraction:frameForElement:))]
                unsafe fn __frame_for_element(
                    &self,
                    _interaction: &UIIndirectScribbleInteraction,
                    _element_identifier: &UIScribbleElementIdentifier,
                ) -> CGRect {
                    let state = self.ivars().state.borrow();
                    let target = state.scribble_target();
                    target.map_or(CGRect::ZERO, to_cg_rect)
                }

                #[unsafe(method(indirectScribbleInteraction:focusElementIfNeeded:referencePoint:completion:))]
                unsafe fn __focus_element_if_needed(
                    &self,
                    _interaction: &UIIndirectScribbleInteraction,
                    _element_identifier: &UIScribbleElementIdentifier,
                    focus_reference_point: CGPoint,
                    completion: &DynBlock<dyn Fn(*mut UIResponder)>,
                ) {
                    let state = self.ivars().state.borrow();
                    let can_focus = state.scribble_target().is_some();
                    drop(state);
                    if !can_focus {
                        completion.call((std::ptr::null_mut(),));
                        return;
                    }
                    let view = &self.ivars().text_input_view;
                    if !view.isFirstResponder() {
                        let _ = view.becomeFirstResponder();
                    }
                    if !view.isFirstResponder() {
                        completion.call((std::ptr::null_mut(),));
                        return;
                    }
                    view.place_scribble_caret(focus_reference_point);
                    let responder: &UIResponder = view.as_super().as_super();
                    completion.call((NonNull::from(responder).as_ptr(),));
                }
            }
        );

        impl NocturneScribbleDelegate {
            pub(super) fn new(
                state: Rc<RefCell<TextInputBridgeState>>,
                text_input_view: Retained<NocturneTextInputView>,
                mtm: MainThreadMarker,
            ) -> Retained<Self> {
                let this = Self::alloc(mtm).set_ivars(ScribbleDelegateIvars { state, text_input_view });
                // SAFETY: `NSObject::init` is the designated initializer of superclass `NSObject`.
                unsafe { msg_send![super(this), init] }
            }
        }
    }

    use classes::{NocturneScribbleDelegate, NocturneTextInputView};

    /// Owns the transparent `NocturneTextInputView` responder and its `UIIndirectScribbleInteraction`.
    pub struct TextInputBridge {
        view: Retained<NocturneTextInputView>,
        scribble_interaction: Retained<UIIndirectScribbleInteraction>,
        _scribble_delegate: Retained<NocturneScribbleDelegate>,
        state: Rc<RefCell<TextInputBridgeState>>,
    }

    impl TextInputBridge {
        /// Attaches the non-touch-blocking `UITextInput` responder and Scribble interaction to `parent_view`.
        pub fn attach(parent_view: &UIView, mtm: MainThreadMarker, egui_ctx: &egui::Context) -> Self {
            let bounds = parent_view.bounds();
            let state = Rc::new(RefCell::new(TextInputBridgeState {
                view_bounds: [bounds.origin.x as f32, bounds.origin.y as f32, bounds.size.width as f32, bounds.size.height as f32],
                ..TextInputBridgeState::default()
            }));
            let view = NocturneTextInputView::new(bounds, Rc::clone(&state), egui_ctx.clone(), mtm);
            parent_view.addSubview(view.as_super());

            let scribble_delegate = NocturneScribbleDelegate::new(Rc::clone(&state), view.clone(), mtm);
            let scribble_interaction = UIIndirectScribbleInteraction::initWithDelegate(mtm.alloc(), ProtocolObject::from_ref(&*scribble_delegate));
            parent_view.addInteraction(ProtocolObject::from_ref(&*scribble_interaction));

            Self { view, scribble_interaction, _scribble_delegate: scribble_delegate, state }
        }

        /// Synchronizes focus, caret geometry, selected text, and tool mode from `NocturneApp`.
        ///
        /// - `caret_rect` is in egui logical points and converted into UIKit view points via
        ///   `zoom_factor` before being reported to `UITextInput` and `UIIndirectScribbleInteraction`.
        /// - `document` is the focused egui field or page block and its character selection.
        ///   `pending_commands` says the app has not yet applied everything the keyboard did.
        ///   When there is no single text target, only `selected_text` is mirrored.
        /// - `resummon_requested` + `soft_keyboard_visible` allow tapping an already-focused text
        ///   field after manually dismissing the iPadOS software keyboard to re-summon it cleanly.
        ///
        /// Returns whether the active document target changed.
        #[allow(clippy::too_many_arguments)]
        pub fn sync_state(
            &self,
            should_focus: bool,
            caret_rect: Option<egui::Rect>,
            zoom_factor: f32,
            selected_text: &str,
            document: Option<(&PlatformTextTarget, &str, (usize, usize))>,
            layout: Option<&PlatformTextLayout>,
            pending_commands: bool,
            pointer_is_write: bool,
            is_writable: bool,
            has_ink_selection: bool,
            resummon_requested: bool,
            soft_keyboard_visible: bool,
        ) -> bool {
            if let Some(superview) = self.view.superview() {
                let bounds = superview.bounds();
                self.view.setFrame(bounds);
                let mut state = self.state.borrow_mut();
                state.view_bounds = [bounds.origin.x as f32, bounds.origin.y as f32, bounds.size.width as f32, bounds.size.height as f32];
            }

            let caret_arr =
                caret_rect.filter(|r| r.is_finite()).and_then(|r| egui_rect_to_uikit_points([r.min.x, r.min.y, r.width(), r.height()], zoom_factor));

            // Stage the next document before any callbacks. UIKit may read the
            // old snapshot during willChange and the new one during didChange.
            let document = document.filter(|_| should_focus && is_writable);
            let (prev_focus, was_private, pending, mut next) = {
                let state = self.state.borrow();
                (state.should_focus, state.document.is_private(), pending_commands || !state.commands.is_empty(), state.document.clone())
            };
            let target_changed = next.target.as_ref() != document.map(|(target, _, _)| target);
            match document {
                Some((target, text, selection)) => next.sync_platform_document(target, text, selection, pending),
                None => next.sync_from_platform(selected_text, should_focus, is_writable),
            };
            let geometry = layout.filter(|_| document.is_some() && !pending).and_then(|layout| TextGeometry::from_layout(&next, layout, zoom_factor));
            let changes = Changes::between(&self.state.borrow().document, &next);
            self.view.apply_document_changes(changes, || {
                let mut state = self.state.borrow_mut();
                if target_changed && state.document.target.as_ref().is_some_and(PlatformTextTarget::is_field) {
                    state.commands.clear();
                }
                state.should_focus = should_focus;
                state.is_writable = is_writable;
                state.has_ink_selection = has_ink_selection;
                state.pointer_is_write = pointer_is_write;
                state.caret_rect = caret_arr;
                state.last_selected_text = selected_text.to_owned();
                state.document = next;
                state.geometry = geometry;
            });

            let is_active = self.view.isFirstResponder();
            if is_active && should_focus && was_private != self.state.borrow().document.is_private() {
                self.view.reloadInputViews();
            }
            let retry_pending = std::mem::take(&mut self.state.borrow_mut().retry_focus);
            let action = resolve_responder_focus_action(prev_focus, should_focus, is_active, resummon_requested, soft_keyboard_visible).with_retry(
                retry_pending,
                should_focus,
                is_active,
            );
            match action {
                ResponderFocusAction::None => {}
                ResponderFocusAction::BecomeFirstResponder
                | ResponderFocusAction::RetryFirstResponder
                | ResponderFocusAction::CycleFirstResponder => {
                    if action == ResponderFocusAction::CycleFirstResponder {
                        let _ = self.view.resignFirstResponder();
                    }
                    if action.needs_retry(self.view.becomeFirstResponder()) {
                        self.state.borrow_mut().retry_focus = true;
                        self.view.wake();
                    }
                }
                ResponderFocusAction::ResignFirstResponder => {
                    let _ = self.view.resignFirstResponder();
                }
            }
            target_changed
        }

        /// Drains pending text-edit commands accumulated from UIKit callbacks.
        pub fn drain_commands(&self) -> Vec<TextEditCommand> {
            let mut state = self.state.borrow_mut();
            std::mem::take(&mut state.commands)
        }

        /// Returns the underlying `UIView` responder hosted inside `parent_view`.
        #[must_use]
        pub fn responder_view(&self) -> &UIView {
            self.view.as_super()
        }
    }

    impl Drop for TextInputBridge {
        fn drop(&mut self) {
            if let Some(parent) = self.view.superview() {
                parent.removeInteraction(ProtocolObject::from_ref(&*self.scribble_interaction));
            }
            if self.view.isFirstResponder() {
                let _ = self.view.resignFirstResponder();
            }
            self.view.removeFromSuperview();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_WINDOW_UTF16, TextDocumentModel, TextEditAction, TextEditCommand, caret_rect_or_fallback, indirect_scribble_target_rect,
        split_insert_text_commands, utf16_len,
    };
    use std::cmp::Ordering;

    #[test]
    fn split_insert_text_maps_newlines_to_press_enter() {
        assert_eq!(split_insert_text_commands(""), Vec::<TextEditCommand>::new());
        assert_eq!(split_insert_text_commands("\n"), vec![TextEditCommand::PressEnter]);
        assert_eq!(split_insert_text_commands("\r\n"), vec![TextEditCommand::PressEnter]);
        assert_eq!(split_insert_text_commands("\r"), vec![TextEditCommand::PressEnter]);
        assert_eq!(split_insert_text_commands("\r\n\r\n"), vec![TextEditCommand::PressEnter, TextEditCommand::PressEnter]);
        assert_eq!(split_insert_text_commands("\n\r"), vec![TextEditCommand::PressEnter, TextEditCommand::PressEnter]);
        assert_eq!(
            split_insert_text_commands("hello\nworld\r\n!"),
            vec![
                TextEditCommand::InsertText("hello".to_owned()),
                TextEditCommand::PressEnter,
                TextEditCommand::InsertText("world".to_owned()),
                TextEditCommand::PressEnter,
                TextEditCommand::InsertText("!".to_owned()),
            ]
        );
    }

    #[test]
    fn utf16_surrogate_pairs_and_clamping_never_panic() {
        let mut doc = TextDocumentModel::new();
        let cmds = doc.insert_text("a😀b");
        assert_eq!(cmds, vec![TextEditCommand::InsertText("a😀b".to_owned())]);
        assert_eq!(doc.utf16_len(), 4);
        assert_eq!(doc.selection_utf16(), (4, 4));
        assert_eq!(doc.text_in_range(0, 1), "a");
        assert_eq!(doc.text_in_range(1, 3), "😀");
        assert_eq!(doc.text_in_range(3, 4), "b");

        // Mid-surrogate and out-of-bounds indices clamp cleanly without panicking.
        assert_eq!(doc.text_in_range(1, 2), "");
        assert_eq!(doc.text_in_range(2, 100), "😀b");
        assert_eq!(doc.text_in_range(4, 1), "😀b");

        doc.set_selection_utf16(2, 999);
        assert_eq!(doc.selection_utf16(), (1, 4));
        assert_eq!(doc.selected_text(), "😀b");

        assert_eq!(doc.position_from_offset(1, -2), None);
        assert_eq!(doc.position_from_offset(3, 2), None);
        assert_eq!(doc.position_from_offset(1, 2), Some(3));
        assert_eq!(TextDocumentModel::compare_positions(1, 3), Ordering::Less);
        assert_eq!(TextDocumentModel::offset_between(3, 1), -2);
    }

    #[test]
    fn delete_backward_removes_surrogate_pair_atomically_and_works_when_empty() {
        let mut doc = TextDocumentModel::new();
        assert_eq!(doc.delete_backward(), vec![TextEditCommand::DeleteBackward]);

        doc.insert_text("a😀");
        assert_eq!(doc.utf16_len(), 3);
        assert_eq!(doc.delete_backward(), vec![TextEditCommand::DeleteBackward]);
        assert_eq!(doc.text(), "a");
        assert_eq!(doc.selection_utf16(), (1, 1));
    }

    #[test]
    fn marked_text_composition_commit_and_unmark_flow() {
        let mut doc = TextDocumentModel::new();
        doc.insert_text("hi ");
        let cmd = doc.set_marked_text(Some("nihao"), (2, 5));
        assert_eq!(cmd, TextEditCommand::SetMarkedText { text: "nihao".to_owned(), selected_utf16: (2, 5) });
        assert_eq!(doc.marked_range_utf16(), Some((3, 8)));
        assert_eq!(doc.selection_utf16(), (5, 8));
        assert_eq!(doc.selected_text(), "hao");

        let committed = doc.insert_text("你好");
        assert_eq!(committed, vec![TextEditCommand::InsertText("你好".to_owned())]);
        assert_eq!(doc.text(), "hi 你好");
        assert_eq!(doc.marked_range_utf16(), None);
        assert_eq!(doc.selection_utf16(), (5, 5));

        doc.set_marked_text(Some("test"), (10, 20));
        assert_eq!(doc.marked_range_utf16(), Some((5, 9)));
        assert_eq!(doc.selection_utf16(), (9, 9));
        assert_eq!(doc.unmark_text(), Some(TextEditCommand::CommitText("test".to_owned())));
        assert_eq!(doc.marked_range_utf16(), None);
        assert_eq!(doc.unmark_text(), None);

        // Deleting backward while marked composition is active cancels only the uncommitted marked text
        // and emits `UnmarkText` so `egui` preedit is cleared when `egui_wants_ime == true`.
        doc.set_marked_text(Some("nihao"), (5, 5));
        assert_eq!(doc.marked_range_utf16(), Some((9, 14)));
        assert_eq!(doc.delete_backward(), vec![TextEditCommand::UnmarkText]);
        assert_eq!(doc.text(), "hi 你好test");
        assert_eq!(doc.marked_range_utf16(), None);
        assert_eq!(doc.selection_utf16(), (9, 9));
    }

    #[test]
    fn replace_range_before_caret_emits_char_deletes_and_insert() {
        let mut doc = TextDocumentModel::new();
        doc.insert_text("teh😀");
        let cmds = doc.replace_range(0, 5, "the");
        assert_eq!(
            cmds,
            vec![
                TextEditCommand::DeleteBackward,
                TextEditCommand::DeleteBackward,
                TextEditCommand::DeleteBackward,
                TextEditCommand::DeleteBackward,
                TextEditCommand::InsertText("the".to_owned()),
            ]
        );
        assert_eq!(doc.text(), "the");
        assert_eq!(doc.selection_utf16(), (3, 3));
    }

    #[test]
    fn document_window_stays_bounded_for_large_inputs() {
        let mut doc = TextDocumentModel::new();
        let chunk = "a".repeat(3000);
        doc.insert_text(&chunk);
        doc.insert_text(&chunk);
        assert!(doc.utf16_len() <= super::MAX_WINDOW_UTF16);
        assert_eq!(doc.selection_utf16().0, doc.utf16_len());
        assert_eq!(utf16_len(doc.text()), doc.utf16_len());
    }

    #[test]
    fn caret_rect_sanitization_enforces_minimum_and_fallback() {
        assert_eq!(caret_rect_or_fallback(Some([40.0, 80.0, 0.0, 0.0]), [0.0, 0.0, 1024.0, 768.0]), [40.0, 80.0, 2.0, 18.0]);
        assert_eq!(caret_rect_or_fallback(Some([40.0, 80.0, 12.0, 24.0]), [0.0, 0.0, 1024.0, 768.0]), [40.0, 80.0, 12.0, 24.0]);
        assert_eq!(caret_rect_or_fallback(Some([f32::NAN, 80.0, 2.0, 18.0]), [0.0, 0.0, 1000.0, 800.0]), [500.0, 200.0, 2.0, 18.0]);
        assert_eq!(caret_rect_or_fallback(Some([10.0, 20.0, -5.0, 18.0]), [0.0, 0.0, -1.0, 800.0]), [0.0, 0.0, 2.0, 18.0]);
        assert_eq!(caret_rect_or_fallback(None, [0.0, 0.0, 800.0, 600.0]), [400.0, 150.0, 2.0, 18.0]);
    }

    #[test]
    fn indirect_scribble_target_rect_gates_on_write_mode() {
        assert_eq!(indirect_scribble_target_rect(Some([200.0, 100.0, 2.0, 18.0]), false), None);
        assert_eq!(indirect_scribble_target_rect(None, true), None);
        assert_eq!(indirect_scribble_target_rect(Some([f32::INFINITY, 100.0, 2.0, 18.0]), true), None);
        assert_eq!(indirect_scribble_target_rect(Some([200.0, 100.0, -2.0, 18.0]), true), None);
        assert_eq!(indirect_scribble_target_rect(Some([200.0, 100.0, 2.0, 18.0]), true), Some([40.0, 52.0, 322.0, 114.0]));
        assert_eq!(indirect_scribble_target_rect(Some([10.0, 10.0, 0.0, 0.0]), true), Some([0.0, 0.0, 172.0, 76.0]));
        let _ = TextEditCommand::EditAction(TextEditAction::Copy);
    }

    #[test]
    fn sync_from_platform_preserves_typing_and_resets_on_blur() {
        let mut doc = TextDocumentModel::new();
        assert!(doc.sync_from_platform("hello", true, true));
        assert_eq!(doc.selected_text(), "hello");
        assert!(!doc.sync_from_platform("hello", true, true));

        doc.insert_text("world");
        assert_eq!(doc.text(), "world");
        // Empty platform selection while caret stays focused must not wipe local buffer.
        assert!(!doc.sync_from_platform("", true, true));
        assert_eq!(doc.text(), "world");

        // Blur clears local buffer.
        assert!(doc.sync_from_platform("", false, true));
        assert!(!doc.has_text());
    }

    #[test]
    fn native_window_never_splits_a_single_oversized_grapheme() {
        let cluster = format!("e{}", "\u{301}".repeat(MAX_WINDOW_UTF16));
        for caret in [0, MAX_WINDOW_UTF16 / 2, MAX_WINDOW_UTF16 + 1] {
            let mut doc = TextDocumentModel::new();
            doc.sync_document(&cluster, (caret, caret), false);
            assert!(doc.text().is_empty());
            assert_eq!(doc.selection_utf16(), (0, 0));
            assert_eq!(doc.clipped_chars, cluster.chars().count());
            assert!(doc.window_start == 0 || doc.window_start == cluster.chars().count());
        }
        let mut doc = TextDocumentModel::new();
        let text = format!("a{cluster}b");
        doc.sync_document(&text, (1, 1), false);
        assert_eq!(doc.text(), "a");
        doc.sync_document(&text, (MAX_WINDOW_UTF16 + 2, MAX_WINDOW_UTF16 + 2), false);
        assert_eq!(doc.text(), "b");
        assert_eq!(doc.selection_utf16(), (0, 0));
    }

    #[test]
    fn document_window_preserves_insert_and_marked_text_at_start_of_full_buffer() {
        let mut doc = TextDocumentModel::new();
        doc.insert_text(&"a".repeat(MAX_WINDOW_UTF16));
        doc.set_selection_utf16(0, 0);

        let cmds = doc.insert_text("🎉");
        assert_eq!(cmds, vec![TextEditCommand::InsertText("🎉".to_owned())]);
        assert!(doc.utf16_len() <= MAX_WINDOW_UTF16);
        assert!(doc.text().starts_with("🎉"));
        assert_eq!(doc.selection_utf16(), (2, 2));

        doc.set_selection_utf16(0, 0);
        let marked_cmd = doc.set_marked_text(Some("nihao"), (2, 5));
        assert_eq!(marked_cmd, TextEditCommand::SetMarkedText { text: "nihao".to_owned(), selected_utf16: (2, 5) });
        assert!(doc.utf16_len() <= MAX_WINDOW_UTF16);
        assert!(doc.text().starts_with("nihao"));
        assert_eq!(doc.marked_range_utf16(), Some((0, 5)));
        assert_eq!(doc.selection_utf16(), (2, 5));
    }

    #[test]
    fn sync_from_platform_and_edit_actions_clear_cut_and_deleted_selections() {
        let mut doc = TextDocumentModel::new();
        assert!(doc.sync_from_platform("Hello world", true, true));
        assert_eq!(doc.selection_utf16(), (0, 11));

        // Platform Cut/Delete collapses platform selection to "".
        assert!(doc.sync_from_platform("", true, true));
        assert!(!doc.has_text());
        assert_eq!(doc.selection_utf16(), (0, 0));

        // Direct __cut / __delete action updates local TextDocumentModel synchronously.
        doc.insert_text("Hello world");
        doc.apply_edit_action(TextEditAction::SelectAll);
        assert_eq!(doc.selection_utf16(), (0, 11));
        doc.apply_edit_action(TextEditAction::Cut);
        assert_eq!(doc.text(), "");
        assert_eq!(doc.selection_utf16(), (0, 0));

        doc.insert_text("abc");
        doc.set_selection_utf16(1, 1);
        doc.apply_edit_action(TextEditAction::Delete);
        assert_eq!(doc.text(), "ac");
        assert_eq!(doc.selection_utf16(), (1, 1));
    }

    #[test]
    fn replace_range_handles_ranges_after_or_spanning_caret_without_dropping_deletes() {
        let mut doc = TextDocumentModel::new();
        doc.insert_text("abcd");
        doc.set_selection_utf16(1, 1);

        // Replace "cd" (2..4) while caret is at 1: moves 1 char right, deletes 2 chars forward, inserts "XY".
        let cmds = doc.replace_range(2, 4, "XY");
        assert_eq!(
            cmds,
            vec![
                TextEditCommand::MoveCursor(1),
                TextEditCommand::EditAction(TextEditAction::Delete),
                TextEditCommand::EditAction(TextEditAction::Delete),
                TextEditCommand::InsertText("XY".to_owned()),
            ]
        );
        assert_eq!(doc.text(), "abXY");
        assert_eq!(doc.selection_utf16(), (4, 4));

        // Replace "bX" (1..3) while caret is at 2: deletes 'X' forward, 'b' backward, inserts "Z".
        doc.set_selection_utf16(2, 2);
        let cmds_span = doc.replace_range(1, 3, "Z");
        assert_eq!(
            cmds_span,
            vec![TextEditCommand::EditAction(TextEditAction::Delete), TextEditCommand::DeleteBackward, TextEditCommand::InsertText("Z".to_owned()),]
        );
        assert_eq!(doc.text(), "aZY");
        assert_eq!(doc.selection_utf16(), (2, 2));
    }

    fn simulate_egui_commands(initial: &str, sel_utf16: (usize, usize), cmds: &[TextEditCommand]) -> String {
        let mut chars: Vec<char> = initial.chars().collect();
        let (sel_lo_u16, sel_hi_u16) = (sel_utf16.0.min(sel_utf16.1), sel_utf16.0.max(sel_utf16.1));
        let (lo_byte, _) = super::utf16_offset_to_byte_index(initial, sel_lo_u16);
        let (hi_byte, _) = super::utf16_offset_to_byte_index(initial, sel_hi_u16);
        let mut lo = initial[..lo_byte].chars().count();
        let mut hi = initial[..hi_byte].chars().count();

        for cmd in cmds {
            match cmd {
                TextEditCommand::MoveCursor(delta) => {
                    let mut steps = *delta;
                    while steps != 0 {
                        if lo < hi {
                            if steps < 0 {
                                hi = lo;
                            } else {
                                lo = hi;
                            }
                        } else if steps < 0 {
                            lo = lo.saturating_sub(1);
                            hi = lo;
                        } else {
                            lo = (lo + 1).min(chars.len());
                            hi = lo;
                        }
                        if steps < 0 {
                            steps += 1;
                        } else {
                            steps -= 1;
                        }
                    }
                }
                TextEditCommand::DeleteBackward => {
                    if lo < hi {
                        chars.drain(lo..hi);
                        hi = lo;
                    } else if lo > 0 {
                        lo -= 1;
                        chars.remove(lo);
                        hi = lo;
                    }
                }
                TextEditCommand::EditAction(TextEditAction::Delete) => {
                    if lo < hi {
                        chars.drain(lo..hi);
                        hi = lo;
                    } else if lo < chars.len() {
                        chars.remove(lo);
                    }
                }
                TextEditCommand::InsertText(text) => {
                    let ins: Vec<char> = text.chars().collect();
                    let ins_len = ins.len();
                    chars.splice(lo..hi, ins);
                    lo += ins_len;
                    hi = lo;
                }
                TextEditCommand::PressEnter => {
                    chars.splice(lo..hi, ['\n']);
                    lo += 1;
                    hi = lo;
                }
                other => assert_eq!(format!("{other:?}"), "", "unexpected command from replace_range"),
            }
        }
        chars.into_iter().collect()
    }

    #[test]
    fn replace_range_exhaustive_matrix_never_panics_and_matches_oracle() {
        for seed in ["abcdefgh", "a😀b🎉c"] {
            let max_u16 = utf16_len(seed);
            for sel_lo in 0..=max_u16 {
                for sel_hi in sel_lo..=max_u16 {
                    for rep_lo in 0..=max_u16 {
                        for rep_hi in rep_lo..=max_u16 {
                            for replacement in ["", "X", "Z\nW"] {
                                let mut doc = TextDocumentModel::new();
                                doc.insert_text(seed);
                                doc.set_selection_utf16(sel_lo, sel_hi);
                                let snapped_sel = doc.selection_utf16();

                                let cmds = doc.replace_range(rep_lo, rep_hi, replacement);
                                let simulated = simulate_egui_commands(seed, snapped_sel, &cmds);
                                assert_eq!(
                                    doc.text(),
                                    simulated,
                                    "mismatch for seed={seed:?}, sel=({sel_lo},{sel_hi}), rep=({rep_lo},{rep_hi}), repl={replacement:?}, cmds={cmds:?}"
                                );
                                assert_eq!(doc.marked_range_utf16(), None);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn sync_from_platform_preserves_active_marked_composition_and_clears_on_blur() {
        // Non-empty platform selection (`!egui_wants_ime`): keeps marked composition intact.
        let mut doc = TextDocumentModel::new();
        assert!(doc.sync_from_platform("Alpha", true, true));
        let _ = doc.set_marked_text(Some("ni"), (2, 2));
        assert_eq!(doc.marked_range_utf16(), Some((0, 2)));
        assert!(!doc.sync_from_platform("Alpha", true, true));
        assert_eq!(doc.marked_range_utf16(), Some((0, 2)));
        assert_eq!(doc.text(), "ni");

        // `egui_wants_ime == true` (`selected_text == ""`) with relative marked selection `(2, 5)`.
        let mut ime_doc = TextDocumentModel::new();
        assert!(ime_doc.sync_from_platform("", true, true));
        let _ = ime_doc.set_marked_text(Some("nihao"), (2, 5));
        assert_eq!(ime_doc.marked_range_utf16(), Some((0, 5)));
        assert_eq!(ime_doc.selection_utf16(), (2, 5));
        assert!(!ime_doc.sync_from_platform("", true, true));
        assert_eq!(ime_doc.marked_range_utf16(), Some((0, 5)));
        assert_eq!(ime_doc.selection_utf16(), (2, 5));
        assert_eq!(ime_doc.text(), "nihao");

        // Blur still clears marked text.
        assert!(ime_doc.sync_from_platform("", false, true));
        assert_eq!(ime_doc.marked_range_utf16(), None);
        assert!(!ime_doc.has_text());
    }

    #[test]
    fn delete_backward_cancels_preedit_via_unmark_text_for_egui_ime() {
        let mut doc = TextDocumentModel::new();
        doc.set_marked_text(Some("nihao"), (5, 5));
        let cmds = doc.delete_backward();
        assert_eq!(cmds, vec![TextEditCommand::UnmarkText]);

        let mut queue = std::collections::VecDeque::from(cmds);
        let mut preedit = true;
        let dir = nocturne_store::testing::TempDir::new("ios-unit-unmark");
        let notebooks = dir.path().join("notebooks");
        let _ = std::fs::create_dir_all(&notebooks);
        let settings = nocturne_store::Settings::at(dir.path().join("settings.toml"));
        let session = match nocturne_engine::Session::new(&notebooks, settings) {
            Ok(session) => session,
            Err(err) => {
                assert_eq!(err.to_string(), "", "session creation failed");
                return;
            }
        };
        let mut app = nocturne_ui_egui::NocturneApp::new(session);
        let mut raw = egui::RawInput::default();

        let repaint = super::dispatch_pending_text_commands(&mut queue, true, &mut preedit, &mut app, &mut raw, || None);
        assert!(!repaint);
        assert!(!preedit);
        assert_eq!(raw.events, vec![egui::Event::Ime(egui::ImeEvent::Preedit { text: String::new(), active_range_chars: None })]);
    }

    fn run_egui_text_edit_queue(
        ctx: &egui::Context,
        app: &mut nocturne_ui_egui::NocturneApp,
        buf: &mut String,
        preedit: &mut bool,
        queue: &mut std::collections::VecDeque<TextEditCommand>,
    ) {
        let mut focus_wait = 0u8;
        let id = egui::Id::unique("unit-text-edit");
        for _ in 0..32 {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(600.0, 400.0))),
                ..Default::default()
            };
            let repaint =
                super::dispatch_pending_text_commands_with_context(Some(ctx), &mut focus_wait, queue, true, preedit, app, &mut raw, || None);
            let mut out = ctx.run_ui(raw, |ui| {
                let resp = ui.add(egui::TextEdit::multiline(buf).id(id));
                if !ui.memory(|m| m.has_focus(id)) {
                    resp.request_focus();
                }
            });
            out.textures_delta.clear();
            if queue.is_empty() && !repaint {
                break;
            }
        }
        assert!(queue.is_empty(), "egui TextEdit queue did not drain: {queue:?}");
    }

    #[test]
    fn replace_range_with_active_marked_case_a_exact_and_superset_in_egui_and_doc() {
        let dir = nocturne_store::testing::TempDir::new("ios-unit-marked-case-a");
        let notebooks = dir.path().join("notebooks");
        let _ = std::fs::create_dir_all(&notebooks);
        let settings = nocturne_store::Settings::at(dir.path().join("settings.toml"));
        let Ok(session) = nocturne_engine::Session::new(&notebooks, settings) else {
            assert_eq!("session", "ok");
            return;
        };
        let mut app = nocturne_ui_egui::NocturneApp::new(session);

        // 1. Exact marked range replacement: "hello" + marked "ni" -> replace(5, 7, "你") => "hello你"
        let mut doc = TextDocumentModel::new();
        let mut queue = std::collections::VecDeque::new();
        let mut preedit = false;
        let mut buf = String::new();
        let ctx = egui::Context::default();
        run_egui_text_edit_queue(&ctx, &mut app, &mut buf, &mut preedit, &mut queue);

        queue.extend(doc.insert_text("hello"));
        queue.push_back(doc.set_marked_text(Some("ni"), (2, 2)));
        run_egui_text_edit_queue(&ctx, &mut app, &mut buf, &mut preedit, &mut queue);
        assert!(preedit);

        let cmds = doc.replace_range(5, 7, "你");
        assert_eq!(cmds, vec![TextEditCommand::UnmarkText, TextEditCommand::InsertText("你".to_owned())]);
        assert_eq!(doc.text(), "hello你");
        assert_eq!(doc.marked_range_utf16(), None);
        assert_eq!(doc.selection_utf16(), (6, 6));

        queue.extend(cmds);
        run_egui_text_edit_queue(&ctx, &mut app, &mut buf, &mut preedit, &mut queue);
        assert_eq!(buf, "hello你");
        assert!(!preedit);

        // 2. Strict superset replacement covering committed prefix/suffix + marked span.
        let mut doc2 = TextDocumentModel::new();
        let mut buf2 = String::new();
        let mut preedit2 = false;
        let ctx2 = egui::Context::default();
        run_egui_text_edit_queue(&ctx2, &mut app, &mut buf2, &mut preedit2, &mut queue);
        queue.extend(doc2.insert_text("hello world"));
        doc2.set_selection_utf16(5, 5);
        queue.push_back(TextEditCommand::MoveCursor(-6));
        run_egui_text_edit_queue(&ctx2, &mut app, &mut buf2, &mut preedit2, &mut queue);

        queue.push_back(doc2.set_marked_text(Some("ni"), (2, 2)));
        run_egui_text_edit_queue(&ctx2, &mut app, &mut buf2, &mut preedit2, &mut queue);
        let cmds2 = doc2.replace_range(3, 9, "X");
        assert_eq!(
            cmds2,
            vec![
                TextEditCommand::UnmarkText,
                TextEditCommand::EditAction(TextEditAction::Delete),
                TextEditCommand::EditAction(TextEditAction::Delete),
                TextEditCommand::DeleteBackward,
                TextEditCommand::DeleteBackward,
                TextEditCommand::InsertText("X".to_owned()),
            ]
        );
        assert_eq!(doc2.text(), "helXorld");
        assert_eq!(doc2.marked_range_utf16(), None);
        queue.extend(cmds2);
        run_egui_text_edit_queue(&ctx2, &mut app, &mut buf2, &mut preedit2, &mut queue);
        assert_eq!(buf2, "helXorld");
        assert!(!preedit2);

        // 3. Empty replacement & surrogate-pair emoji marked replacement.
        let mut doc3 = TextDocumentModel::new();
        doc3.insert_text("a😀");
        let _ = doc3.set_marked_text(Some("🎉"), (2, 2));
        assert_eq!(
            doc3.replace_range(1, 5, "Z"),
            vec![TextEditCommand::UnmarkText, TextEditCommand::DeleteBackward, TextEditCommand::InsertText("Z".to_owned())]
        );
        assert_eq!(doc3.text(), "aZ");
        assert_eq!(doc3.marked_range_utf16(), None);

        let mut doc4 = TextDocumentModel::new();
        doc4.insert_text("hello");
        let _ = doc4.set_marked_text(Some("ni"), (2, 2));
        assert_eq!(doc4.replace_range(5, 7, ""), vec![TextEditCommand::UnmarkText]);
        assert_eq!(doc4.text(), "hello");
        assert_eq!(doc4.marked_range_utf16(), None);
    }

    #[test]
    fn replace_range_with_active_marked_case_b_disjoint_and_partial_in_egui_and_doc() {
        let dir = nocturne_store::testing::TempDir::new("ios-unit-marked-case-b");
        let notebooks = dir.path().join("notebooks");
        let _ = std::fs::create_dir_all(&notebooks);
        let settings = nocturne_store::Settings::at(dir.path().join("settings.toml"));
        let Ok(session) = nocturne_engine::Session::new(&notebooks, settings) else {
            assert_eq!("session", "ok");
            return;
        };
        let mut app = nocturne_ui_egui::NocturneApp::new(session);

        // 1. Disjoint preceding range: "hello" + marked "ni" -> replace(0, 2, "HE") => "HElloni"
        let mut doc = TextDocumentModel::new();
        let mut queue = std::collections::VecDeque::new();
        let mut preedit = false;
        let mut buf = String::new();
        let ctx = egui::Context::default();
        run_egui_text_edit_queue(&ctx, &mut app, &mut buf, &mut preedit, &mut queue);

        queue.extend(doc.insert_text("hello"));
        queue.push_back(doc.set_marked_text(Some("ni"), (2, 2)));
        run_egui_text_edit_queue(&ctx, &mut app, &mut buf, &mut preedit, &mut queue);
        assert!(preedit);

        let cmds = doc.replace_range(0, 2, "HE");
        assert_eq!(
            cmds,
            vec![
                TextEditCommand::CommitText("ni".to_owned()),
                TextEditCommand::MoveCursor(-5),
                TextEditCommand::DeleteBackward,
                TextEditCommand::DeleteBackward,
                TextEditCommand::InsertText("HE".to_owned()),
            ]
        );
        assert_eq!(doc.text(), "HElloni");
        assert_eq!(doc.marked_range_utf16(), None);
        assert_eq!(doc.selection_utf16(), (2, 2));

        queue.extend(cmds);
        run_egui_text_edit_queue(&ctx, &mut app, &mut buf, &mut preedit, &mut queue);
        assert_eq!(buf, "HElloni");
        assert!(!preedit);

        // 2. Partial left overlap: "hello" + marked "ni" -> replace(4, 6, "X") => "hellXi"
        let mut doc2 = TextDocumentModel::new();
        let mut buf2 = String::new();
        let mut preedit2 = false;
        let ctx2 = egui::Context::default();
        run_egui_text_edit_queue(&ctx2, &mut app, &mut buf2, &mut preedit2, &mut queue);
        queue.extend(doc2.insert_text("hello"));
        queue.push_back(doc2.set_marked_text(Some("ni"), (2, 2)));
        run_egui_text_edit_queue(&ctx2, &mut app, &mut buf2, &mut preedit2, &mut queue);

        let cmds2 = doc2.replace_range(4, 6, "X");
        assert_eq!(doc2.text(), "hellXi");
        assert_eq!(doc2.marked_range_utf16(), None);
        queue.extend(cmds2);
        run_egui_text_edit_queue(&ctx2, &mut app, &mut buf2, &mut preedit2, &mut queue);
        assert_eq!(buf2, "hellXi");
        assert!(!preedit2);

        // 3. Strictly interior to marked: "hello" + marked "nihao" -> replace(7, 9, "X") => "helloniXo"
        let mut doc3 = TextDocumentModel::new();
        let mut buf3 = String::new();
        let mut preedit3 = false;
        let ctx3 = egui::Context::default();
        run_egui_text_edit_queue(&ctx3, &mut app, &mut buf3, &mut preedit3, &mut queue);
        queue.extend(doc3.insert_text("hello"));
        queue.push_back(doc3.set_marked_text(Some("nihao"), (5, 5)));
        run_egui_text_edit_queue(&ctx3, &mut app, &mut buf3, &mut preedit3, &mut queue);

        let cmds3 = doc3.replace_range(7, 9, "X");
        assert_eq!(doc3.text(), "helloniXo");
        assert_eq!(doc3.marked_range_utf16(), None);
        queue.extend(cmds3);
        run_egui_text_edit_queue(&ctx3, &mut app, &mut buf3, &mut preedit3, &mut queue);
        assert_eq!(buf3, "helloniXo");
        assert!(!preedit3);
    }

    // ---- iPad Studio UX v2, phase 1: the keyboard sees the whole field -------------------------

    #[test]
    fn mirrored_field_has_its_text_before_anything_is_typed_and_backspace_works() {
        let mut doc = TextDocumentModel::new();
        assert!(doc.sync_document("Lemon tare", (10, 10), false), "a newly focused field is news to the keyboard");
        assert!(doc.has_text(), "a field with a name in it is not empty");
        assert_eq!(doc.selection_utf16(), (10, 10));
        assert_eq!(doc.text_in_range(6, 10), "tare", "the keyboard can read the word before the caret");

        assert_eq!(doc.delete_backward(), vec![TextEditCommand::DeleteBackward]);
        assert_eq!(doc.text(), "Lemon tar");
        // The app has not drawn the frame that applies the delete yet: nothing to report.
        assert!(!doc.sync_document("Lemon tare", (10, 10), true));
        assert_eq!(doc.text(), "Lemon tar", "the app's older text does not undo what the keyboard just did");
        // The app caught up and agrees: still nothing to report.
        assert!(!doc.sync_document("Lemon tar", (9, 9), false));
    }

    #[test]
    fn typing_into_a_mirrored_field_never_reports_a_selection_change() {
        let mut doc = TextDocumentModel::new();
        assert!(doc.sync_document("Blue", (4, 4), false));
        let mut app_text = "Blue".to_string();
        let mut reports = 0;
        for typed in [" ", "L", "a", "g", "o", "o", "n", " ", "\u{1F600}"] {
            assert_eq!(doc.insert_text(typed), vec![TextEditCommand::InsertText(typed.to_string())]);
            let before = app_text.chars().count();
            reports += usize::from(doc.sync_document(&app_text, (before, before), true));
            app_text.push_str(typed);
            let after = app_text.chars().count();
            reports += usize::from(doc.sync_document(&app_text, (after, after), false));
            // The caret's place on screen moves with every letter; that is not a selection change.
            reports += usize::from(doc.sync_document(&app_text, (after, after), false));
        }
        assert_eq!(reports, 0, "selectionDidChange during typing throws away the keyboard's suggestions");
        assert_eq!(doc.text(), "Blue Lagoon \u{1F600}");
        let end = utf16_len(doc.text());
        assert_eq!(doc.selection_utf16(), (end, end), "characters outside the BMP count as two UTF-16 units");
    }

    #[test]
    fn a_caret_moved_in_the_app_is_reported_once_and_marked_text_is_left_alone() {
        let mut doc = TextDocumentModel::new();
        assert!(doc.sync_document("Lemon tare", (10, 10), false));
        assert!(doc.sync_document("Lemon tare", (5, 2), false), "the user dragged a selection in the field");
        assert_eq!(doc.selection_utf16(), (2, 5), "kept in order");
        assert!(!doc.sync_document("Lemon tare", (5, 2), false));

        let _ = doc.set_marked_text(Some("ni"), (2, 2));
        let marked = doc.text().to_string();
        assert!(!doc.sync_document("Lemon tare", (5, 5), false), "a composition in progress is the keyboard's");
        assert_eq!(doc.text(), marked);
    }

    #[test]
    fn moving_between_a_mirrored_field_and_the_page_caret_starts_afresh() {
        let mut doc = TextDocumentModel::new();
        assert!(doc.sync_document("Section name", (12, 12), false));
        // The dialog closes and the page's own caret takes the keyboard without a blur in between.
        assert!(doc.sync_from_platform("", true, true));
        assert_eq!(doc.text(), "", "the dialog's text is not the page's");
        // And back.
        assert!(doc.sync_document("Section name", (12, 12), false));
        assert_eq!(doc.text(), "Section name");
        // Blur empties it.
        assert!(doc.sync_from_platform("", false, true));
        assert!(!doc.has_text());
    }

    #[test]
    fn cursor_moves_for_an_egui_field_are_sent_in_one_frame() {
        let dir = nocturne_store::testing::TempDir::new("ios-unit-move-batch");
        let notebooks = dir.path().join("notebooks");
        let _ = std::fs::create_dir_all(&notebooks);
        let settings = nocturne_store::Settings::at(dir.path().join("settings.toml"));
        let Ok(session) = nocturne_engine::Session::new(&notebooks, settings) else {
            assert_eq!("session", "ok");
            return;
        };
        let mut app = nocturne_ui_egui::NocturneApp::new(session);
        // What `replaceRange:withText:` three letters back queues: moves, then the text, then moves.
        let mut queue = std::collections::VecDeque::from(vec![
            TextEditCommand::MoveCursor(-3),
            TextEditCommand::InsertText(" ".to_owned()),
            TextEditCommand::MoveCursor(2),
        ]);
        let mut preedit = false;
        let mut raw = egui::RawInput::default();
        let repaint = super::dispatch_pending_text_commands(&mut queue, true, &mut preedit, &mut app, &mut raw, || None);
        assert!(!repaint, "nothing is left for a later frame");
        assert!(queue.is_empty(), "the space is not held up behind the cursor moves: {queue:?}");
        let mut expected = Vec::new();
        for _ in 0..3 {
            super::push_key_press_release(&mut expected, egui::Key::ArrowLeft, egui::Modifiers::NONE);
        }
        expected.push(egui::Event::Text(" ".to_owned()));
        for _ in 0..2 {
            super::push_key_press_release(&mut expected, egui::Key::ArrowRight, egui::Modifiers::NONE);
        }
        assert_eq!(raw.events, expected);
    }

    #[test]
    fn the_page_title_is_typed_through_its_own_text_box() {
        let ctx = egui::Context::default();
        let page_rect = egui::Rect::from_min_max(egui::pos2(200.0, 120.0), egui::pos2(900.0, 720.0));
        let title_caret = egui::Rect::from_min_size(egui::pos2(240.0, 140.0), egui::vec2(2.0, 26.0));
        let ime_at_title = egui::Rect::from_min_size(egui::pos2(241.0, 141.0), egui::vec2(1.0, 24.0));
        // A block's caret in the same place still belongs to the page.
        assert!(!super::route_ime_to_egui(false, Some(ime_at_title), Some(title_caret), Some(page_rect), &ctx));
        // The title is an egui text box: it types its own letters, spaces included.
        assert!(super::route_ime_to_egui(true, Some(ime_at_title), Some(title_caret), Some(page_rect), &ctx));
        assert!(!super::route_ime_to_egui(true, None, Some(title_caret), Some(page_rect), &ctx), "no text box asked for the keyboard");
    }

    #[test]
    fn should_route_ime_to_egui_distinguishes_app_caret_from_external_widgets() {
        let ctx = egui::Context::default();
        let page_rect = egui::Rect::from_min_max(egui::pos2(200.0, 120.0), egui::pos2(900.0, 720.0));
        let caret_rect = egui::Rect::from_min_size(egui::pos2(240.0, 200.0), egui::vec2(2.0, 18.0));
        let ime_at_caret = egui::Rect::from_min_size(egui::pos2(241.0, 201.0), egui::vec2(1.0, 16.0));
        let ime_in_search = egui::Rect::from_min_size(egui::pos2(820.0, 24.0), egui::vec2(1.0, 16.0));
        let ime_in_dialog = egui::Rect::from_min_size(egui::pos2(500.0, 350.0), egui::vec2(1.0, 16.0));

        // 1. No IME output -> false.
        assert!(!super::should_route_ime_to_egui(None, Some(caret_rect), Some(page_rect), &ctx));

        // 2. No active NocturneApp caret -> true (dialogs / backstage / Draw / show_source).
        assert!(super::should_route_ime_to_egui(Some(ime_at_caret), None, Some(page_rect), &ctx));

        // 3. Steady-state NocturneApp block/title caret on Order::Background -> false.
        let mut out_bg = ctx.run_ui(
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1024.0, 768.0))), ..Default::default() },
            |ui| {
                let _ = ui.allocate_rect(page_rect, egui::Sense::click());
            },
        );
        out_bg.textures_delta.clear();
        assert!(!super::should_route_ime_to_egui(Some(ime_at_caret), Some(caret_rect), Some(page_rect), &ctx));

        // 4. Top-bar Search TextEdit outside page_rect even while ed.caret is still parked -> true.
        assert!(super::should_route_ime_to_egui(Some(ime_in_search), Some(caret_rect), Some(page_rect), &ctx));

        // 4b. Scrolled long page translates page_rect upward over the top bar; localized caret_rect
        // must still route Search/ribbon IME to egui instead of falling back to page_rect containment.
        let scrolled_page_rect = egui::Rect::from_min_max(egui::pos2(200.0, 5.0), egui::pos2(900.0, 605.0));
        let scrolled_caret = egui::Rect::from_min_size(egui::pos2(240.0, 80.0), egui::vec2(2.0, 18.0));
        assert!(super::should_route_ime_to_egui(Some(ime_in_search), Some(scrolled_caret), Some(scrolled_page_rect), &ctx));

        // 5. Fallback inside page_rect when caret_rect is page_rect -> false.
        assert!(!super::should_route_ime_to_egui(Some(ime_in_dialog), Some(page_rect), Some(page_rect), &ctx));

        // 6. Order::Middle dialog window covering ime_in_dialog -> true even if caret_rect is Some.
        for _ in 0..2 {
            let mut out_dlg = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1024.0, 768.0))),
                    ..Default::default()
                },
                |ui| {
                    egui::Window::new("Link").fixed_pos(egui::pos2(420.0, 300.0)).fixed_size(egui::vec2(260.0, 140.0)).show(ui.ctx(), |ui| {
                        ui.label("Dialog");
                    });
                },
            );
            out_dlg.textures_delta.clear();
        }
        assert!(super::should_route_ime_to_egui(Some(ime_in_dialog), Some(page_rect), Some(page_rect), &ctx));

        // 7. Unrelated non-text popup open elsewhere does not hijack localized caret on Order::Background,
        // while an Order::Foreground popup covering ime_rect still routes to egui.
        let popup_ctx = egui::Context::default();
        let popup_area_id = egui::Id::unique("test-menu-popup");
        let ime_in_popup = egui::Rect::from_min_size(egui::pos2(860.0, 44.0), egui::vec2(1.0, 16.0));
        let mut popup_rect = None;
        for frame in 0..4 {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1024.0, 768.0))),
                ..Default::default()
            };
            if frame == 1 {
                let btn_pos = egui::pos2(860.0, 16.0);
                raw.events.push(egui::Event::PointerMoved(btn_pos));
                raw.events.push(egui::Event::PointerButton {
                    pos: btn_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
                raw.events.push(egui::Event::PointerButton {
                    pos: btn_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut out_pop = popup_ctx.run_ui(raw, |ui| {
                let _ = ui.allocate_rect(page_rect, egui::Sense::click());
                let btn = ui.put(egui::Rect::from_min_size(egui::pos2(840.0, 4.0), egui::vec2(60.0, 24.0)), egui::Button::new("Theme"));
                egui::Popup::menu(&btn).id(popup_area_id).show(|ui| {
                    let resp = ui.allocate_exact_size(egui::vec2(120.0, 80.0), egui::Sense::click());
                    popup_rect = Some(resp.0);
                });
            });
            out_pop.textures_delta.clear();
        }
        assert!(popup_ctx.any_popup_open());
        assert!(!super::should_route_ime_to_egui(Some(ime_at_caret), Some(caret_rect), Some(page_rect), &popup_ctx));
        let popup_center = popup_rect.expect("popup rect rendered").center();
        let ime_over_popup = egui::Rect::from_center_size(popup_center, egui::vec2(2.0, 16.0));
        let _ = ime_in_popup;
        assert!(super::should_route_ime_to_egui(Some(ime_over_popup), Some(caret_rect), Some(page_rect), &popup_ctx));
    }

    fn touch_ev(id: u64, phase: egui::TouchPhase, pos: egui::Pos2, force: Option<f32>) -> egui::Event {
        egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(id), phase, pos, force }
    }

    #[test]
    fn keyboard_retries_a_refused_request_once_and_respects_dismissal() {
        use super::{ResponderFocusAction, resolve_responder_focus_action};
        let acquire = resolve_responder_focus_action(false, true, false, false, false);
        let idle = resolve_responder_focus_action(true, true, false, false, false);
        let retry = idle.with_retry(acquire.needs_retry(false), true, false);
        assert_eq!(retry, ResponderFocusAction::RetryFirstResponder);
        assert_eq!(idle.with_retry(retry.needs_retry(false), true, false), ResponderFocusAction::None);
        assert_eq!(idle.with_retry(acquire.needs_retry(true), true, false), ResponderFocusAction::None);
        assert_eq!(idle.with_retry(true, false, false), ResponderFocusAction::None);
        assert_eq!(idle.with_retry(true, true, true), ResponderFocusAction::None);
    }

    #[test]
    fn resolve_responder_focus_action_covers_focus_transitions_and_manual_dismiss_resummon() {
        use super::{ResponderFocusAction, resolve_responder_focus_action};

        // Entering focus acquires first responder.
        assert_eq!(resolve_responder_focus_action(false, true, false, false, false), ResponderFocusAction::BecomeFirstResponder);
        assert_eq!(resolve_responder_focus_action(false, true, true, false, true), ResponderFocusAction::None);
        assert_eq!(resolve_responder_focus_action(false, true, true, true, false), ResponderFocusAction::CycleFirstResponder);

        // Leaving focus or staying unfocused resigns if still first responder.
        assert_eq!(resolve_responder_focus_action(true, false, true, false, true), ResponderFocusAction::ResignFirstResponder);
        assert_eq!(resolve_responder_focus_action(true, false, false, false, false), ResponderFocusAction::None);
        assert_eq!(resolve_responder_focus_action(false, false, true, true, false), ResponderFocusAction::ResignFirstResponder);
        assert_eq!(resolve_responder_focus_action(false, false, false, true, false), ResponderFocusAction::None);

        // Staying focused without a tap NEVER fights user's manual keyboard dismiss.
        assert_eq!(resolve_responder_focus_action(true, true, false, false, false), ResponderFocusAction::None);
        assert_eq!(resolve_responder_focus_action(true, true, true, false, false), ResponderFocusAction::None);
        assert_eq!(resolve_responder_focus_action(true, true, true, false, true), ResponderFocusAction::None);

        // Staying focused WITH a tap after manual dismiss:
        // - UIKit resigned responder -> BecomeFirstResponder.
        assert_eq!(resolve_responder_focus_action(true, true, false, true, false), ResponderFocusAction::BecomeFirstResponder);
        // - UIKit kept responder while software keyboard hid -> CycleFirstResponder.
        assert_eq!(resolve_responder_focus_action(true, true, true, true, false), ResponderFocusAction::CycleFirstResponder);
        // - Software keyboard is already visible -> None (no keyboard bounce on caret repositioning).
        assert_eq!(resolve_responder_focus_action(true, true, true, true, true), ResponderFocusAction::None);
    }

    #[test]
    fn keyboard_resummon_tap_tracker_resummons_on_clean_tap_and_ignores_drags_long_press_multitouch_and_pencil() {
        use super::KeyboardResummonTapTracker;

        let page = Some(egui::Rect::from_min_max(egui::pos2(200.0, 120.0), egui::pos2(900.0, 720.0)));
        let caret = Some(egui::Rect::from_min_size(egui::pos2(260.0, 220.0), egui::vec2(2.0, 18.0)));
        let mut tracker = KeyboardResummonTapTracker::new();

        // 1. Clean single-finger tap inside page_rect triggers resummon once and consumes.
        let tap = egui::pos2(300.0, 260.0);
        tracker.observe_events(1.00, &[touch_ev(1, egui::TouchPhase::Start, tap, None)]);
        tracker.observe_events(1.06, &[touch_ev(1, egui::TouchPhase::Move, tap + egui::vec2(4.0, 3.0), None)]);
        tracker.observe_events(1.12, &[touch_ev(1, egui::TouchPhase::End, tap + egui::vec2(5.0, 3.0), None)]);
        assert!(tracker.take_resummon_request(true, caret, page, false));
        assert!(!tracker.take_resummon_request(true, caret, page, false), "completed tap must be consumed once");

        // 2. Tap on toolbar outside page_rect & caret does NOT re-summon.
        let toolbar = egui::pos2(60.0, 20.0);
        tracker.observe_events(2.00, &[touch_ev(2, egui::TouchPhase::Start, toolbar, None)]);
        tracker.observe_events(2.08, &[touch_ev(2, egui::TouchPhase::End, toolbar, None)]);
        assert!(!tracker.take_resummon_request(true, caret, page, false));

        // 3. Focused egui TextEdit (search/title/dialog): tap near caret re-summons, tap elsewhere does not.
        let search_caret = Some(egui::Rect::from_min_size(egui::pos2(760.0, 20.0), egui::vec2(2.0, 16.0)));
        tracker.observe_events(3.00, &[touch_ev(3, egui::TouchPhase::Start, egui::pos2(820.0, 24.0), None)]);
        tracker.observe_events(3.09, &[touch_ev(3, egui::TouchPhase::End, egui::pos2(820.0, 24.0), None)]);
        assert!(tracker.take_resummon_request(true, search_caret, page, true));

        tracker.observe_events(3.50, &[touch_ev(4, egui::TouchPhase::Start, egui::pos2(300.0, 400.0), None)]);
        tracker.observe_events(3.58, &[touch_ev(4, egui::TouchPhase::End, egui::pos2(300.0, 400.0), None)]);
        assert!(!tracker.take_resummon_request(true, search_caret, page, true));

        // 4. Drag exceeding drift threshold does NOT re-summon.
        tracker.observe_events(4.00, &[touch_ev(5, egui::TouchPhase::Start, tap, None)]);
        tracker.observe_events(4.08, &[touch_ev(5, egui::TouchPhase::Move, tap + egui::vec2(25.0, 0.0), None)]);
        tracker.observe_events(4.14, &[touch_ev(5, egui::TouchPhase::End, tap + egui::vec2(25.0, 0.0), None)]);
        assert!(!tracker.take_resummon_request(true, caret, page, false));

        // 5. Long press (>= RESUMMON_TAP_MAX_SECS) does NOT re-summon.
        tracker.observe_events(5.00, &[touch_ev(6, egui::TouchPhase::Start, tap, None)]);
        tracker.observe_events(5.55, &[touch_ev(6, egui::TouchPhase::End, tap, None)]);
        assert!(!tracker.take_resummon_request(true, caret, page, false));

        // 6. Cancelled touch (native pan/pinch or consumed long-press) does NOT re-summon.
        tracker.observe_events(6.00, &[touch_ev(7, egui::TouchPhase::Start, tap, None)]);
        tracker.observe_events(6.10, &[touch_ev(7, egui::TouchPhase::Cancel, tap, None)]);
        assert!(!tracker.take_resummon_request(true, caret, page, false));

        // 7. Two-finger tap (e.g. Undo) does NOT re-summon.
        tracker.observe_events(7.00, &[touch_ev(8, egui::TouchPhase::Start, tap, None)]);
        tracker.observe_events(7.02, &[touch_ev(9, egui::TouchPhase::Start, tap + egui::vec2(40.0, 0.0), None)]);
        tracker.observe_events(
            7.09,
            &[touch_ev(8, egui::TouchPhase::End, tap, None), touch_ev(9, egui::TouchPhase::End, tap + egui::vec2(40.0, 0.0), None)],
        );
        assert!(!tracker.take_resummon_request(true, caret, page, false));

        // 8. Apple Pencil tap (`force: Some(_)`) does NOT re-summon.
        tracker.observe_events(8.00, &[touch_ev(10, egui::TouchPhase::Start, tap, Some(0.4))]);
        tracker.observe_events(8.08, &[touch_ev(10, egui::TouchPhase::End, tap, Some(0.0))]);
        assert!(!tracker.take_resummon_request(true, caret, page, false));

        // 9. Unfocused state rejects and discards a pending tap.
        tracker.observe_events(9.00, &[touch_ev(11, egui::TouchPhase::Start, tap, None)]);
        tracker.observe_events(9.06, &[touch_ev(11, egui::TouchPhase::End, tap, None)]);
        assert!(!tracker.take_resummon_request(false, caret, page, false));
        assert!(!tracker.take_resummon_request(true, caret, page, false), "stale tap from unfocused frame must not leak");
    }

    #[test]
    fn zoom_factor_converts_caret_and_scribble_rects_between_egui_and_uikit_points() {
        use super::{
            caret_rect_in_uikit_points, egui_rect_to_uikit_points, indirect_scribble_target_rect_in_uikit_points, uikit_point_to_egui_points,
            uikit_rect_to_egui_points,
        };

        let egui_caret = [200.0, 100.0, 2.0, 18.0];
        let uikit_caret = [250.0, 125.0, 2.5, 22.5];
        assert_eq!(egui_rect_to_uikit_points(egui_caret, 1.25), Some(uikit_caret));
        assert_eq!(uikit_rect_to_egui_points(uikit_caret, 1.25), Some(egui_caret));
        assert_eq!(uikit_point_to_egui_points([250.0, 125.0], 1.25), Some([200.0, 100.0]));

        // `caret_rect_in_uikit_points` scales into UIKit points and enforces minimum UIKit dimensions.
        assert_eq!(caret_rect_in_uikit_points(Some([100.0, 80.0, 1.0, 10.0]), [0.0, 0.0, 1024.0, 768.0], 1.25), [125.0, 100.0, 2.0, 18.0]);
        assert_eq!(caret_rect_in_uikit_points(Some([100.0, 80.0, 4.0, 20.0]), [0.0, 0.0, 1024.0, 768.0], 1.5), [150.0, 120.0, 6.0, 30.0]);
        assert_eq!(caret_rect_in_uikit_points(None, [0.0, 0.0, 1024.0, 768.0], 1.25), [512.0, 192.0, 2.0, 18.0]);

        // `indirect_scribble_target_rect_in_uikit_points` scales caret before UIKit padding.
        assert_eq!(indirect_scribble_target_rect_in_uikit_points(Some([200.0, 100.0, 2.0, 18.0]), false, 1.25), None);
        assert_eq!(indirect_scribble_target_rect_in_uikit_points(Some([200.0, 100.0, 2.0, 18.0]), true, 1.25), Some([90.0, 77.0, 322.5, 118.5]));

        // Non-finite, zero, or negative zoom factors safely default to 1.0.
        for bad_zoom in [0.0, -1.25, f32::NAN, f32::INFINITY] {
            assert_eq!(egui_rect_to_uikit_points(egui_caret, bad_zoom), Some(egui_caret));
            assert_eq!(uikit_rect_to_egui_points(egui_caret, bad_zoom), Some(egui_caret));
            assert_eq!(uikit_point_to_egui_points([40.0, 80.0], bad_zoom), Some([40.0, 80.0]));
        }
        assert_eq!(egui_rect_to_uikit_points([f32::NAN, 0.0, 2.0, 18.0], 1.25), None);
        assert_eq!(egui_rect_to_uikit_points([0.0, 0.0, -2.0, 18.0], 1.25), None);
    }

    #[test]
    fn can_perform_edit_action_allows_copy_and_cut_for_held_ink_without_caret() {
        use super::{TextEditAction, can_perform_edit_action};

        // Lasso mode: no text focus, no text selection, ink is held, writable page.
        assert!(can_perform_edit_action(TextEditAction::Copy, false, false, true, true, false, false));
        assert!(can_perform_edit_action(TextEditAction::Cut, false, false, true, true, false, false));
        // Read-only page with held ink: Copy allowed, Cut refused.
        assert!(can_perform_edit_action(TextEditAction::Copy, false, false, true, false, false, false));
        assert!(!can_perform_edit_action(TextEditAction::Cut, false, false, true, false, false, false));
        // Neither text selection nor ink held: Copy/Cut refused.
        assert!(!can_perform_edit_action(TextEditAction::Copy, false, false, false, true, false, false));
        assert!(!can_perform_edit_action(TextEditAction::Cut, false, false, false, true, false, false));
        // Focused text selection still works normally.
        assert!(can_perform_edit_action(TextEditAction::Copy, true, true, false, true, true, false));
        assert!(can_perform_edit_action(TextEditAction::Paste, true, false, false, true, false, true));
    }
}
