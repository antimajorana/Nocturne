//! Page and View share one anchored menu. Switching sections never covers the
//! page with another menu, and returning to the canvas resets the selection.
use super::*;
use nocturne_model::NodeColor;

#[derive(Clone, Copy, Default, PartialEq)]
enum Panel {
    #[default]
    Page,
    View,
    Template,
    Recents,
    Layout,
    CustomColour,
    Safety,
}

pub(super) fn popup(
    ui: &Ui,
    more: &egui::Response,
    left: f32,
    input: &StudioTopBarIn<'_>,
    out: &mut StudioTopBarOut,
    history: HeaderHistory,
    t: &Tokens,
) {
    let key = more.id.with("page-menu-panel");
    let mut panel = ui.ctx().data(|d| d.get_temp::<Panel>(key)).unwrap_or_default();
    let canvas = input.view.has_page && !input.show_source;
    if more.clicked() || (!canvas && panel == Panel::View) {
        panel = Panel::Page;
    }
    let screen = ui.ctx().content_rect();
    let width = (screen.width() - 48.0).clamp(150.0, 336.0);
    let above = more.rect.center().y > screen.center().y;
    let height = ((if above { more.rect.top() - screen.top() } else { screen.bottom() - more.rect.bottom() }) - 42.0).max(88.0);
    let frame = egui::Frame::NONE
        .fill(if panel == Panel::Template { t.panel } else { t.surface_elevated })
        .inner_margin(10)
        .stroke((1.0, crate::theme::mix(t.surface_elevated, t.border_subtle, 0.7)))
        .corner_radius(t.radius(20))
        .shadow(t.shadow_floating());
    egui::Popup::from_toggle_button_response(more)
        .at_position(pos2(
            (left - 4.0).min(screen.right() - width - 32.0).max(screen.left() + 4.0),
            if above { more.rect.top() - 8.0 } else { more.rect.bottom() + 8.0 },
        ))
        .align(if above { egui::RectAlign::TOP_START } else { egui::RectAlign::BOTTOM_START })
        .layout(egui::Layout::top_down(egui::Align::Min))
        .frame(frame)
        .width(width)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            crate::ribbon::mark_popup_open(ui.ctx());
            ui.set_width(width);
            ui.set_max_height(height);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.spacing_mut().interact_size.y = STUDIO_TARGET;
            let previous = panel;
            let root = matches!(previous, Panel::Page | Panel::View);
            let header = canvas || !root;
            let footer = root.then(|| Shortcuts::new(ui, input, t));
            let reserved = footer.as_ref().map_or(0.0, Shortcuts::height);
            // On short screens keep at least two rows usable, even when translations wrap.
            let fixed = height >= 3.25 * STUDIO_TARGET + reserved;
            let start = ui.cursor().top();
            if fixed && header {
                section_header(ui, &mut panel, t);
            }
            let list_height = height - (ui.cursor().top() - start) - if fixed { reserved } else { 0.0 };
            egui::ScrollArea::vertical().id_salt(("canvas-menu", previous as u8)).max_height(list_height).show(ui, |ui| {
                ui.set_width(width);
                if !fixed && header {
                    section_header(ui, &mut panel, t);
                }
                match previous {
                    Panel::Template => paper(ui, input, out, &mut panel, t),
                    Panel::CustomColour => custom_colour(ui, input, out, t),
                    Panel::Safety => safety(ui, input, out, t),
                    Panel::Recents => recents(ui, input, out, t),
                    Panel::Layout => crate::ribbon::canvas_layout_choices(ui, input.view.canvas_layout, &mut out.acts),
                    Panel::Page => page(ui, input, out, &mut panel, history, t),
                    Panel::View => view(ui, input, out, t),
                }
                if let Some(strip) = footer.as_ref().filter(|_| !fixed) {
                    strip.show(ui, out, t);
                }
            });
            if let Some(strip) = footer.filter(|_| fixed) {
                strip.show(ui, out, t);
            }
            if previous != panel {
                ui.ctx().request_repaint();
            }
        });
    ui.ctx().data_mut(|d| d.insert_temp(key, panel));
}

