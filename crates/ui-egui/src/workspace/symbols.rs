//! The per-device symbol palette inserts LaTeX into the current equation or page.

use egui::{Context, Id};
use serde::{Deserialize, Serialize};

use super::{Dialog, NocturneApp, Panel};
use crate::modal::{ButtonKind, Modal, touch_button};

#[path = "matrix.rs"]
mod matrix;

const SETTINGS_KEY: &str = "math_symbols_v1";
const MAX_FAVOURITES: usize = 48;
const MAX_RECENT: usize = 16;
const BUILT_IN: &[&str] = &[
    r"\alpha",
    r"\beta",
    r"\gamma",
    r"\delta",
    r"\epsilon",
    r"\lambda",
    r"\mu",
    r"\pi",
    r"\sigma",
    r"\phi",
    r"\omega",
    r"\Delta",
    r"\forall",
    r"\exists",
    r"\in",
    r"\notin",
    r"\subseteq",
    r"\varnothing",
    r"\cup",
    r"\cap",
    r"\land",
    r"\lor",
    r"\neg",
    r"\implies",
    r"\Leftrightarrow",
    r"\rightarrow",
    r"\mapsto",
    r"\leq",
    r"\geq",
    r"\neq",
    r"\approx",
    r"\equiv",
    r"\pm",
    r"\times",
    r"\cdot",
    r"\mathbb{R}",
    r"\mathbb{N}",
    r"\mathbb{Z}",
    r"\infty",
    r"\partial",
    r"\nabla",
    r"\sum",
    r"\prod",
    r"\int",
    r"\sqrt{}",
    r"\frac{}{}",
];

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Symbols {
    favourites: Vec<String>,
    recent: Vec<String>,
    #[serde(skip)]
    selected: String,
    #[serde(skip)]
    custom: String,
    #[serde(skip)]
    matrix: Option<matrix::Matrix>,
}

fn symbol_ok(tex: &str) -> bool {
    !tex.trim().is_empty() && tex.len() <= 128 && !tex.contains('$') && !tex.chars().any(char::is_control)
}

impl Symbols {
    pub(super) fn load(settings: &nocturne_store::Settings) -> Self {
        let mut state: Self = settings.get(SETTINGS_KEY).and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default();
        state.favourites.retain(|symbol| symbol_ok(symbol));
        state.favourites.truncate(MAX_FAVOURITES);
        state.recent.retain(|symbol| symbol_ok(symbol));
        state.recent.truncate(MAX_RECENT);
        state
    }

    pub(super) fn focused_text(&self, id: Id) -> Option<&str> {
        if let Some(matrix) = &self.matrix {
            return matrix.focused_text(id);
        }
        (id == Id::new("math-symbol-custom")).then_some(&self.custom)
    }

    fn remember(&mut self, symbol: String) {
        self.recent.retain(|value| value != &symbol);
        self.recent.insert(0, symbol);
        self.recent.truncate(MAX_RECENT);
    }
}

impl NocturneApp {
    pub(in crate::app) fn open_math_symbols(&mut self) {
        self.workspace.symbols.matrix = None;
        self.dialog = Some(Dialog::NotebookTools(Panel::Symbols));
    }

