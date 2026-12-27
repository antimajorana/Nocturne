//! The Quick Access Toolbar: Back, Forward, Undo and Redo in a strip of their own, the way
//! OneNote keeps them beside its title, and a small menu to choose which are shown, to put the
//! strip under the ribbon, or to hide it.
//!
//! Only what Nocturne can do is offered. OneNote's menu also lists Print, Print Preview,
//! Touch/Mouse Mode and More Commands; none of those exist here, so they are not listed.
//!
//! This module draws the strip and says which command was pressed; the window carries it out.
//! The choices (which buttons, above or below, hidden) are plain data in [`Config`] and are kept
//! in the settings file.

use crate::floating::{self, Glyph};
use crate::icons::Icon;
use crate::ribbon_icons::Mark;
use crate::theme::Tokens;
use egui::{Key, KeyboardShortcut, Modifiers, Sense, Ui, os::OperatingSystem, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Back,
    Forward,
    Undo,
    Redo,
}

impl Command {
    pub const ALL: [Command; 4] = [Command::Back, Command::Forward, Command::Undo, Command::Redo];

    pub fn label(self) -> &'static str {
        match self {
            Command::Back => "Back",
            Command::Forward => "Forward",
            Command::Undo => "Undo",
            Command::Redo => "Redo",
        }
    }

    pub(crate) fn shortcut(self, os: OperatingSystem) -> KeyboardShortcut {
        match self {
            Command::Back if os.is_mac() => KeyboardShortcut::new(Modifiers::COMMAND, Key::OpenBracket),
            Command::Forward if os.is_mac() => KeyboardShortcut::new(Modifiers::COMMAND, Key::CloseBracket),
            Command::Back => KeyboardShortcut::new(Modifiers::ALT, Key::ArrowLeft),
            Command::Forward => KeyboardShortcut::new(Modifiers::ALT, Key::ArrowRight),
            Command::Undo => KeyboardShortcut::new(Modifiers::COMMAND, Key::Z),
            Command::Redo if os.is_mac() => KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z),
            Command::Redo => KeyboardShortcut::new(Modifiers::COMMAND, Key::Y),
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Command::Back => Glyph::Mark(Mark::Back),
            Command::Forward => Glyph::Mark(Mark::Forward),
            Command::Undo => Glyph::Icon(Icon::Undo),
            Command::Redo => Glyph::Icon(Icon::Redo),
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    fn key(self) -> &'static str {
        match self {
            Command::Back => "qat_back",
            Command::Forward => "qat_forward",
            Command::Undo => "qat_undo",
            Command::Redo => "qat_redo",
        }
    }
}

const BELOW_KEY: &str = "qat_below";
const HIDDEN_KEY: &str = "qat_hidden";

/// What the person chose: which buttons, where the strip sits, whether it shows at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub show: [bool; 4],
    /// Under the ribbon instead of beside the title.
    pub below: bool,
    pub hidden: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { show: [true; 4], below: false, hidden: false }
    }
}

fn flag(value: Option<String>, default: bool) -> bool {
    match value.as_deref().map(str::trim) {
        Some("true") => true,
        Some("false") => false,
        _ => default,
    }
}

impl Config {
    /// Reads the choices from the settings, with `get` giving a setting's text. Anything not
    /// there, or not readable, is the default.
    pub fn load(get: impl Fn(&str) -> Option<String>) -> Config {
        let mut c = Config::default();
        for cmd in Command::ALL {
            c.show[cmd.index()] = flag(get(cmd.key()), true);
        }
        c.below = flag(get(BELOW_KEY), false);
        c.hidden = flag(get(HIDDEN_KEY), false);
        c
    }

    /// Writes the choices, with `set` keeping one setting.
    pub fn save(&self, mut set: impl FnMut(&str, &str)) {
        let text = |b: bool| if b { "true" } else { "false" };
        for cmd in Command::ALL {
            set(cmd.key(), text(self.show[cmd.index()]));
        }
        set(BELOW_KEY, text(self.below));
        set(HIDDEN_KEY, text(self.hidden));
    }

    pub fn shows(&self, cmd: Command) -> bool {
        self.show[cmd.index()]
    }
}

/// Which commands can be used right now. A button that cannot is drawn faint and does nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Enabled {
    pub back: bool,
    pub forward: bool,
    pub undo: bool,
    pub redo: bool,
}

impl Enabled {
    pub fn of(self, cmd: Command) -> bool {
        match cmd {
            Command::Back => self.back,
            Command::Forward => self.forward,
            Command::Undo => self.undo,
            Command::Redo => self.redo,
        }
    }
}

const BTN: f32 = 26.0;