fn section_header(ui: &mut Ui, panel: &mut Panel, t: &Tokens) {
    let width = ui.available_width();
    if matches!(panel, Panel::Page | Panel::View) {
        let tray = Rect::from_min_size(ui.cursor().min, vec2(width, STUDIO_TARGET));
        ui.painter().rect_filled(tray, t.radius(14), t.faint);
        ui.horizontal(|ui| {
            for (target, label) in [(Panel::Page, crate::tl_id!("ui.page")), (Panel::View, crate::tl_id!("ui.view"))] {
                let active = *panel == target;
                let (r, button) = ui.allocate_exact_size(vec2(width * 0.5, STUDIO_TARGET), Sense::click());
                button.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, label));
                let edge = if button.has_focus() {
                    Stroke::new(2.0, t.accent_text)
                } else if active {
                    Stroke::new(1.0, t.border_subtle)
                } else {
                    Stroke::NONE
                };
                let fill = if button.is_pointer_button_down_on() {
                    t.row_selected
                } else if active {
                    t.surface_elevated
                } else if button.hovered() {
                    t.row_hover
                } else {
                    t.faint
                };
                ui.painter().rect(r.shrink(3.0), t.radius(11), fill, edge, StrokeKind::Inside);
                ui.painter_at(r).text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(16.0),
                    if active { t.accent_text } else { t.text },
                );
                if button.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    *panel = target;
                }
            }
        });
        ui.add_space(5.0);
        return;
    }
    let (parent, title) = match panel {
        Panel::Layout => (Panel::Template, crate::tl_id!("ui.canvas_layout")),
        Panel::CustomColour => (Panel::Template, crate::tl_id!("ui.paper_custom_colour")),
        Panel::Template => (Panel::Page, crate::tl_id!("ui.paper_title")),
        Panel::Safety => (Panel::Page, crate::tl_id!("ui.folio.notebook_safety")),
        _ => (Panel::Page, crate::tl_id!("ui.recent_pages")),
    };
    ui.horizontal(|ui| {
        let back = if parent == Panel::Template { crate::tl_id!("ui.back") } else { crate::tl_id!("ui.canvas_back") };
        if studio_navigation_btn(ui, false, false, true, back, t).clicked() {
            *panel = parent;
        }
        ui.add_sized(vec2(width - 88.0, STUDIO_TARGET), egui::Label::new(RichText::new(title).size(17.0).strong().color(t.strong)));
    });
    ui.separator();
}

