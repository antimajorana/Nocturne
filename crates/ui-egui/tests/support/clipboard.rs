//! A test double for the system clipboard. It stands in for the platform clipboard behind the
//! `Board` boundary, so a test that uses it neither reads nor writes the clipboard the user
//! shares with other programs. This is the one exemption to the no-mocks rule (see `AGENTS.md`);
//! it lives here, in the test folder, and product code has no hook for it.

use nocturne_ui_egui::clipboard::{Board, Picture};
use std::sync::{Arc, Mutex};

/// An in-memory clipboard. Clones share one clipboard, so a test keeps one clone to put text on
/// it and gives the other to the app.
#[derive(Clone, Default)]
pub struct MemoryBoard(Arc<Mutex<Held>>);

#[derive(Default)]
struct Held {
    text: Option<String>,
    html: Option<String>,
    ink_png: Option<(Vec<u8>, u32, u32)>,
}

impl MemoryBoard {
    pub fn new() -> MemoryBoard {
        MemoryBoard::default()
    }

    /// The plain text on the clipboard now, empty if there is none.
    pub fn read_text(&self) -> String {
        self.0.lock().ok().and_then(|held| held.text.clone()).unwrap_or_default()
    }

    /// The rendered PNG image written by `set_ink`, if any.
    #[allow(dead_code)]
    pub fn read_ink_png(&self) -> Option<(Vec<u8>, u32, u32)> {
        self.0.lock().ok().and_then(|held| held.ink_png.clone())
    }

    /// Puts plain text on the clipboard, as another program would.
    pub fn put_text(&self, text: &str) {
        if let Ok(mut held) = self.0.lock() {
            held.text = Some(text.to_string());
            held.html = None;
            held.ink_png = None;
        }
    }
}

impl Board for MemoryBoard {
    fn text(&mut self) -> Option<String> {
        self.0.lock().ok().and_then(|held| held.text.clone()).filter(|text| !text.is_empty())
    }

    fn html(&mut self) -> Option<String> {
        self.0.lock().ok().and_then(|held| held.html.clone())
    }

    fn picture(&mut self) -> Option<Picture> {
        let (png, width, height) = self.read_ink_png()?;
        Some(Picture { png, width, height })
    }

    fn has_picture(&mut self) -> bool {
        self.0.lock().is_ok_and(|held| held.ink_png.is_some())
    }

    fn set_text(&mut self, text: &str) -> Result<(), String> {
        self.put_text(text);
        Ok(())
    }

    fn set_html(&mut self, html: &str, text: &str) -> Result<(), String> {
        if let Ok(mut held) = self.0.lock() {
            held.text = Some(text.to_string());
            held.html = Some(html.to_string());
            held.ink_png = None;
        }
        Ok(())
    }

    fn set_ink(&mut self, svg: &str, png: Option<&Picture>) -> Result<(), String> {
        if let Ok(mut held) = self.0.lock() {
            held.text = Some(svg.to_string());
            held.html = None;
            held.ink_png = png.map(|p| (p.png.clone(), p.width, p.height));
        }
        Ok(())
    }
}
