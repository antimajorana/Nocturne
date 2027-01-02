//! Navigation, annotations and selectable text for the current page's printouts.
use super::pdf_excerpt::{Clip, FigureSelection, Region, region_bounds};
use super::*;
use crate::modal::{ButtonKind, touch_button};
use ::std::collections::HashMap;
use nocturne_engine::{annotated_pdf::Sheet, reading::ReadingPage};

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Tab {
    #[default]
    Pages,
    Outline,
    Marks,
}

#[derive(Default)]
pub(super) struct Reader {
    rows: Vec<Row>,
    tab: Tab,
    query: String,
    results: Option<Results>,
    offset: usize,
    current: Option<usize>,
    selection: Option<[usize; 2]>,
    copied: bool,
    figure: Option<FigureSelection>,
    clip: Option<Clip>,
    prefer_figure: bool,
    reveal_range: Option<[usize; 2]>,
    hits: Vec<[usize; 2]>,
    hit_index: usize,
    confirm_clear: bool,
}

const BATCH: usize = 16;

struct Results {
    tab: Tab,
    needle: String,
    matches: Vec<(usize, String)>,
}

impl Reader {
    pub(super) fn search(&self) -> &str {
        &self.query
    }

    // Rows only change on open or after editing a highlight. Keep matching and
    // summary generation off the pan path even when every sheet matches.
    fn refresh_results(&mut self) {
        let needle = self.query.trim().to_lowercase();
        if self.results.as_ref().is_some_and(|last| last.tab == self.tab && last.needle == needle) {
            return;
        }
        let number = (self.tab == Tab::Pages).then(|| sheet_number(&needle)).flatten();
        let matches = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                if let Some(number) = number {
                    if i + 1 != number {
                        return None;
                    }
                    return Some((i, row.description(self.tab, "").unwrap_or_default()));
                }
                row.description(self.tab, &needle).map(|detail| (i, detail))
            })
            .collect();
        self.offset = 0;
        self.results = Some(Results { tab: self.tab, needle, matches });
    }
}

fn sheet_number(query: &str) -> Option<usize> {
    query.strip_prefix('#')?.parse().ok()
}

// TextEdit and stored highlights use character offsets. Byte positions in
// lowercased text cannot be used directly, e.g. after İ or an accented letter.
fn first_match(text: &str, needle: &str) -> Option<[usize; 2]> {
    match_ranges(text, needle, 1).first().copied()
}

// Convert all hits on the open sheet in one pass. The overview only asks
// for the first hit on each sheet and never builds a document-wide hit list.
fn match_ranges(text: &str, needle: &str, limit: usize) -> Vec<[usize; 2]> {
    let mut ranges = Vec::new();
    if needle.is_empty() {
        return ranges;
    }
    let lower = text.to_lowercase();
    let mut hits = lower.match_indices(needle).take(limit);
    let Some((mut start, _)) = hits.next() else { return ranges };
    let mut offset = 0;
    let mut first = None;
    for (i, c) in text.chars().enumerate() {
        offset += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        if offset > start {
            first.get_or_insert(i);
        }
        if offset >= start + needle.len() {
            if let Some(begin) = first.take() {
                ranges.push([begin, i + 1]);
            }
            let Some((next, _)) = hits.next() else { break };
            start = next;
        }
    }
    ranges
}

fn contains_mark(highlights: &[[usize; 2]], [start, end]: [usize; 2]) -> bool {
    highlights.iter().any(|&[a, b]| a < end && b > start)
}

fn result_controls(ui: &mut Ui, offset: &mut usize, count: usize, t: &crate::theme::Tokens) -> bool {
    if count <= BATCH {
        return false;
    }
    let before = *offset;
    ui.horizontal_wrapped(|ui| {
        if touch_button(ui, tl_id!("ui.previous"), ButtonKind::Secondary, before > 0, t).clicked() {
            *offset = before.saturating_sub(BATCH);
        }
        ui.label(format!("{}–{} / {count}", before + 1, (before + BATCH).min(count)));
        if touch_button(ui, tl_id!("ui.next"), ButtonKind::Secondary, before + BATCH < count, t).clicked() {
            *offset = before + BATCH;
        }
    });
    before != *offset
}

