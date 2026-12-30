//! Touch shortcuts for hosts without UIKit's native recognizers. Only fingers
//! that start on unobstructed paper take part. Never reinterpret a pen or a
//! moving pinch as a history tap on release.
use egui::{Event, Pos2, Rect, TouchId, TouchPhase};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Shortcut {
    Undo,
    Redo,
    Navigate(bool),
}

#[derive(Default)]
pub(super) struct Tracker {
    active: Vec<(TouchId, Pos2)>,
    started: f64,
    peak: usize,
    invalid: bool,
    releasing: bool,
    edge: Option<bool>,
}

#[derive(Default)]
pub(super) struct Outcome {
    pub shortcut: Option<Shortcut>,
    pub reserve_pan: bool,
}

impl Tracker {
    pub fn update(&mut self, now: f64, events: &[Event], view: Rect, taps: bool, edges: [bool; 2], on_paper: impl Fn(Pos2) -> bool) -> Outcome {
        let mut out = Outcome::default();
        for event in events {
            let Event::Touch { id, phase, pos, force, .. } = *event else { continue };
            if force.is_some() || !pos.is_finite() || phase == TouchPhase::Cancel {
                *self = Self::default();
                return Outcome::default();
            }
            if phase == TouchPhase::Start {
                if self.active.is_empty() {
                    *self = Self::default();
                    self.started = now;
                    self.edge = if edges[0] && pos.x - view.left() <= 28.0 {
                        Some(false)
                    } else if edges[1] && view.right() - pos.x <= 28.0 {
                        Some(true)
                    } else {
                        None
                    };
                } else {
                    self.edge = None;
                }
                self.invalid |= self.releasing || !on_paper(pos) || self.active.iter().any(|(i, _)| *i == id);
                if self.invalid {
                    self.edge = None;
                }
                self.active.push((id, pos));
                self.peak = self.peak.max(self.active.len());
                continue;
            }
            let Some(index) = self.active.iter().position(|(i, _)| *i == id) else {
                self.invalid = true;
                self.edge = None;
                continue;
            };
            let delta = pos - self.active[index].1;
            let age = now - self.started;
            if let Some(forward) = self.edge {
                let inward = if forward { -delta.x } else { delta.x };
                if age > 0.8 || inward < -10.0 || delta.y.abs() > 14.0_f32.max(inward * 0.5) {
                    self.edge = None;
                } else if inward > 8.0 {
                    out.reserve_pan = true;
                    if phase == TouchPhase::End && inward >= 72.0 && edges[usize::from(forward)] {
                        out.shortcut = Some(Shortcut::Navigate(forward));
                    }
                }
            }
            self.invalid |= age > 0.32 || delta.length() > crate::touch_ux::TOUCH_CLICK_SLOP_PTS;
            if phase == TouchPhase::End {
                self.releasing = true;
                self.active.swap_remove(index);
                if self.active.is_empty() {
                    if !self.invalid && taps {
                        match self.peak {
                            2 => out.shortcut = Some(Shortcut::Undo),
                            3 => out.shortcut = Some(Shortcut::Redo),
                            _ => {}
                        }
                    }
                    *self = Self::default();
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TouchPhase::{Cancel, End, Move, Start};
    use egui::{TouchDeviceId, pos2};
    fn finger(id: u64, phase: TouchPhase, x: f32) -> Event {
        Event::Touch { device_id: TouchDeviceId(1), id: TouchId(id), force: None, phase, pos: pos2(x, 200.0) }
    }
    fn feed(t: &mut Tracker, time: f64, e: &[Event]) -> Outcome {
        t.update(time, e, Rect::from_min_max(pos2(0., 0.), pos2(800., 500.)), true, [true, true], |p| p.x < 795.)
    }
    #[test]
    fn history_taps_wait_for_the_last_finger_and_cancel_on_motion_or_pause() {
        let mut t = Tracker::default();
        for (n, expected) in [(2, Some(Shortcut::Undo)), (3, Some(Shortcut::Redo)), (4, None)] {
            for id in 1..=n {
                assert_eq!(feed(&mut t, 0., &[finger(id, Start, 200.)]).shortcut, None);
            }
            for id in 1..n {
                assert_eq!(feed(&mut t, 0.12, &[finger(id, End, 203.)]).shortcut, None);
            }
            assert_eq!(feed(&mut t, 0.14, &[finger(n, End, 200.)]).shortcut, expected);
        }
        for (event, time) in [(finger(1, Move, 260.), 0.1), (finger(1, Move, 200.), 0.7), (finger(1, Cancel, 200.), 0.1)] {
            feed(&mut t, 0., &[finger(1, Start, 200.), finger(2, Start, 250.)]);
            assert_eq!(feed(&mut t, time, &[event, finger(1, End, 200.), finger(2, End, 250.)]).shortcut, None);
        }
    }
    #[test]
    fn swipes_must_start_near_an_unobstructed_edge_and_move_inwards() {
        for (from, to, target) in [(9., 120., Some(false)), (793., 625., Some(true)), (799., 600., None), (400., 250., None), (14., 62., None)] {
            let mut t = Tracker::default();
            let out = feed(&mut t, 0., &[finger(0, Start, from), finger(0, Move, to), finger(0, End, to)]);
            assert_eq!(out.shortcut, target.map(Shortcut::Navigate));
            if target.is_some() {
                assert!(out.reserve_pan);
            }
        }
    }
}