fn page(ui: &mut Ui, input: &StudioTopBarIn<'_>, out: &mut StudioTopBarOut, panel: &mut Panel, history: HeaderHistory, t: &Tokens) {
    if !input.view.has_page || input.show_source {
        library_choice(ui, input, out, t);
    }
    let can_redo = input.view.can_redo || input.view.can_ink_redo;
    let actions =
        [(!history.undo, input.view.can_undo, crate::tl_id!("ui.undo"), Act::Undo), (!history.redo, can_redo, crate::tl_id!("ui.redo"), Act::Redo)];
    // The page menu hides the pencil case while open, so it supplies every
    // history command that the header does not already show.
    let missing = actions.iter().filter(|(show, _, _, _)| *show).count();
    if input.view.has_page && (input.view.can_undo || can_redo) && missing > 0 {
        ui.horizontal(|ui| {
            let width = if missing == 2 { (ui.available_width() - ui.spacing().item_spacing.x) * 0.5 } else { ui.available_width() };
            for (_, enabled, label, act) in actions.into_iter().filter(|(show, _, _, _)| *show) {
                if ui.add_enabled_ui(enabled, |ui| ui.add_sized(vec2(width, STUDIO_TARGET), egui::Button::new(label).frame(false))).inner.clicked() {
                    out.acts.push(act);
                    ui.close();
                }
            }
        });
    }
    if input.show_source && row(ui, Icon::Code, crate::tl_id!("ui.hide_the_page_source"), t) {
        out.acts.push(Act::ToggleSource);
        ui.close();
    }
    if button_row(ui, Icon::Clock, crate::tl_id!("ui.recent_pages"), t, true) {
        *panel = Panel::Recents;
    }
    if input.view.has_page {
        if row(ui, Icon::MovePage, crate::tl_id!("ui.page_move.title"), t) {
            out.move_page = true;
            ui.close();
        }
        if !input.show_source {
            if matches!(input.view.pointer, crate::ribbon::Pointer::Lasso | crate::ribbon::Pointer::Pick)
                && row(ui, Icon::Attach, crate::tl_id!("ui.paste_ink"), t)
            {
                out.acts.push(Act::InkPaste);
                ui.close();
            }
            if button_row(ui, Icon::Pen, crate::tl_id!("ui.paper_template"), t, true) {
                *panel = Panel::Template;
            }
            if row(ui, Icon::Bookmark, crate::tl_id!("ui.canvas_bookmarks"), t) {
                out.bookmarks = true;
                ui.close();
            }
            let study = crate::tl_id!("ui.paper.study_mode");
            let focus = crate::tl_id!("ui.folio_focus");
            let wide = [study, focus].iter().all(|label| {
                ui.painter().layout_no_wrap((*label).into(), egui::FontId::proportional(16.0), t.text).size().x + 50.0 <= ui.available_width() / 2.0
            });
            let (study, focus) = if wide {
                ui.columns(2, |cols| (row(&mut cols[0], Icon::Study, study, t), row(&mut cols[1], Icon::FullPage, focus, t)))
            } else {
                (row(ui, Icon::Study, study, t), row(ui, Icon::FullPage, focus, t))
            };
            if study {
                out.acts.push(Act::Study);
                ui.close();
            }
            if focus {
                out.focus = true;
                ui.close();
            }
        }
    }
    if button_row(ui, Icon::Safety, crate::tl_id!("ui.folio.notebook_safety"), t, true) {
        *panel = Panel::Safety;
    }
    if row(ui, Icon::RecycleBin, crate::tl_id!("ui.deleted_pages"), t) {
        out.acts.push(Act::RecycleBin);
        ui.close();
    }
}

fn safety(ui: &mut Ui, input: &StudioTopBarIn<'_>, out: &mut StudioTopBarOut, t: &Tokens) {
    if row(ui, Icon::Notebook, crate::tl_id!("ui.recovery.title"), t) {
        out.acts.push(Act::Recovery);
        ui.close();
    }
    if input.view.has_page && row(ui, Icon::Replay, crate::tl_id!("ui.page_versions_2"), t) {
        out.acts.push(Act::PageVersions);
        ui.close();
    }
}

