//! The context menu for an image: "Save picture as...", and Rotate and Flip (issue #273).
//!
//! Opened when an image in the note is right-clicked.

use crate::floating::{self, Glyph};
use crate::icons::Icon;
use crate::ribbon::Act;
use crate::theme::Tokens;
use egui::Ui;
use std::path::{Path, PathBuf};

/// Where the menu is open and for which image source.
pub fn state(ctx: &egui::Context) -> Option<(egui::Pos2, String)> {
    ctx.data(|d| d.get_temp::<(egui::Pos2, String)>(id()))
}

pub fn id() -> egui::Id {
    egui::Id::new("image-menu")
}

/// Bind menu actions to this exact occurrence. The same file can appear
/// multiple times on one page. Discard any previous in-progress angle.
pub(crate) fn open(ctx: &egui::Context, at: egui::Pos2, src: String, block: usize) {
    ctx.data_mut(|d| {
        d.insert_temp(id().with("block"), block);
        d.insert_temp(id().with("angle"), 0_i16);
        d.insert_temp(id(), (at, src));
    });
    ctx.request_repaint();
}

/// Validates that `src` is a safe path within `page_dir/assets/` and reads the original file bytes
/// without re-encoding. Returns the resolved file path on disk, default file name, and raw bytes.
pub fn validate_and_read_image(page_dir: &Path, src: &str) -> Result<(PathBuf, String, Vec<u8>), std::io::Error> {
    let rel = src.strip_prefix("assets/").ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path must begin with assets/"))?;
    if rel.is_empty() || rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid path"));
    }
    let assets = page_dir.join("assets");
    let source_path = assets.join(rel);
    #[cfg(not(target_arch = "wasm32"))]
    if !assets.symlink_metadata()?.is_dir()
        || !source_path.symlink_metadata()?.is_file()
        || !source_path.canonicalize()?.starts_with(assets.canonicalize()?)
    {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid image location"));
    }
    let bytes = std::fs::read(&source_path)?;
    let default_name = Path::new(rel).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "picture.png".to_owned());
    Ok((source_path, default_name, bytes))
}