struct Row {
    sheet: Sheet,
    page: Option<ReadingPage>,
    ink: usize,
    notes: Vec<String>,
}

enum MarkEdit {
    Range { selection: [usize; 2], remove: bool },
    ClearSheet,
}

enum Action {
    Open(usize),
    Insert(usize),
    Copy(String),
    Mark(MarkEdit),
    StartFigure(usize),
    SelectQuote(usize, [usize; 2]),
    SelectFigure,
    SaveExcerpt(bool),
}

struct Note {
    block: usize,
    frame: Rect,
    text: String,
    size: f32,
}

fn bounds(sheet: &Sheet, margin: u32) -> Rect {
    Rect::from_min_size(pos2(sheet.x, sheet.y), vec2(sheet.width, sheet.height)).expand2(vec2(sheet.width * margin as f32 / 100.0, 0.0))
}

impl NocturneApp {
    fn sheet_notes(&self) -> Vec<Note> {
        let Some(ed) = self.editor.as_ref() else { return vec![] };
        self.workspace
            .text_frames
            .iter()
            .filter_map(|(index, frame)| {
                let block = ed.blocks.get(*index)?;
                if !frame.is_positive() || !frame.is_finite() || pageedit::is_page_stamp(&ed.blocks, *index) {
                    return None;
                }
                // The linked source file sits immediately above its first printout.
                // Its layout bounds may touch the sheet, but it is not an annotation.
                if let Block::Paragraph(spans) = block
                    && let Some(Block::Image { src, .. }) = ed.blocks.get(*index + 1)
                    && let Some((original, _)) = src.rsplit_once(".printout-")
                    && spans.iter().any(|span| span.link.as_deref() == Some(original))
                {
                    return None;
                }
                let size = match block {
                    Block::Heading { level, .. } => match level {
                        1 => 28.0,
                        2 => 22.0,
                        3 => 18.0,
                        _ => 16.0,
                    },
                    Block::Paragraph(_) | Block::Item { .. } | Block::Quote(_) | Block::Code { .. } => 14.5,
                    _ => return None,
                };
                let text = pageedit::caret_text(block).replace('\u{fffc}', "");
                if text.trim().is_empty() {
                    return None;
                }
                Some(Note { block: *index, frame: *frame, text, size })
            })
            .collect()
    }

    pub(super) fn typed_pdf_notes(&self, ctx: &Context) -> Option<Value> {
        let mut notes = Vec::new();
        for note in self.sheet_notes() {
            let Note { block, frame, text, size } = note;
            if !self.workspace.sheets.iter().any(|sheet| bounds(sheet, self.workspace.margin).intersect(frame).is_positive()) {
                continue;
            }
            let mut item = json!({"text": text,"x":frame.left(),"y":frame.top(),"size":size,"width":frame.width()});
            {
                let ed = self.editor.as_ref()?;
                let mut job = match ed.blocks.get(block)? {
                    Block::Paragraph(spans) | Block::Item { spans, .. } | Block::Quote(spans) | Block::Heading { spans, .. } => {
                        let mut job = preview::job_at_width(ctx, spans, size, egui::Color32::BLACK, &self.tokens, ed.page_dir, frame.width());
                        job.justify = ed.justified.strength_of(block).is_some();
                        job
                    }
                    _ => egui::text::LayoutJob::simple(text.clone(), egui::FontId::monospace(size), egui::Color32::BLACK, frame.width()),
                };
                for section in &mut job.sections {
                    section.format.background = egui::Color32::TRANSPARENT;
                }
                let (png, w, h) = typography::raster(ctx, job)?;
                item["png"] = json!(png);
                item["width"] = json!(w);
                item["height"] = json!(h);
            }
            notes.push(item);
        }
        Some(Value::Array(notes))
    }

    pub(super) fn read_beside_new_notes(&mut self, ctx: &Context) {
        self.save_now();
        if self.is_dirty() {
            return;
        }
        let Some(original) = self.editor.as_ref().map(|ed| ed.dir.clone()) else { return };
        if let Some(parent) = original.parent()
            && let Some(new) = self.create_note_in(parent, true)
            && self.editor.as_ref().is_some_and(|e| e.dir == new)
        {
            self.workspace_action(ctx, "split", Some(&original), None);
            self.remember_split();
        }
    }