fn view(ui: &mut Ui, input: &StudioTopBarIn<'_>, out: &mut StudioTopBarOut, t: &Tokens) {
    if input.view.has_page && !input.show_source {
        ui.horizontal(|ui| {
            if studio_icon_btn(ui, Icon::Minus, false, true, crate::tl_id!("ui.zoom_out"), t).clicked() {
                out.acts.push(Act::Zoom(-1));
            }
            let percent = format!("{}%", input.view.zoom_percent);
            if ui
                .add_sized(
                    vec2(ui.available_width() - STUDIO_TARGET, STUDIO_TARGET),
                    egui::Button::new(RichText::new(percent).size(16.0).color(t.strong)).frame(false),
                )
                .on_hover_text(crate::tl_id!("ui.zoom_to_100"))
                .clicked()
            {
                out.acts.push(Act::Zoom(0));
            }
            if studio_icon_btn(ui, Icon::Plus, false, true, crate::tl_id!("ui.zoom_in"), t).clicked() {
                out.acts.push(Act::Zoom(1));
            }
        });
        let lock = if input.view.zoom_locked { crate::tl_id!("ui.canvas_unlock") } else { crate::tl_id!("ui.canvas_lock") };
        if row(ui, Icon::ZoomLock, lock, t) {
            out.lock_zoom = true;
            ui.close();
        }
        let map = if !input.view.show_minimap {
            crate::tl_id!("ui.show_minimap")
        } else if input.map_collapsed {
            crate::tl_id!("ui.expand_minimap")
        } else {
            crate::tl_id!("ui.collapse_minimap")
        };
        if row(ui, Icon::Map, map, t) {
            out.fold_map = true;
            ui.close();
        }
        if row(ui, Icon::ExitFullPage, crate::tl_id!("ui.fit_all_content"), t) {
            out.acts.push(Act::FitAllContent);
            ui.close();
        }
        if row(ui, Icon::PageWidth, crate::tl_id!("ui.page_width"), t) {
            out.acts.push(Act::PageWidth);
            ui.close();
        }
        ui.separator();
        if row(ui, Icon::Code, crate::tl_id!("ui.show_the_page_source"), t) {
            out.acts.push(Act::ToggleSource);
            ui.close();
        }
        library_choice(ui, input, out, t);
    }
}

fn library_choice(ui: &mut Ui, input: &StudioTopBarIn<'_>, out: &mut StudioTopBarOut, t: &Tokens) {
    let (library, label) = match input.library_view {
        LibraryView::StudioGrid => (LibraryView::ClassicTree, crate::tl_id!("ui.use_classic_tree")),
        LibraryView::ClassicTree => (LibraryView::StudioGrid, crate::tl_id!("ui.use_library_grid")),
    };
    if row(ui, Icon::Notebook, label, t) {
        out.acts.push(Act::LibraryView(library));
        ui.close();
    }
}

/// Keep the same destinations under the thumb on both Page and View. Measure
/// once so long translations can reflow and never overlap the scroll area.
struct Shortcut {
    icon: Icon,
    label: &'static str,
    act: Act,
    text: std::sync::Arc<egui::Galley>,
    width: f32,
}

struct Shortcuts {
    items: Vec<Shortcut>,
    columns: usize,
    row_height: f32,
}

impl Shortcuts {
    fn new(ui: &Ui, input: &StudioTopBarIn<'_>, t: &Tokens) -> Self {
        let sync = if input.sync_busy {
            crate::tl_id!("ui.syncing_short")
        } else if input.sync_configured {
            crate::tl_id!("ui.sync_short")
        } else {
            crate::tl_id!("ui.kdrive_sync_open_btn")
        };

        let mut actions = vec![
            (Icon::Folder, crate::tl_id!("ui.file"), Act::File),
            (Icon::Cloud, sync, Act::OpenCloudSync),
            (Icon::Settings, crate::tl_id!("ui.settings"), Act::Options),
        ];
        if !input.commands {
            actions.push((Icon::Bars, crate::tl_id!("ui.all_commands"), Act::Tab("Home".into())));
        }
        let font = egui::FontId::proportional(13.5);
        let desired: Vec<_> = actions
            .iter()
            .map(|(_, label, _)| {
                let text = ui.painter().layout_no_wrap((*label).into(), font.clone(), t.text);
                (text.size().x + 10.).max(STUDIO_TARGET)
            })
            .collect();
        let spare = ui.available_width() - desired.iter().sum::<f32>();
        let mut columns = actions.len();
        loop {
            let width = ui.available_width() / columns as f32;
            let mut row_height = 54.0_f32;
            let items = actions
                .iter()
                .zip(&desired)
                .enumerate()
                .map(|(i, ((icon, label, act), want))| {
                    let w = if spare >= 0. {
                        want + spare / columns as f32
                    } else if i + 1 == actions.len() && i % columns == 0 {
                        ui.available_width()
                    } else {
                        width
                    };
                    let mut job = egui::text::LayoutJob::simple((*label).into(), font.clone(), t.text, w - 6.);
                    job.halign = egui::Align::Center;
                    let text = ui.painter().layout_job(job);
                    row_height = row_height.max(37.0 + text.size().y);
                    Shortcut { icon: *icon, label, act: act.clone(), text, width: w }
                })
                .collect();
            if columns <= 2 || spare >= 0. || (width >= 65. && row_height <= 73.) {
                return Self { items, columns, row_height };
            }
            columns = 2;
        }
    }