/// Draws the image context menu when an image has been right-clicked, and puts what was picked
/// into `acts`.
pub fn show(ui: &mut Ui, body: egui::Rect, acts: &mut Vec<Act>, t: &Tokens) {
    if crate::containers::took_right_click(ui.ctx()) {
        ui.data_mut(|d| d.remove::<(egui::Pos2, String)>(id()));
        return;
    }
    let pointer = ui.ctx().pointer_latest_pos();
    let opened_now = ui.input(|i| i.pointer.secondary_clicked());
    if opened_now {
        let rendered_images = ui.data(|d| d.get_temp::<Vec<crate::preview::RenderedImage>>(crate::preview::rendered_images_id())).unwrap_or_default();
        let hit_image = pointer.filter(|p| body.contains(*p)).and_then(|p| rendered_images.iter().rev().find(|img| img.rect.contains(p)).cloned());

        if let Some(hit) = hit_image {
            let at = pointer.unwrap_or(hit.rect.min);
            log::debug!("image menu: right-clicked at {:?} on {:?}", at, hit.src);
            open(ui.ctx(), at, hit.src, hit.block);
            crate::containers::claim_right_click(ui.ctx());
        } else {
            ui.data_mut(|d| d.remove::<(egui::Pos2, String)>(id()));
        }
    }
    let Some((at, src)) = state(ui.ctx()) else { return };

    let block = ui.data(|d| d.get_temp::<usize>(id().with("block")));
    let turn = |how| match block {
        Some(i) => Act::TurnPictureAt(i, src.clone(), how),
        None => Act::TurnPicture(src.clone(), how),
    };
    let mut picked = false;
    let area = egui::Area::new(id().with("area"))
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                let screen = ui.ctx().content_rect().size();
                ui.set_width((screen.x - 26.).clamp(150., floating::MENU_W));
                egui::ScrollArea::vertical().max_height((screen.y - 28.).max(44.)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    if floating::menu_row(ui, Some(Glyph::Icon(Icon::Picture)), crate::tl_id!("ui.save_picture_as"), t).clicked() {
                        acts.push(Act::SavePictureAs(src.clone()));
                        picked = true;
                    }
                    ui.separator();
                    for (glyph, label, how) in [
                        (Some(Glyph::Icon(Icon::Redo)), crate::tl_id!("ui.rotate_right_90"), crate::turn::Turn::Right),
                        (Some(Glyph::Icon(Icon::Undo)), crate::tl_id!("ui.rotate_left_90"), crate::turn::Turn::Left),
                        (None, crate::tl_id!("ui.flip_horizontal"), crate::turn::Turn::FlipHorizontal),
                        (None, crate::tl_id!("ui.flip_vertical"), crate::turn::Turn::FlipVertical),
                    ] {
                        if floating::menu_row(ui, glyph, label, t).clicked() {
                            acts.push(turn(how));
                            picked = true;
                        }
                    }
                    ui.separator();
                    ui.label(crate::tl_id!("ui.rotation_angle"));
                    let mut angle = ui.data(|d| d.get_temp::<i16>(id().with("angle")).unwrap_or_default());
                    ui.spacing_mut().interact_size.y = 44.;
                    ui.spacing_mut().slider_width = (ui.available_width() - 68.).max(60.);
                    let slider = ui.add(egui::Slider::new(&mut angle, -180..=180).suffix("°"));
                    slider.widget_info(|| egui::WidgetInfo::slider(true, f64::from(angle), crate::tl_id!("ui.rotation_angle")));
                    ui.data_mut(|d| d.insert_temp(id().with("angle"), angle));
                    ui.add_enabled_ui(angle != 0, |ui| {
                        if ui
                            .add_sized(egui::vec2(ui.available_width(), 44.), egui::Button::new(crate::tl_id!("ui.rotate_apply")).corner_radius(10))
                            .clicked()
                        {
                            acts.push(turn(crate::turn::Turn::Angle(angle)));
                            picked = true;
                        }
                    });
                });
            });
        })
        .response;

    let out = floating::pressed_outside(ui, opened_now, |p| area.rect.contains(p));
    if picked || out || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        ui.data_mut(|d| d.remove::<(egui::Pos2, String)>(id()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_validate_and_read_image_success() {
        let t = nocturne_store::testing::TempDir::new("imgmenu-valid");
        let page_dir = t.path();
        let assets_dir = page_dir.join("assets");
        fs::create_dir_all(&assets_dir).expect("create assets dir");

        let original_data = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR_raw_test_data";
        let img_path = assets_dir.join("photo.png");
        fs::write(&img_path, original_data).expect("write test image");

        let (resolved_path, name, bytes) = validate_and_read_image(page_dir, "assets/photo.png").expect("validate image");
        assert_eq!(resolved_path, img_path);
        assert_eq!(name, "photo.png");
        assert_eq!(bytes, original_data);
    }

    #[test]
    fn test_validate_and_read_image_rejects_unsafe_paths() {
        let t = nocturne_store::testing::TempDir::new("imgmenu-unsafe");
        let page_dir = t.path();

        assert!(validate_and_read_image(page_dir, "assets/../outside.png").is_err());
        assert!(validate_and_read_image(page_dir, "assets/sub\\nested.png").is_err());
        assert!(validate_and_read_image(page_dir, "assets//root.png").is_err());
        assert!(validate_and_read_image(page_dir, "assets/").is_err());
        assert!(validate_and_read_image(page_dir, "not_assets/pic.png").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn test_validate_and_read_image_rejects_linked_images_and_folders() {
        use std::os::unix::fs::symlink;
        let temp = nocturne_store::testing::TempDir::new("imgmenu-links");
        let page = temp.path();
        let assets = page.join("assets");
        let original = page.join("private.png");
        fs::write(&original, b"private").expect("file");
        fs::create_dir(&assets).expect("folder");
        symlink(original, assets.join("linked.png")).expect("link");
        symlink(page, assets.join("dir")).expect("link");
        assert!(validate_and_read_image(page, "assets/linked.png").is_err());
        assert!(validate_and_read_image(page, "assets/dir/private.png").is_err());
        let other = page.join("other");
        fs::create_dir(&other).expect("other page");
        symlink(page, other.join("assets")).expect("link");
        assert!(validate_and_read_image(&other, "assets/private.png").is_err());
    }

    #[test]
    fn test_validate_and_read_image_missing_file_fails() {
        let t = nocturne_store::testing::TempDir::new("imgmenu-missing");
        let page_dir = t.path();
        let res = validate_and_read_image(page_dir, "assets/missing.png");
        assert!(res.is_err());
        assert_eq!(res.err().map(|e| e.kind()), Some(std::io::ErrorKind::NotFound));
    }

    #[test]
    fn test_image_menu_opens_on_image_right_click_and_claims() {
        let ctx = egui::Context::default();
        crate::fonts::install_once(&ctx);
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let body = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));

        let mut acts = Vec::new();
        let pos = egui::pos2(150.0, 150.0);
        let mut raw_input = egui::RawInput::default();
        raw_input.events.push(egui::Event::PointerMoved(pos));
        raw_input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        raw_input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });

        let mut claimed = false;
        let mut frame = ctx.run_ui(raw_input, |ui| {
            crate::preview::record_rendered_image(
                ui.ctx(),
                0,
                egui::Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(200.0, 150.0)),
                "assets/sample.png",
            );
            show(ui, body, &mut acts, &tokens);
            claimed = crate::containers::took_right_click(ui.ctx());
        });
        frame.textures_delta.clear();

        assert!(claimed);
        let open_state = state(&ctx);
        assert!(open_state.is_some());
        let (pos, src) = open_state.expect("open state");
        assert_eq!(pos, egui::pos2(150.0, 150.0));
        assert_eq!(src, "assets/sample.png");
    }

    #[test]
    fn test_image_menu_does_not_open_outside_image() {
        let ctx = egui::Context::default();
        crate::fonts::install_once(&ctx);
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let body = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));

        let mut acts = Vec::new();
        let mut raw_input = egui::RawInput::default();
        // Right click at (500, 500), outside the image at (100, 100) -> (300, 250)
        raw_input.events.push(egui::Event::PointerButton {
            pos: egui::pos2(500.0, 500.0),
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });

        let mut claimed = false;
        let mut frame = ctx.run_ui(raw_input, |ui| {
            crate::preview::record_rendered_image(
                ui.ctx(),
                0,
                egui::Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(200.0, 150.0)),
                "assets/sample.png",
            );
            show(ui, body, &mut acts, &tokens);
            claimed = crate::containers::took_right_click(ui.ctx());
        });
        frame.textures_delta.clear();

        assert!(!claimed);
        assert_eq!(state(&ctx), None);
    }

    #[test]
    fn test_image_menu_click_emits_save_picture_as_action() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;

        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let body = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        let acts = Vec::new();

        let mut h = Harness::builder().with_size(egui::vec2(800.0, 600.0)).with_accessibility_check(false).build_ui_state(
            |ui, acts: &mut Vec<Act>| {
                show(ui, body, acts, &tokens);
            },
            acts,
        );

        // Pre-set state as open at (100, 100)
        h.ctx.data_mut(|d| d.insert_temp(id(), (egui::pos2(100.0, 100.0), "assets/my_photo.png".to_string())));
        h.run();

        h.get_by_label("Save picture as...").click();
        h.run();

        assert_eq!(*h.state(), vec![Act::SavePictureAs("assets/my_photo.png".to_string())]);
        assert_eq!(state(&h.ctx), None);
    }

    #[test]
    fn picture_angle_menu_targets_only_the_tapped_occurrence_and_resets_after_dismissal() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::{NodeT, Queryable};
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let body = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(375., 690.));
        let mut h = Harness::builder()
            .with_size(body.size())
            .with_accessibility_check(false)
            .build_ui_state(|ui, acts: &mut Vec<Act>| show(ui, body, acts, &tokens), Vec::new());
        let src = String::from("assets/shared.png");
        open(&h.ctx, egui::pos2(130., 120.), src.clone(), 4);
        h.run_steps(5);
        let slider = h.get_by_role(egui::accesskit::Role::Slider);
        let p = slider.rect().left_center() + egui::vec2(44., 0.);
        h.hover_at(p);
        h.drag_at(p);
        h.step();
        h.drop_at(p);
        h.run_steps(4);
        assert!(h.state().is_empty());
        h.get_by_label("Rotate").click();
        h.run_steps(4);
        assert!(matches!(h.state().as_slice(), [Act::TurnPictureAt(4, s, crate::turn::Turn::Angle(degrees))] if s == &src && *degrees != 0));
        open(&h.ctx, egui::pos2(130., 120.), src.clone(), 1);
        h.run_steps(5);
        assert!(h.get_by_label("Rotate").accesskit_node().is_disabled());
        h.get_by_label("Flip Horizontal").click();
        h.run_steps(4);
        assert_eq!(h.state().last(), Some(&Act::TurnPictureAt(1, src, crate::turn::Turn::FlipHorizontal)));
    }

    /// Issue #273: the menu offers the four turns, each for the picture it was opened on.
    #[test]
    fn test_image_menu_offers_rotate_and_flip() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;

        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let body = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        for (label, how) in [
            ("Rotate Right 90°", crate::turn::Turn::Right),
            ("Rotate Left 90°", crate::turn::Turn::Left),
            ("Flip Horizontal", crate::turn::Turn::FlipHorizontal),
            ("Flip Vertical", crate::turn::Turn::FlipVertical),
        ] {
            let mut h = Harness::builder().with_size(egui::vec2(800.0, 600.0)).with_accessibility_check(false).build_ui_state(
                |ui, acts: &mut Vec<Act>| {
                    show(ui, body, acts, &tokens);
                },
                Vec::new(),
            );
            h.ctx.data_mut(|d| d.insert_temp(id(), (egui::pos2(100.0, 100.0), "assets/scan.png".to_string())));
            h.run();
            h.get_by_label(label).click();
            h.run();
            assert_eq!(*h.state(), vec![Act::TurnPicture("assets/scan.png".to_string(), how)], "{label}");
            assert_eq!(state(&h.ctx), None, "{label} closes the menu");
        }
    }

    #[test]
    fn test_image_menu_closes_on_escape() {
        let ctx = egui::Context::default();
        crate::fonts::install_once(&ctx);
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        let body = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));

        // Pre-set state as open
        ctx.data_mut(|d| d.insert_temp(id(), (egui::pos2(100.0, 100.0), "assets/sample.png".to_string())));
        assert!(state(&ctx).is_some());

        let mut acts = Vec::new();
        let mut raw_input = egui::RawInput::default();
        raw_input.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        });

        let mut frame = ctx.run_ui(raw_input, |ui| {
            show(ui, body, &mut acts, &tokens);
        });
        frame.textures_delta.clear();

        assert_eq!(state(&ctx), None);
    }
}