    pub(super) fn math_symbols_panel(&mut self, ctx: &Context) -> bool {
        if self.workspace.symbols.matrix.is_some() {
            return self.matrix_panel(ctx);
        }
        let writable = self.page_is_writable() && !self.show_source;
        let mut matrix = false;
        let tokens = self.tokens;
        let state = &mut self.workspace.symbols;
        let mut changed = false;
        let mut insert = None;
        let res =
            Modal::new("math-symbols", crate::tl_id!("ui.research.math_symbols")).width(525.0).max_height_fraction(0.94).show(ctx, &tokens, |ui| {
                ui.spacing_mut().interact_size.y = 44.0;
                matrix = touch_button(ui, crate::tl_id!("ui.research.matrix"), ButtonKind::Secondary, true, &tokens).clicked();
                for (label, values) in [
                    (crate::tl_id!("ui.research.symbol_favourites"), state.favourites.iter().map(String::as_str).collect::<Vec<_>>()),
                    (crate::tl_id!("ui.research.symbol_recent"), state.recent.iter().map(String::as_str).collect()),
                    (crate::tl_id!("ui.research.symbol_available"), BUILT_IN.to_vec()),
                ] {
                    if values.is_empty() {
                        continue;
                    }
                    ui.label(egui::RichText::new(label).strong());
                    ui.horizontal_wrapped(|ui| {
                        for value in values {
                            if ui.selectable_label(state.selected == value, egui::RichText::new(value).monospace()).clicked() {
                                state.selected = value.to_owned();
                            }
                        }
                    });
                }
                ui.separator();
                ui.label(crate::tl_id!("ui.research.symbol_custom"));
                ui.add(egui::TextEdit::singleline(&mut state.custom).id(Id::new("math-symbol-custom")).desired_width(f32::INFINITY).char_limit(128));
                if touch_button(ui, crate::tl_id!("ui.research.symbol_use_custom"), ButtonKind::Secondary, symbol_ok(&state.custom), &tokens)
                    .clicked()
                {
                    state.selected = state.custom.trim().to_owned();
                }
                if !state.selected.is_empty() {
                    crate::mathview::inline(ui, &state.selected, 22.0, tokens.text);
                    ui.label(egui::RichText::new(&state.selected).monospace());
                }
                let favourite = state.favourites.contains(&state.selected);
                let valid = symbol_ok(&state.selected) && crate::math_ocr::typesets(ui, &state.selected);
                ui.horizontal_wrapped(|ui| {
                    let label =
                        if favourite { crate::tl_id!("ui.research.symbol_unfavourite") } else { crate::tl_id!("ui.research.symbol_favourite") };
                    if touch_button(ui, label, ButtonKind::Secondary, favourite || valid && state.favourites.len() < MAX_FAVOURITES, &tokens)
                        .clicked()
                    {
                        if favourite {
                            state.favourites.retain(|value| value != &state.selected);
                        } else {
                            state.favourites.push(state.selected.clone());
                        }
                        changed = true;
                    }
                    if touch_button(ui, crate::tl_id!("ui.research.symbol_insert"), ButtonKind::Primary, writable && valid, &tokens).clicked() {
                        insert = Some(state.selected.clone());
                    }
                });
                if !state.selected.is_empty() && !valid {
                    ui.colored_label(tokens.warn, crate::tl_id!("ui.latex_not_typeset"));
                }
            });
        if matrix {
            self.open_matrix();
            return true;
        }
        if let Some(symbol) = &insert {
            state.remember(symbol.clone());
            changed = true;
        }
        if changed && serde_json::to_string(state).ok().is_none_or(|raw| self.session.settings.set(SETTINGS_KEY, &raw).is_err()) {
            self.complain(crate::tl_id!("ui.research.symbol_storage_error"));
        }
        if let Some(symbol) = insert {
            let in_math = self
                .editor
                .as_ref()
                .and_then(|ed| ed.caret.as_ref().and_then(|caret| ed.blocks.get(caret.block)))
                .is_some_and(|block| matches!(block, nocturne_formats::Block::MathBlock(_)));
            if in_math {
                // Separate TeX control words from any following letters.
                let separator =
                    if symbol.strip_prefix('\\').is_some_and(|command| command.bytes().all(|c| c.is_ascii_alphabetic())) { " " } else { "" };
                self.insert_in_page(&format!("{symbol}{separator}"));
            } else {
                self.insert_in_page(&format!("${symbol}$"));
            }
            return false;
        }
        !res.closed && !res.backdrop_clicked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_favourites_and_recent_symbols_survive_reopening() {
        let temp = nocturne_store::testing::TempDir::new("math-palette-settings");
        let settings = nocturne_store::Settings::at(temp.path().join("settings.toml"));
        let custom = r"\operatorname{curl}".to_owned();
        let mut state = Symbols { selected: custom.clone(), custom: custom.clone(), favourites: vec![custom.clone()], ..Symbols::default() };
        for number in 0..MAX_RECENT + 2 {
            state.remember(number.to_string());
        }
        state.remember(custom.clone());
        state.remember(custom.clone());
        settings.set(SETTINGS_KEY, &serde_json::to_string(&state).expect("serialize palette")).expect("save palette");
        let reopened = Symbols::load(&settings);
        assert_eq!(reopened.favourites, std::slice::from_ref(&custom));
        assert_eq!(reopened.recent.first(), Some(&custom));
        assert_eq!(reopened.recent.len(), MAX_RECENT);
        assert_eq!(reopened.recent.iter().filter(|symbol| *symbol == &custom).count(), 1);
        assert!(reopened.custom.is_empty());
    }
}