    fn height(&self) -> f32 {
        10.0 + self.items.len().div_ceil(self.columns) as f32 * self.row_height
    }

    fn show(&self, ui: &mut Ui, out: &mut StudioTopBarOut, t: &Tokens) {
        ui.separator();
        for row in self.items.chunks(self.columns) {
            ui.horizontal(|ui| {
                for Shortcut { icon, label, act, text, width } in row {
                    let (rect, r) = ui.allocate_exact_size(vec2(*width, self.row_height), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, *label));
                    if r.gained_focus() {
                        r.scroll_to_me(None);
                    }
                    paint_studio_btn_chrome(ui, rect, &r, false, true, t);
                    icons::paint(ui.painter(), Rect::from_center_size(rect.center_top() + vec2(0., 17.), vec2(22., 22.)), *icon, t.text);
                    ui.painter().galley(rect.center_top() + vec2(0., 31.), text.clone(), t.text);
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        out.acts.push(act.clone());
                        ui.close();
                    }
                }
            });
        }
    }
}

fn recents(ui: &mut Ui, input: &StudioTopBarIn<'_>, out: &mut StudioTopBarOut, t: &Tokens) {
    if crate::tool_settings::switch(ui, crate::tl_id!("ui.recent_tabs"), input.recent_tabs, t).clicked() {
        out.recent_tabs = Some(!input.recent_tabs);
    }
    ui.separator();
    if let Some(path) = input.recently_closed
        && row(ui, Icon::Replay, crate::tl_id!("ui.reopen_page"), t)
    {
        out.open_recent = Some(path.to_path_buf());
        ui.close();
    }
    for path in input.recent_paths {
        let Some(node) = crate::library_thumbs::find_node(input.tree, path) else { continue };
        let active = Some(path.as_path()) == input.active_page;
        let location = path.parent().map(|parent| crate::library_grid::breadcrumb(input.tree, parent)).unwrap_or_default();
        let name = &node.info.title;
        ui.push_id(path, |ui| {
            let width = ui.available_width();
            let (rect, r) = ui.allocate_exact_size(vec2(width, 58.0), Sense::click());
            r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, name));
            paint_studio_btn_chrome(ui, rect, &r, active, true, t);
            icons::paint(
                ui.painter(),
                Rect::from_center_size(rect.left_center() + vec2(20.0, 0.0), vec2(22.0, 22.0)),
                Icon::Page,
                if active { t.accent } else { t.muted },
            );
            for (text, size, offset, colour) in [(name, 16.0, 8.0, t.strong), (&location, 13.0, 31.0, t.muted)] {
                let mut line = egui::text::LayoutJob::simple_singleline(text.clone(), egui::FontId::proportional(size), colour);
                line.wrap = egui::text::TextWrapping::truncate_at_width(width - 50.0);
                ui.painter().galley(rect.min + vec2(42.0, offset), ui.painter().layout_job(line), colour);
            }
            if r.gained_focus() {
                r.scroll_to_me(None);
            }
            if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(location).clicked() {
                if !active {
                    out.open_recent = Some(path.clone());
                }
                ui.close();
            }
        });
    }
    ui.separator();
    // Put the label above each pair so history is distinct from page order.
    ui.horizontal(|ui| {
        let half = ui.available_width() * 0.5;
        let size = vec2(half, 24.0);
        ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.label(RichText::new(crate::tl_id!("ui.history")).color(t.muted).size(13.0));
        });
        ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(crate::tl_id!("ui.page_order")).color(t.muted).size(13.0));
        });
    });
    let width = ui.available_width();
    ui.horizontal_wrapped(|ui| {
        if studio_navigation_btn(ui, false, true, input.can_back, crate::tl_id!("ui.back"), t).clicked() {
            out.nav_back = true;
            ui.close();
        }
        if studio_navigation_btn(ui, true, true, input.can_forward, crate::tl_id!("ui.forward"), t).clicked() {
            out.nav_forward = true;
            ui.close();
        }
        ui.add_space((width - 4.0 * STUDIO_TARGET - 1.0).max(0.0));
        for (next, label) in [(false, crate::tl_id!("ui.folio_previous_page")), (true, crate::tl_id!("ui.folio_next_page"))] {
            if studio_navigation_btn(ui, next, false, input.view.has_page, label, t).clicked() {
                out.step_page = Some(next);
                ui.close();
            }
        }
    });
}