    pub(super) fn open_reader(&mut self) {
        self.save_now();
        if self.is_dirty() {
            return;
        }
        let Some(ed) = self.editor.as_ref() else { return };
        let sheets = self.workspace.ordered_sheets();
        if sheets.is_empty() || sheets.len() != ed.blocks.iter().filter(|b| is_printout(b)).count() {
            self.complain(tl_id!("ui.pdf_not_ready"));
            return;
        }
        let args = params(&[("path", &path_str(&ed.dir))]);
        let Some(Output::Json(raw)) = self.run("page.pdf_text", &args) else { return };
        let Ok(pages) = serde_json::from_value::<Vec<ReadingPage>>(raw) else { return };
        let mut sources: HashMap<_, _> = pages.into_iter().map(|p| (p.src.clone(), p)).collect();
        let ink = self.pad.as_ref().map(Pad::stroke_bounds).unwrap_or_default();
        let notes = self.sheet_notes();
        let rows = sheets
            .into_iter()
            .map(|sheet| {
                let area = bounds(&sheet, self.workspace.margin);
                let ink = ink.iter().filter(|b| area.intersects(Rect::from_min_max(pos2(b[0], b[1]), pos2(b[2], b[3])))).count();
                let notes = notes.iter().filter(|n| area.intersect(n.frame).is_positive()).map(|n| n.text.clone()).collect();
                let page = sources.remove(&sheet.src);
                Row { sheet, page, ink, notes }
            })
            .collect();
        self.workspace.reader = Reader { rows, ..Default::default() };
        self.dialog = Some(Dialog::NotebookTools(Panel::Study));
    }

    pub(in crate::app) fn request_pdf_search(&mut self, query: &str) -> bool {
        if !self.open_reader_for_command() {
            return false;
        }
        self.workspace.reader.query = query.to_owned();
        true
    }

    fn open_reader_for_command(&mut self) -> bool {
        self.open_reader();
        matches!(self.dialog, Some(Dialog::NotebookTools(Panel::Study)))
    }

    pub(in crate::app) fn request_pdf_excerpt(&mut self, kind: &str) -> bool {
        if !matches!(kind, "text" | "figure") {
            return false;
        }
        if !self.open_reader_for_command() {
            return false;
        }
        self.workspace.reader.prefer_figure = kind == "figure";
        true
    }

    pub(in crate::app) fn poll_pdf_excerpt_jump(&mut self, ctx: &Context) {
        let Some(jump) = self.workspace.pdf_excerpt_jump.as_ref() else { return };
        if self.editor.as_ref().is_none_or(|ed| ed.dir != jump.page) {
            self.workspace.pdf_excerpt_jump = None;
            return;
        }
        let Some(sheet) = self.workspace.sheets.iter().find(|sheet| sheet.src == jump.locator.src).cloned() else { return };
        let Some(jump) = self.workspace.pdf_excerpt_jump.take() else { return };
        match jump.locator.region {
            Region::Text { start, end, key } => {
                self.open_reader();
                let reader = &mut self.workspace.reader;
                reader.current = reader.rows.iter().position(|row| row.page.as_ref().is_some_and(|page| page.key == key));
                reader.reveal_range = Some([start, end]);
            }
            Region::Figure(region) => {
                let whole = Rect::from_min_size(pos2(sheet.x, sheet.y), vec2(sheet.width, sheet.height));
                let area = region_bounds(whole, region);
                let view = self.page_view_rect.map_or(vec2(820., 620.), |r| r.size());
                self.set_zoom_percent(crate::minimap::compute_fit_zoom_percent(area, view));
                self.fit_page_width = false;
                self.pending_fit_bounds = Some(area);
                ctx.request_repaint();
            }
        }
    }