/// Draws the strip in the layout it is given: the buttons that are shown, then the small arrow
/// that opens the menu. Returns the command that was pressed, if one was, and whether the menu
/// changed the [`Config`] (so the caller can keep it).
pub fn show(ui: &mut Ui, config: &mut Config, enabled: Enabled, t: &Tokens) -> (Option<Command>, bool) {
    let mut pressed = None;
    let mut changed = false;
    ui.spacing_mut().item_spacing.x = 1.0;
    if !config.hidden {
        for cmd in Command::ALL {
            if config.shows(cmd) && button(ui, cmd, enabled.of(cmd), t).clicked() && enabled.of(cmd) {
                pressed = Some(cmd);
            }
        }
    }
    // The arrow stays even when the strip is hidden, so it can be brought back.
    let arrow = customize_button(ui, t);
    // The popup floats above the app on its own elevated surface — never inherit `on_band()`
    // white text onto a light popup background.
    let popup_t = t.for_popup();
    egui::Popup::menu(&arrow).style(crate::theme::picker_popup_style(popup_t)).show(|ui| {
        ui.set_width(floating::MENU_W + 20.0);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.label(egui::RichText::new(crate::tl_id!("ui.customize_quick_access_toolbar")).strong().color(popup_t.strong));
        ui.add_space(4.0);
        for cmd in Command::ALL {
            if floating::menu_check_row(ui, config.shows(cmd), cmd.label(), &popup_t).clicked() {
                config.show[cmd.index()] = !config.shows(cmd);
                changed = true;
            }
        }
        floating::menu_separator(ui, &popup_t);
        let place = if config.below { crate::tl_id!("ui.quick_access_inline") } else { crate::tl_id!("ui.quick_access_separate") };
        if floating::menu_row(ui, None, place, &popup_t).clicked() {
            config.below = !config.below;
            changed = true;
        }
        let hide = if config.hidden { "Show Quick Access Toolbar" } else { "Hide Quick Access Toolbar" };
        if floating::menu_row(ui, None, hide, &popup_t).clicked() {
            config.hidden = !config.hidden;
            changed = true;
        }
    });
    (pressed, changed)
}

fn button(ui: &mut Ui, cmd: Command, enabled: bool, t: &Tokens) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(BTN, BTN), Sense::click());
    let painter = ui.painter_at(rect);
    if enabled && resp.hovered() {
        painter.rect_filled(rect, crate::theme::RADIUS_CONTROL, t.row_hover);
    }
    // A faint button: the same picture in the disabled colour.
    let mut faint = *t;
    faint.text = t.disabled;
    faint.accent = t.disabled;
    cmd.glyph().paint(&painter, egui::Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), if enabled { t } else { &faint });
    let name = crate::tl!(cmd.label()).to_string();
    let tip = format!("{name} ({})", ui.ctx().format_shortcut(&cmd.shortcut(ui.ctx().os())));
    resp.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name.clone()));
    resp.on_hover_text(tip)
}

/// The small arrow at the end of the strip, drawn as a triangle pointing down.
fn customize_button(ui: &mut Ui, t: &Tokens) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(18.0, BTN), Sense::click());
    let painter = ui.painter_at(rect);
    if resp.hovered() {
        painter.rect_filled(rect, crate::theme::RADIUS_CONTROL, t.row_hover);
    }
    let c = rect.center();
    painter.add(egui::Shape::convex_polygon(
        vec![egui::pos2(c.x - 4.0, c.y - 2.0), egui::pos2(c.x + 4.0, c.y - 2.0), egui::pos2(c.x, c.y + 2.5)],
        t.text,
        egui::Stroke::NONE,
    ));
    let label = crate::tl_id!("ui.customize_quick_access_toolbar");
    let said = label.to_string();
    resp.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &said));
    resp.on_hover_text(crate::tl_id!("ui.customize_quick_access_toolbar"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[test]
    fn nothing_saved_means_every_button_in_its_usual_place() {
        let c = Config::load(|_| None);
        assert_eq!(c, Config::default());
        assert!(c.show.iter().all(|s| *s) && !c.below && !c.hidden);
    }

    #[test]
    fn the_choices_are_kept_and_read_back() {
        let store = RefCell::new(HashMap::new());
        let chosen = Config { show: [true, true, false, true], below: true, hidden: false };
        chosen.save(|k, v| {
            store.borrow_mut().insert(k.to_string(), v.to_string());
        });
        let back = Config::load(|k| store.borrow().get(k).cloned());
        assert_eq!(back, chosen);
        assert_eq!(store.borrow().get("qat_undo").map(String::as_str), Some("false"));
    }

    #[test]
    fn a_setting_that_makes_no_sense_is_the_default() {
        let c = Config::load(|k| (k == "qat_back").then(|| "maybe".to_string()));
        assert!(c.shows(Command::Back), "unreadable means the default, which is shown");
    }

    #[test]
    fn every_command_has_a_name_and_its_own_setting() {
        let labels: std::collections::HashSet<&str> = Command::ALL.iter().map(|c| c.label()).collect();
        let keys: std::collections::HashSet<&str> = Command::ALL.iter().map(|c| c.key()).collect();
        assert_eq!((labels.len(), keys.len()), (4, 4));
        let on = Enabled { back: true, forward: false, undo: true, redo: false };
        assert!(on.of(Command::Back) && !on.of(Command::Forward) && on.of(Command::Undo) && !on.of(Command::Redo));
    }

    #[test]
    fn customize_popup_keeps_high_contrast_even_when_launched_from_the_band() {
        for theme in crate::theme::Theme::all() {
            let on_band = theme.tokens().on_band();
            let popup = on_band.for_popup();
            assert!(
                crate::theme::contrast(popup.text, popup.surface_elevated) >= 7.0,
                "{}: QAT popup text must remain readable on elevated surface",
                theme.label()
            );
            assert!(
                crate::theme::contrast(popup.strong, popup.surface_elevated) >= 7.0,
                "{}: QAT popup title must remain readable on elevated surface",
                theme.label()
            );
            assert!(crate::theme::contrast(popup.border, popup.surface_elevated) >= 3.0, "{}: QAT popup border must remain visible", theme.label());
            assert!(crate::theme::contrast(popup.text, popup.row_hover) >= 7.0, "{}: QAT popup hovered row must remain readable", theme.label());
            let ctx = egui::Context::default();
            ctx.set_visuals(theme.visuals());
            let mut cfg = Config::default();
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let _ = show(ui, &mut cfg, Enabled::default(), &on_band);
            });
            out.textures_delta.clear();
        }
    }
}