fn heading(ui: &mut Ui, text: &str, t: &Tokens) {
    ui.add_space(12.0);
    ui.label(RichText::new(text).color(t.text).size(14.0));
    ui.add_space(8.0);
}

fn paper(ui: &mut Ui, input: &StudioTopBarIn<'_>, out: &mut StudioTopBarOut, panel: &mut Panel, t: &Tokens) {
    use nocturne_model::PaperColor::{Named, Rgb};
    let tray = egui::Frame::NONE.fill(t.surface_elevated).corner_radius(t.radius(16)).inner_margin(8);
    heading(ui, crate::tl_id!("ui.colours"), t);
    let inherited = crate::app::folio::paper_colour(ui.ctx(), None);
    let effective = input.view.page_colour.or(inherited);
    tray.show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let choices = [
            None,
            Some(Rgb(255, 255, 255)),
            Some(Rgb(0, 0, 0)),
            Some(Named(NodeColor::Gray)),
            Some(Named(NodeColor::Yellow)),
            Some(Named(NodeColor::Orange)),
            Some(Named(NodeColor::Red)),
            Some(Named(NodeColor::Magenta)),
            Some(Named(NodeColor::Purple)),
            Some(Named(NodeColor::Blue)),
            Some(Named(NodeColor::Teal)),
            Some(Named(NodeColor::Green)),
        ];
        let cols = [6, 4, 3, 2, 1].into_iter().find(|n| *n as f32 * STUDIO_TARGET <= ui.available_width()).unwrap_or(1);
        let width = (ui.available_width() / cols as f32).floor().max(STUDIO_TARGET);
        for row in choices.chunks(cols) {
            ui.horizontal(|ui| {
                for &colour in row {
                    let name = match colour {
                        None => crate::tl_id!("ui.paper_default"),
                        Some(Named(c)) => crate::tl!(c.label()),
                        Some(Rgb(0, 0, 0)) => crate::tl_id!("ui.paper_black"),
                        Some(Rgb(..)) => crate::tl_id!("ui.paper_white"),
                    };
                    let selected = input.view.page_colour == colour;
                    let (rect, r) = ui.allocate_exact_size(vec2(width, STUDIO_TARGET), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, name));
                    let fill = crate::theme::page_wash(t, colour.or(inherited));
                    let edge = if r.has_focus() || r.hovered() { t.accent } else { t.border_subtle };
                    let center = rect.center();
                    ui.painter().circle(center, 14.0, fill, (1., edge));
                    if colour.is_none() {
                        let left = rect.with_max_x(center.x).intersect(ui.clip_rect());
                        ui.painter().with_clip_rect(left).circle_filled(center, 13.5, t.text);
                    }
                    if selected || r.has_focus() {
                        ui.painter().circle_stroke(center, 18., (2., t.accent_text));
                    }
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(name).clicked() {
                        out.acts.push(Act::PageColour(colour));
                    }
                }
            });
        }
    });
    if button_row(ui, Icon::Pen, crate::tl_id!("ui.paper_custom_colour"), t, true) {
        let colour = crate::theme::page_wash(t, effective);
        ui.ctx().data_mut(|d| {
            d.remove::<(nocturne_ink::Rgb, String)>(Id::unique("paper-colour-picker").with("hex-state"));
            d.insert_temp(Id::new("paper-colour-draft"), nocturne_ink::Rgb(colour.r(), colour.g(), colour.b()));
        });
        *panel = Panel::CustomColour;
    }
    if button_row(ui, Icon::Page, crate::tl_id!("ui.canvas_layout"), t, true) {
        *panel = Panel::Layout;
    }
    heading(ui, crate::tl_id!("ui.paper_lines"), t);
    tray.show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
        let w = ((ui.available_width() - 8.0) / 2.0).floor();
        for pair in [
            [(RuleLines::None, crate::tl_id!("ui.template_category_blank")), (RuleLines::GridMedium, crate::tl_id!("ui.template_grid"))],
            [(RuleLines::College, crate::tl_id!("ui.paper_ruled")), (RuleLines::Dots, crate::tl_id!("ui.paper_dotted"))],
        ] {
            ui.horizontal(|ui| {
                for (rules, label) in pair {
                    let selected = input.view.rules == rules;
                    let (rect, r) = ui.allocate_exact_size(vec2(w, w * 0.6 + 38.0), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label));
                    let tile = rect.with_max_y(rect.bottom() - 34.0).shrink(1.0);
                    let edge = if r.hovered() || r.has_focus() || selected { t.accent } else { t.border_subtle };
                    ui.painter().rect_filled(tile, 5, crate::theme::page_wash(t, effective));
                    let paper_tokens = crate::theme::paper_tokens(t, effective);
                    crate::ribbon::paint_paper(ui.painter(), tile.shrink(2.0), rules, 0.46, paper_tokens.rule_line, paper_tokens.rule_line_strong);
                    ui.painter().rect_stroke(tile, 5, (if selected { 2.0 } else { 1.0 }, edge), StrokeKind::Inside);
                    let fg = if selected { t.btn_primary_text } else { t.text };
                    let text = ui.painter().layout(label.to_string(), egui::FontId::proportional(15.0), fg, w - 10.0);
                    let at = rect.center_bottom() - vec2(0.0, 18.0);
                    if selected {
                        ui.painter().rect_filled(Rect::from_center_size(at, vec2((text.size().x + 20.0).min(w), 27.0)), 9, t.btn_primary_bg);
                    }
                    ui.painter().galley(at - text.size() * 0.5, text, fg);
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        out.paper = Some(rules);
                    }
                }
            });
        }
    });
}