    pub(super) fn study_printout(&mut self, ctx: &Context) -> bool {
        let t = self.tokens;
        let writable = self.page_is_writable() && !self.show_source;
        let reader = &mut self.workspace.reader;
        let mut action = None;
        let res = Modal::new(("pdf-study", reader.current, reader.figure.is_some(), reader.clip.is_some()), tl_id!("ui.pdf_study"))
            .width(580.)
            .max_height_fraction(0.94)
            .show(ctx, &t, |ui| {
                ui.spacing_mut().interact_size.y = 44.;
                ui.spacing_mut().item_spacing = vec2(8., 6.);
                if reader.clip.is_some() {
                    ui.label(tl_id!("ui.paper.pdf_excerpt_destination"));
                    ui.horizontal_wrapped(|ui| {
                        if touch_button(ui, tl_id!("ui.back"), ButtonKind::Secondary, true, &t).clicked() {
                            reader.clip = None;
                        }
                        if touch_button(ui, tl_id!("ui.paper.pdf_excerpt_here"), ButtonKind::Secondary, writable, &t).clicked() {
                            action = Some(Action::SaveExcerpt(false));
                        }
                        if touch_button(ui, tl_id!("ui.paper.pdf_excerpt_new_note"), ButtonKind::Primary, true, &t).clicked() {
                            action = Some(Action::SaveExcerpt(true));
                        }
                    });
                    return;
                }
                if let Some(figure) = reader.figure.as_mut() {
                    ui.label(tl_id!("ui.paper.pdf_figure_help"));
                    let mut back = false;
                    ui.horizontal_wrapped(|ui| {
                        back = touch_button(ui, tl_id!("ui.back"), ButtonKind::Secondary, true, &t).clicked();
                        if touch_button(ui, tl_id!("ui.paper.pdf_figure_clip"), ButtonKind::Primary, figure.selected(), &t).clicked() {
                            action = Some(Action::SelectFigure);
                        }
                    });
                    if back {
                        reader.figure = None;
                    } else {
                        figure.show(ui, &t);
                    }
                    return;
                }
                if let Some(index) = reader.current
                    && let Some(page) = reader.rows.get(index).and_then(|r| r.page.as_ref())
                {
                    if reader.confirm_clear {
                        ui.label(tl_id!("ui.research.clear_marks"));
                        ui.horizontal_wrapped(|ui| {
                            if touch_button(ui, tl_id!("ui.cancel"), ButtonKind::Secondary, true, &t).clicked() {
                                reader.confirm_clear = false;
                            }
                            if touch_button(ui, tl_id!("ui.pdf_unmark"), ButtonKind::Danger, true, &t).clicked() {
                                reader.confirm_clear = false;
                                action = Some(Action::Mark(MarkEdit::ClearSheet));
                            }
                        });
                        return;
                    }
                    ui.horizontal_wrapped(|ui| {
                        if touch_button(ui, tl_id!("ui.back"), ButtonKind::Secondary, true, &t).clicked() {
                            reader.current = None;
                            reader.hits = Vec::new();
                        }
                        if touch_button(ui, &format!("{} {}", tl_id!("ui.page"), index + 1), ButtonKind::Secondary, true, &t).clicked() {
                            action = Some(Action::Open(index));
                        }
                        if !page.highlights.is_empty() && touch_button(ui, tl_id!("ui.pdf_unmark"), ButtonKind::Secondary, true, &t).clicked() {
                            reader.confirm_clear = true;
                        }
                    });
                    if reader.hits.len() > 1 {
                        let before = reader.hit_index;
                        ui.horizontal_wrapped(|ui| {
                            if touch_button(ui, tl_id!("ui.previous"), ButtonKind::Secondary, before > 0, &t).clicked() {
                                reader.hit_index = before.saturating_sub(1);
                            }
                            ui.label(crate::i18n::format_message_id(
                                "ui.research.match_position",
                                &[("index", &(before + 1).to_string()), ("total", &reader.hits.len().to_string())],
                            ));
                            if touch_button(ui, tl_id!("ui.next"), ButtonKind::Secondary, before + 1 < reader.hits.len(), &t).clicked() {
                                reader.hit_index = before + 1;
                            }
                        });
                        if reader.hit_index != before {
                            reader.reveal_range = reader.hits.get(reader.hit_index).copied();
                            reader.copied = false;
                        }
                    }
                    ui.label(egui::RichText::new(tl_id!("ui.pdf_highlight_help")).color(t.muted));
                    let text_id = Id::new(("pdf-text", &page.key));
                    ui.horizontal_wrapped(|ui| {
                        if touch_button(ui, tl_id!("ui.pdf_select_all"), ButtonKind::Secondary, true, &t).clicked() {
                            let end = page.text.chars().count();
                            let mut state = egui::TextEdit::load_state(ui.ctx(), text_id).unwrap_or_default();
                            state
                                .cursor
                                .set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(end))));
                            state.store(ui.ctx(), text_id);
                            ui.memory_mut(|m| m.request_focus(text_id));
                            reader.selection = Some([0, end]);
                            reader.copied = false;
                        }
                        if touch_button(ui, tl_id!("ui.copy"), ButtonKind::Secondary, reader.selection.is_some(), &t).clicked()
                            && let Some(range) = reader.selection
                        {
                            action = Some(Action::Copy(passage(&page.text, range)));
                        }
                        if touch_button(ui, tl_id!("ui.highlight"), ButtonKind::Secondary, reader.selection.is_some(), &t).clicked()
                            && let Some(selection) = reader.selection
                        {
                            action = Some(Action::Mark(MarkEdit::Range { selection, remove: false }));
                        }
                        if let Some(range) = reader.selection.filter(|range| contains_mark(&page.highlights, *range))
                            && touch_button(ui, tl_id!("ui.research.unhighlight"), ButtonKind::Secondary, true, &t).clicked()
                        {
                            action = Some(Action::Mark(MarkEdit::Range { selection: range, remove: true }));
                        }
                        if touch_button(ui, tl_id!("ui.paper.pdf_quote_clip"), ButtonKind::Secondary, reader.selection.is_some(), &t).clicked()
                            && let Some(range) = reader.selection
                        {
                            action = Some(Action::SelectQuote(index, range));
                        }
                        if reader.copied {
                            ui.label(tl_id!("ui.pdf_copied"));
                        }
                    });
                    let requested = reader.reveal_range.take();
                    if let Some([start, end]) = requested {
                        let mut state = egui::TextEdit::load_state(ui.ctx(), text_id).unwrap_or_default();
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(start), egui::text::CCursor::new(end))));
                        state.store(ui.ctx(), text_id);
                        ui.memory_mut(|m| m.request_focus(text_id));
                        reader.selection = Some([start, end]);
                    }
                    let mut text = page.text.as_str();
                    let mut layout = |ui: &Ui, buf: &dyn egui::TextBuffer, width: f32| {
                        let job = highlighted_text(buf.as_str(), &page.highlights, t.text, width);
                        ui.fonts_mut(|fonts| fonts.layout_job(job))
                    };
                    // Keep the search and selection controls in reach while
                    // jumping to a passage near the bottom of a long sheet.
                    let max_height =
                        (crate::modal::responsive_body_max_height(ctx.content_rect().height(), 0.94, false) - ui.min_rect().height()).max(120.);
                    egui::ScrollArea::vertical().id_salt(text_id.with("viewport")).max_height(max_height).show(ui, |ui| {
                        let out = egui::TextEdit::multiline(&mut text).id(text_id).desired_width(ui.available_width()).layouter(&mut layout).show(ui);
                        if let Some([start, _]) = requested {
                            let rect = out.galley.pos_from_cursor(egui::text::CCursor::new(start)).translate(out.galley_pos.to_vec2());
                            ui.scroll_to_rect(rect, Some(egui::Align::Center));
                        }
                        if let Some(cursor) = out.cursor_range.filter(|_| out.response.has_focus() || out.response.dragged()) {
                            let range = cursor.as_sorted_char_range();
                            let selection = (!range.is_empty()).then_some([range.start.0, range.end.0]);
                            if selection != reader.selection {
                                reader.selection = selection;
                                reader.copied = false;
                            }
                        }
                    });
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    for (tab, label) in
                        [(Tab::Pages, tl_id!("ui.pdf_sheets")), (Tab::Outline, tl_id!("ui.pdf_outline")), (Tab::Marks, tl_id!("ui.pdf_marks"))]
                    {
                        ui.selectable_value(&mut reader.tab, tab, egui::RichText::new(label).size(15.0));
                    }
                });
                let field = ui.add(
                    egui::TextEdit::singleline(&mut reader.query)
                        .id(Id::unique("pdf-reader-search"))
                        .hint_text(if reader.tab == Tab::Pages {
                            format!("{}  ·  #42", tl_id!("ui.search"))
                        } else {
                            tl_id!("ui.search").to_owned()
                        })
                        .desired_width(ui.available_width())
                        .char_limit(180),
                );
                reader.refresh_results();
                let Some(results) = &reader.results else { return };
                let count = results.matches.len();
                result_controls(ui, &mut reader.offset, count, &t);
                for &(index, ref detail) in results.matches.iter().skip(reader.offset).take(BATCH) {
                    let row = &reader.rows[index];
                    ui.push_id(index, |ui| {
                        egui::Frame::NONE.fill(t.faint).corner_radius(14).inner_margin(10).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let label = if row.sheet.src.starts_with("assets/leaf-") { tl_id!("ui.pdf_leaf") } else { tl_id!("ui.page") };
                            let title = format!("{} {}", label, index + 1);
                            let title = if detail.is_empty() { title } else { format!("{title}   ·   {detail}") };
                            if ui
                                .add_sized(
                                    vec2(ui.available_width(), 44.0),
                                    egui::Button::new(egui::RichText::new(title).size(15.0).color(t.text).strong())
                                        .fill(t.panel)
                                        .stroke(egui::Stroke::NONE)
                                        .corner_radius(10)
                                        .wrap(),
                                )
                                .clicked()
                            {
                                action = Some(Action::Open(index));
                            }
                            ui.horizontal_wrapped(|ui| {
                                if row.page.as_ref().is_some_and(|p| !p.text.is_empty())
                                    && touch_button(ui, tl_id!("ui.pdf_text_read"), ButtonKind::Secondary, true, &t).clicked()
                                {
                                    reader.current = Some(index);
                                    reader.hits = if results.tab == Tab::Pages && sheet_number(&results.needle).is_none() {
                                        row.page.as_ref().map(|p| match_ranges(&p.text, &results.needle, usize::MAX)).unwrap_or_default()
                                    } else {
                                        Vec::new()
                                    };
                                    reader.hit_index = 0;
                                    reader.reveal_range = reader.hits.first().copied();
                                    reader.selection = None;
                                    reader.copied = false;
                                }
                                if row.sheet.src.contains(".printout-")
                                    && touch_button(
                                        ui,
                                        tl_id!("ui.paper.pdf_figure"),
                                        if reader.prefer_figure { ButtonKind::Primary } else { ButtonKind::Secondary },
                                        true,
                                        &t,
                                    )
                                    .clicked()
                                {
                                    action = Some(Action::StartFigure(index));
                                }
                                if writable && touch_button(ui, tl_id!("ui.pdf_write_after"), ButtonKind::Secondary, true, &t).clicked() {
                                    action = Some(Action::Insert(index));
                                }
                            });
                        });
                    });
                }
                if result_controls(ui, &mut reader.offset, count, &t) {
                    field.scroll_to_me(Some(egui::Align::Min));
                }
                if count == 0 {
                    let needle = &results.needle;
                    ui.label(match reader.tab {
                        Tab::Outline if needle.is_empty() => tl_id!("ui.pdf_no_outline"),
                        Tab::Marks if needle.is_empty() => tl_id!("ui.pdf_no_marks"),
                        _ => tl_id!("ui.pdf_blank_result"),
                    });
                }
            });
        let mut close = res.closed || res.backdrop_clicked;
        match action {
            Some(Action::Open(index)) => {
                let area = bounds(&reader.rows[index].sheet, self.workspace.margin);
                let view = self.page_view_rect.map_or(vec2(820., 620.), |r| r.size());
                self.set_zoom_percent(crate::minimap::compute_fit_zoom_percent(area, view));
                self.fit_page_width = false;
                self.pending_fit_bounds = Some(area);
                close = true;
            }
            Some(Action::Insert(index)) => {
                let sheet = reader.rows[index].sheet.clone();
                self.insert_writing_sheet(&sheet);
                close = true;
            }
            Some(Action::Copy(text)) => {
                if self.clipboard.is_available() {
                    match self.clipboard.set_text(&text) {
                        Ok(()) => reader.copied = true,
                        Err(err) => self.complain(&err),
                    }
                } else {
                    ctx.copy_text(text);
                    reader.copied = true;
                }
            }
            Some(Action::Mark(edit)) => {
                if let Some(index) = reader.current
                    && let Some(page) = &reader.rows[index].page
                    && let Some(ed) = &self.editor
                {
                    let mut p = params(&[("path", &path_str(&ed.dir)), ("key", &page.key)]);
                    if let MarkEdit::Range { selection: [a, b], remove } = edit {
                        p.insert("start".into(), a.to_string());
                        p.insert("end".into(), b.to_string());
                        if remove {
                            p.insert("remove".into(), "true".into());
                        }
                    } else {
                        p.insert("clear".into(), "true".into());
                    }
                    if let Some(Output::Json(raw)) = self.run("page.pdf_highlight", &p)
                        && let Ok(spans) = serde_json::from_value(raw)
                        && let Some(page) = &mut self.workspace.reader.rows[index].page
                    {
                        page.highlights = spans;
                        self.workspace.reader.results = None;
                    }
                }
            }
            Some(Action::StartFigure(index)) => {
                reader.figure = self.editor.as_ref().and_then(|ed| FigureSelection::load(&ed.dir, &reader.rows[index].sheet.src));
                if reader.figure.is_none() {
                    self.complain(tl_id!("ui.paper.pdf_excerpt_unavailable"));
                }
            }
            Some(Action::SelectQuote(index, range)) => {
                reader.clip = self.editor.as_ref().and_then(|ed| reader.rows[index].page.as_ref().and_then(|page| Clip::text(&ed.dir, page, range)));
                if reader.clip.is_none() {
                    self.complain(tl_id!("ui.paper.pdf_excerpt_unavailable"));
                }
            }
            Some(Action::SelectFigure) => {
                reader.clip = self.editor.as_ref().and_then(|ed| reader.figure.as_ref()?.make_clip(&ed.dir));
                if reader.clip.is_none() {
                    self.complain(tl_id!("ui.paper.pdf_excerpt_unavailable"));
                }
            }
            Some(Action::SaveExcerpt(new_note)) => {
                if let Some(clip) = reader.clip.take() {
                    if self.paste_pdf_excerpt(clip, new_note).is_none() {
                        self.complain(tl_id!("ui.paper.pdf_excerpt_unavailable"));
                    }
                    close = true;
                }
            }
            None => {}
        }
        if close {
            self.workspace.reader = Reader::default();
        }
        !close
    }
}

