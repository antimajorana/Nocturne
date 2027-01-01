//! Preview a version before restoring it. The preview never writes to the live page.

use super::super::{params, path_str};
use super::{ButtonKind, Context, Modal, NocturneApp, Path, egui, stamp, tl_id, touch_button};
use crate::library_thumbs::{CachedThumb, normalize_drawing, paint_thumb_strokes};
use nocturne_store::page::{self, Version};

pub(in super::super) struct VersionView {
    id: String,
    created: String,
    title: String,
    text: String,
    includes_ink: bool,
    drawings: Vec<(String, Option<CachedThumb>)>,
}

impl VersionView {
    fn load(dir: &Path, version: &Version) -> Result<Self, String> {
        let preview = page::version_preview(dir, &version.id).map_err(|e| e.to_string())?;
        let page = preview.page;
        let blocks = nocturne_formats::boxes::read(page.format, &page.body).0;
        let mut text = String::new();
        for block in &blocks {
            let line = crate::pageedit::caret_text(block);
            if line.trim().is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.extend(line.chars().take(2400));
            if text.len() >= 2400 || line.chars().count() > 2400 {
                text.push('…');
                break;
            }
        }
        let drawings = preview
            .ink
            .into_iter()
            .map(|(name, svg)| {
                let thumb = nocturne_ink::svg::read(&svg).ok().map(|(drawing, _)| {
                    let (aspect, strokes) = normalize_drawing(&drawing);
                    CachedThumb {
                        title: String::new(),
                        paper: None,
                        page_colour: preview.page_colour,
                        aspect,
                        lines: Vec::new(),
                        strokes,
                        printout: None,
                        image_revision: 0,
                    }
                });
                (name, thumb)
            })
            .collect();
        Ok(Self { id: version.id.clone(), created: stamp(&version.created), title: page.title, text, includes_ink: preview.includes_ink, drawings })
    }

    fn show(&self, ui: &mut egui::Ui, t: &crate::theme::Tokens) {
        ui.strong(&self.title);
        ui.weak(&self.created);
        ui.label(if self.includes_ink { tl_id!("ui.recovery.includes_ink") } else { tl_id!("ui.recovery.legacy") });
        ui.separator();
        if !self.text.is_empty() {
            ui.label(&self.text);
        }
        for (name, drawing) in &self.drawings {
            ui.weak(name);
            if let Some(thumb) = drawing {
                let (clip, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 158.0), egui::Sense::hover());
                let t = crate::theme::paper_tokens(t, crate::app::folio::paper_colour(ui.ctx(), thumb.page_colour));
                ui.painter().rect_filled(clip, 8.0, t.editor);
                paint_thumb_strokes(&ui.painter_at(clip), clip.shrink(5.0), thumb, t.theme.mode.is_dark());
            } else {
                ui.colored_label(t.warn, tl_id!("ui.recovery.no_preview"));
            }
        }
        if self.drawings.is_empty() && self.includes_ink {
            ui.weak(tl_id!("ui.recovery.no_ink"));
        }
    }
}

impl NocturneApp {
    pub(in super::super) fn version_panel(
        &mut self,
        ctx: &Context,
        page: &Path,
        versions: &[Version],
        preview: &mut Option<Box<VersionView>>,
    ) -> bool {
        let t = self.tokens;
        let mut pick = None;
        let mut restore = false;
        let mut back = false;
        let mut close = false;
        let res = Modal::new("page-versions-modal", tl_id!("ui.page_versions_2"))
            .backdrop_id("page-versions-modal-backdrop")
            .width(494.0)
            .show_with_footer(
                ctx,
                &t,
                |ui| {
                    if let Some(view) = preview.as_ref() {
                        view.show(ui, &t);
                    } else if versions.is_empty() {
                        ui.weak(tl_id!("ui.no_saved_versions_yet_nocturne_keeps_a_copy_when_th_aa2e25acad"));
                    } else {
                        ui.label(tl_id!("ui.saved_copies_of_this_page"));
                        ui.add_space(6.0);
                        for version in versions {
                            ui.push_id(&version.id, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    if touch_button(ui, tl_id!("ui.recovery.preview"), ButtonKind::Secondary, true, &t).clicked() {
                                        pick = Some(version);
                                    }
                                    ui.vertical(|ui| {
                                        ui.label(stamp(&version.created));
                                        ui.weak(super::size(version.bytes));
                                    });
                                });
                            });
                        }
                    }
                    if self.status_is_error {
                        ui.colored_label(t.warn, &self.status);
                    }
                },
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if preview.is_some() {
                            back = touch_button(ui, tl_id!("ui.back"), ButtonKind::Secondary, true, &t).clicked();
                            restore = touch_button(ui, tl_id!("ui.restore"), ButtonKind::Primary, self.sync_job.is_none(), &t).clicked();
                        } else {
                            close = touch_button(ui, tl_id!("ui.close"), ButtonKind::Secondary, true, &t).clicked();
                        }
                    });
                },
            );
        if back {
            *preview = None;
        }
        if let Some(version) = pick {
            match VersionView::load(page, version) {
                Ok(view) => *preview = Some(Box::new(view)),
                Err(error) => self.complain(&error),
            }
        }
        if restore && let Some(view) = preview.as_ref() {
            self.save_now();
            if !self.is_dirty() && self.run("page.version.restore", &params(&[("path", &path_str(page)), ("id", &view.id)])).is_some() {
                self.library_grid.invalidate_page(page);
                self.recovery.mark_sync_pending(&self.session.settings);
                self.last_local_edit_at = Some(web_time::Instant::now());
                self.open_page(page);
                self.say(tl_id!("ui.restored_the_saved_page_version"));
                return false;
            }
        }
        !res.closed && !close
    }
}