fn custom_colour(ui: &mut Ui, input: &StudioTopBarIn<'_>, out: &mut StudioTopBarOut, t: &Tokens) {
    let key = Id::new("paper-colour-draft");
    let initial = crate::theme::page_wash(t, crate::app::folio::paper_colour(ui.ctx(), input.view.page_colour));
    let mut draft = ui.ctx().data(|d| d.get_temp::<nocturne_ink::Rgb>(key)).unwrap_or(nocturne_ink::Rgb(initial.r(), initial.g(), initial.b()));
    let (next, valid) = crate::ink_color::show_rgb_picker_checked(ui, Id::unique("paper-colour-picker"), draft, t);
    if let Some(next) = next {
        draft = next;
        ui.ctx().data_mut(|d| d.insert_temp(key, draft));
    }
    if !valid {
        ui.colored_label(t.warn, crate::tl_id!("ui.paper_invalid_hex"));
    }
    if ui
        .add_enabled_ui(valid, |ui| {
            ui.add_sized(vec2(ui.available_width(), STUDIO_TARGET), egui::Button::new(crate::tl_id!("ui.paper_apply_colour")))
        })
        .inner
        .clicked()
    {
        out.acts.push(Act::PageColour(Some(nocturne_model::PaperColor::Rgb(draft.0, draft.1, draft.2))));
        ui.close();
    }
}