impl Row {
    fn description(&self, tab: Tab, needle: &str) -> Option<String> {
        let mut parts = Vec::<String>::new();
        if tab != Tab::Marks
            && let Some(page) = &self.page
        {
            parts.extend(page.headings.iter().cloned());
            if tab == Tab::Pages
                && let Some([start, end]) = first_match(&page.text, needle)
            {
                let from = start.saturating_sub(28);
                let mut snippet = passage(&page.text, [from, end + 70]);
                if from > 0 {
                    snippet.insert(0, '…');
                }
                parts.insert(0, snippet);
            }
        }
        if tab != Tab::Outline {
            if self.ink == 1 {
                parts.push(tl_id!("ui.pdf_one_stroke").to_owned());
            } else if self.ink > 1 {
                parts.push(crate::i18n::format_message_id("ui.pdf_ink_count", &[("count", &self.ink.to_string())]));
            }
            parts.extend(self.notes.iter().cloned());
            if let Some(page) = &self.page {
                for span in &page.highlights {
                    parts.push(passage(&page.text, *span));
                }
            }
        }
        if !needle.is_empty() {
            parts.retain(|d| d.to_lowercase().contains(needle));
        }
        if parts.is_empty() && (tab != Tab::Pages || !needle.is_empty()) {
            return None;
        }
        let text = parts.join("   ·   ");
        let mut summary: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(110).collect();
        if summary.chars().count() == 110 {
            summary.push('…');
        }
        Some(summary)
    }
}

