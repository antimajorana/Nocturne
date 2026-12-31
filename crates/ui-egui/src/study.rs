//! Study covers are local view state. They use page coordinates, like ink, so
//! panning, scrolling or zooming keeps a cover over the selected derivation step.

use super::*;
use crate::{modal, tl_id};
use ::std::collections::BTreeMap;
use egui::{Pos2, Rect};
use serde::{Deserialize, Serialize};

const SETTINGS_KEY: &str = "study_covers";
const MAX_STEPS: usize = 100;
const MAX_SETTINGS_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
struct Cover([f32; 4]);

impl Cover {
    fn from_screen(screen: Rect, origin: Pos2, zoom: f32) -> Option<Self> {
        if screen.width() < 5.0 || screen.height() < 5.0 || !zoom.is_finite() || zoom <= 0. {
            return None;
        }
        let start = (screen.min - origin) / zoom;
        let end = (screen.max - origin) / zoom;
        let cover = Self([start.x, start.y, end.x, end.y]);
        cover.valid().then_some(cover)
    }

    fn valid(self) -> bool {
        let [x0, y0, x1, y1] = self.0;
        self.0.iter().all(|value| value.is_finite() && value.abs() <= 1.0e6) && x0 < x1 && y0 < y1
    }

    fn screen(self, origin: Pos2, zoom: f32) -> Rect {
        let [x0, y0, x1, y1] = self.0;
        Rect::from_min_max(origin + vec2(x0, y0) * zoom, origin + vec2(x1, y1) * zoom)
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
struct Deck {
    covers: Vec<Cover>,
    revealed: usize,
}

impl Deck {
    fn load_all(settings: &nocturne_store::Settings) -> BTreeMap<String, Self> {
        settings
            .get(SETTINGS_KEY)
            .filter(|value| value.len() <= MAX_SETTINGS_BYTES)
            .and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_default()
    }

    fn load(settings: &nocturne_store::Settings, id: &str) -> Self {
        let mut deck = Self::load_all(settings).remove(id).unwrap_or_default();
        deck.covers.retain(|cover| cover.valid());
        deck.covers.truncate(MAX_STEPS);
        deck.revealed = deck.revealed.min(deck.covers.len());
        deck
    }

    fn save(&self, settings: &nocturne_store::Settings, id: &str) -> Result<(), nocturne_store::StoreError> {
        let mut all = Self::load_all(settings);
        if self.covers.is_empty() {
            all.remove(id);
        } else {
            all.insert(id.to_owned(), self.clone());
        }
        let data = serde_json::to_string(&all).map_err(|error| nocturne_store::StoreError::invalid(error.to_string()))?;
        if data.len() > MAX_SETTINGS_BYTES {
            return Err(nocturne_store::StoreError::invalid("the study cover index is full"));
        }
        settings.set(SETTINGS_KEY, &data)
    }

    fn reveal(&mut self) {
        self.revealed = (self.revealed + 1).min(self.covers.len());
    }

    fn hidden(&self) -> impl Iterator<Item = &Cover> {
        self.covers.iter().skip(self.revealed)
    }
}

#[derive(Default)]
pub(super) struct Study {
    page: Option<PathBuf>,
    id: String,
    deck: Deck,
    marking: bool,
    drag: Option<Pos2>,
}

impl Study {
    pub(super) fn active(&self) -> bool {
        self.page.is_some()
    }

    pub(super) fn marking(&self) -> bool {
        self.marking
    }

    fn apply(&mut self, settings: &nocturne_store::Settings, after: Deck) -> Result<(), nocturne_store::StoreError> {
        if after != self.deck {
            after.save(settings, &self.id)?;
            self.deck = after;
        }
        Ok(())
    }

    pub(super) fn paint(&mut self, ctx: &Context, view: Rect, origin: Pos2, scale: f32, tokens: &Tokens, blocked: bool) -> Option<[f32; 4]> {
        // The middle-order ink layer is drawn after the paper, so the covers go above both.
        // The paint-only area doesn't absorb the canvas scroll/pinch gestures.
        let mut selected = None;
        let selecting = self.marking && !blocked;
        egui::Area::new(Id::new("study-covers")).fixed_pos(view.min).movable(false).interactable(selecting).order(egui::Order::Foreground).show(
            ctx,
            |ui| {
                ui.set_clip_rect(view);
                let response = ui.allocate_rect(view, if selecting { egui::Sense::drag() } else { egui::Sense::hover() });
                let paint = ui.painter();
                let surface = crate::theme::mix(tokens.surface_elevated, tokens.accent, 0.08);
                let frame = crate::theme::mix(tokens.border, tokens.accent, 0.38);
                for (offset, cover) in self.deck.hidden().enumerate() {
                    let rect = cover.screen(origin, scale);
                    if !rect.intersects(view) {
                        continue;
                    }
                    paint.rect_filled(rect, 7.0, surface);
                    paint.rect_stroke(rect, 7.0, egui::Stroke::new(1.0, frame), egui::StrokeKind::Inside);
                    if rect.height() >= 20.0 && rect.width() >= 36.0 {
                        let n = self.deck.revealed + offset + 1;
                        let center = egui::pos2(rect.center().x.clamp(view.min.x + 16.0, view.max.x.max(view.min.x + 32.0) - 16.0), rect.center().y);
                        if rect.contains(center) {
                            paint.text(center, egui::Align2::CENTER_CENTER, n.to_string(), egui::FontId::proportional(14.0), tokens.accent_text);
                        }
                    }
                }
                if selecting && response.drag_started() {
                    self.drag = ui.input(|input| input.pointer.press_origin());
                }
                if selecting && let (Some(start), Some(end)) = (self.drag, response.interact_pointer_pos()) {
                    let area = Rect::from_two_pos(start, end).intersect(view);
                    if area.is_positive() {
                        paint.rect_filled(area, 7.0, surface.gamma_multiply(0.7));
                        paint.rect_stroke(area, 7.0, egui::Stroke::new(1.0, tokens.accent), egui::StrokeKind::Inside);
                    }
                    if response.drag_stopped() {
                        selected = Cover::from_screen(area, origin, scale).map(|cover| cover.0);
                    }
                }
                if response.drag_stopped() {
                    self.drag = None;
                }
            },
        );
        selected
    }
}

impl NocturneApp {
    pub(super) fn study_mode(&mut self, action: &str) -> bool {
        if action == "exit" {
            self.study = Study::default();
            return true;
        }
        let Some(ed) = self.editor.as_ref().filter(|ed| !self.show_source && ed.writable && self.scratchpad.is_none()) else {
            self.say(tl_id!("ui.open_a_page_first"));
            return false;
        };
        if self.study.page.as_ref() != Some(&ed.dir) {
            let Some(node) = nocturne_store::tree::read_node(&ed.dir).filter(|node| !node.id.is_empty()) else { return false };
            self.study =
                Study { page: Some(ed.dir.clone()), id: node.id.clone(), deck: Deck::load(&self.session.settings, &node.id), ..Study::default() };
        }
        let mut after = self.study.deck.clone();
        match action {
            "open" => {}
            "cover" => {
                if after.covers.len() >= MAX_STEPS {
                    self.say(tl_id!("ui.paper.study_limit"));
                    return false;
                }
                self.study.marking = !self.study.marking;
                self.study.drag = None;
            }
            "reveal" => after.reveal(),
            "reset" => after.revealed = 0,
            "remove" => {
                after.covers.pop();
                after.revealed = after.revealed.min(after.covers.len());
            }
            _ => return false,
        }
        if let Err(error) = self.study.apply(&self.session.settings, after) {
            self.fail(&error.into());
            return false;
        }
        true
    }

    pub(super) fn study_toolbar(&mut self, ui: &mut Ui) {
        if self.study.page.as_ref() != self.editor.as_ref().map(|ed| &ed.dir) || self.show_source || self.scratchpad.is_some() {
            self.study = Study::default();
        }
        if !self.study.active() {
            return;
        }
        let tokens = self.tokens;
        let mut action = None;
        egui::Frame::NONE.fill(tokens.panel).inner_margin(6.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let ready = self.study.deck.covers.len();
                let revealed = self.study.deck.revealed;
                ui.label(egui::RichText::new(tl_id!("ui.paper.study_mode")).strong());
                if modal::touch_button(
                    ui,
                    if self.study.marking { tl_id!("ui.cancel") } else { tl_id!("ui.paper.study_cover") },
                    modal::ButtonKind::Secondary,
                    self.study.marking || ready < MAX_STEPS,
                    &tokens,
                )
                .clicked()
                {
                    action = Some("cover");
                }
                for (id, label, enabled) in [
                    ("reveal", tl_id!("ui.paper.study_reveal"), revealed < ready),
                    ("reset", tl_id!("ui.paper.study_reset"), revealed > 0),
                    ("remove", tl_id!("ui.paper.study_remove"), ready > 0),
                    ("exit", tl_id!("ui.paper.study_done"), true),
                ] {
                    let kind = if id == "reveal" { modal::ButtonKind::Primary } else { modal::ButtonKind::Secondary };
                    if modal::touch_button(ui, label, kind, enabled && !self.study.marking || id == "exit", &tokens).clicked() {
                        action = Some(id);
                    }
                }
            });
            if self.study.marking {
                ui.label(tl_id!("ui.paper.study_drag"));
            } else if !self.study.deck.covers.is_empty() {
                ui.label(crate::i18n::format_message_id(
                    "ui.paper.study_progress",
                    &[("revealed", &self.study.deck.revealed.to_string()), ("total", &self.study.deck.covers.len().to_string())],
                ));
            }
        });
        if self.dialog.is_none() && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            action = Some(if self.study.marking { "cover" } else { "exit" });
        }
        if let Some(action) = action {
            self.study_mode(action);
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn add_study_cover(&mut self, cover: [f32; 4]) {
        let mut after = self.study.deck.clone();
        if after.covers.len() >= MAX_STEPS {
            return;
        }
        after.covers.push(Cover(cover));
        match self.study.apply(&self.session.settings, after) {
            Ok(()) => self.study.marking = false,
            Err(error) => self.fail(&error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_store::{page, testing::TempDir};

    #[test]
    fn study_steps_reveal_in_order_and_stay_out_of_the_note() {
        let temp = TempDir::new("local-study-covers");
        let settings = nocturne_store::Settings::at(temp.path().join("settings.toml"));
        let mut session = Session::new(&temp.path().join("notebooks"), settings).expect("session");
        let note = nocturne_engine::sample::create_sample(&mut session, None).expect("sample notebook").md_page;
        let id = nocturne_store::tree::read_node(&note).expect("note metadata").id;
        let original = page::load_page(&note).expect("original note");
        let first = Cover([10., 20., 80., 65.]);
        let second = Cover([10., 80., 95., 145.]);
        let mut deck = Deck { covers: vec![first, second], revealed: 0 };
        deck.save(&session.settings, &id).expect("save local covers");
        deck.reveal();
        deck.save(&session.settings, &id).expect("save review progress");
        let reloaded = Deck::load(&session.settings, &id);
        assert_eq!(reloaded.hidden().copied().collect::<Vec<_>>(), vec![second]);
        assert_eq!(page::load_page(&note).expect("unchanged note"), original);
        let origin = egui::pos2(200., 100.);
        assert_eq!(Cover::from_screen(second.screen(origin, 2.), origin, 2.), Some(second));
    }
}