fn passage(text: &str, [a, b]: [usize; 2]) -> String {
    text.chars().skip(a).take(b.saturating_sub(a)).collect()
}

fn highlighted_text(text: &str, spans: &[[usize; 2]], foreground: egui::Color32, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let mut chars = text.chars();
    let mut start = 0;
    for &[a, b] in spans.iter().chain(std::iter::once(&[text.chars().count(); 2])) {
        let plain: String = chars.by_ref().take(a.saturating_sub(start)).collect();
        let highlighted: String = chars.by_ref().take(b.saturating_sub(a)).collect();
        for (s, color, background) in
            [(plain, foreground, egui::Color32::TRANSPARENT), (highlighted, egui::Color32::BLACK, egui::Color32::from_rgb(255, 224, 118))]
        {
            if !s.is_empty() {
                job.append(&s, 0., egui::TextFormat { font_id: egui::FontId::proportional(17.), color, background, ..Default::default() });
            }
        }
        start = b;
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reader_search_handles_unicode_offsets_and_sheet_numbers() {
        let src = "İstanbul — ΣΧΕΔΙΟ, Résumé · λ = 2π";
        for (needle, found) in [("résumé", "Résumé"), ("λ", "λ"), ("i", "İ"), ("σχεδιο", "ΣΧΕΔΙΟ")] {
            assert_eq!(passage(src, first_match(src, needle).expect("match")), found);
        }
        assert_eq!(first_match(src, ""), None);
        assert_eq!(first_match(src, "absent"), None);
        let mut reader = Reader::default();
        for n in 1..=1000 {
            reader.rows.push(Row {
                sheet: Sheet { src: format!("lecture-{n}"), x: 0., y: 0., width: 100., height: 100. },
                page: None,
                ink: 0,
                notes: vec![format!("Week {n}")],
            });
        }
        reader.refresh_results();
        assert_eq!(reader.results.as_ref().expect("pages").matches.len(), 1000);
        reader.offset = BATCH;
        reader.refresh_results();
        assert_eq!(reader.offset, BATCH);
        reader.query = "#1000".into();
        reader.refresh_results();
        assert_eq!(reader.offset, 0);
        assert_eq!(reader.results.as_ref().expect("jump").matches, vec![(999, "Week 1000".to_owned())]);
        reader.query = "#0".into();
        reader.refresh_results();
        assert!(reader.results.as_ref().expect("out of range").matches.is_empty());
        reader.tab = Tab::Marks;
        reader.query = "week 619".into();
        reader.refresh_results();
        assert_eq!(reader.results.as_ref().expect("note").matches, vec![(618, "Week 619".to_owned())]);
    }

    #[test]
    fn reader_search_handles_repeated_matches_and_partial_highlight_removal() {
        let text = "İ λλ λ İλ";
        assert_eq!(match_ranges(text, "λ", usize::MAX), vec![[2, 3], [3, 4], [5, 6], [8, 9]]);
        assert_eq!(match_ranges(text, "i", 2), vec![[0, 1], [7, 8]]);
        assert_eq!(match_ranges(text, "λ", 1), vec![[2, 3]]);
        assert!(match_ranges(text, "", 10).is_empty());
        assert!(match_ranges(text, "λ", 0).is_empty());
        assert!(!contains_mark(&[[0, 1], [4, 6]], [1, 4]));
        assert!(contains_mark(&[[0, 1], [4, 6]], [1, 5]));
    }

    #[test]
    fn text_selections_are_character_offsets_and_leave_the_source_intact() {
        let text = "Résumé · λ = 2π";
        assert_eq!(passage(text, [9, 15]), "λ = 2π");
        let job = highlighted_text(text, &[[0, 6], [9, 15]], egui::Color32::WHITE, 300.);
        assert_eq!(job.text, text);
        assert_eq!(job.sections.len(), 3);
        assert_eq!(job.sections[0].format.background, job.sections[2].format.background);
    }
}
