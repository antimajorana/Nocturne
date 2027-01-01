//! Equation alignment and session-local proof folding over ordinary page blocks.

use std::ops::Range;
use std::path::Path;

use egui::{Id, Ui};
use nocturne_formats::Block;

/// Align plain rows at the first unescaped, top-level equals sign. Existing
/// environments and arrays retain their authored alignment.
pub(crate) fn align_equation(tex: &str) -> Option<String> {
    if tex.contains(r"\begin{") || tex.contains(r"\end{") || tex.contains(['&', '%']) {
        return None;
    }
    let mut chars = tex.char_indices().peekable();
    let mut rows = Vec::new();
    let (mut depth, mut start, mut equals) = (0usize, 0usize, None);
    while let Some((index, c)) = chars.next() {
        match c {
            '\\' => {
                if let Some((next, '\\')) = chars.peek().copied().filter(|_| depth == 0) {
                    rows.push((start, index, equals.take()));
                    chars.next();
                    start = next + 1;
                    if tex[start..].trim_start().starts_with('[') {
                        return None;
                    }
                } else if chars.peek().is_some_and(|(_, next)| !next.is_whitespace()) {
                    chars.next();
                }
            }
            '{' => depth += 1,
            '}' => depth = depth.checked_sub(1)?,
            '\n' if depth == 0 => {
                rows.push((start, index, equals.take()));
                start = index + 1;
            }
            '=' if depth == 0 && equals.is_none() => equals = Some(index),
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    rows.push((start, tex.len(), equals));
    rows.retain(|(start, end, _)| !tex[*start..*end].trim().is_empty());
    if rows.len() < 2 || rows.iter().any(|(_, _, equals)| equals.is_none()) {
        return None;
    }
    let rows = rows.into_iter().filter_map(|(start, end, equals)| {
        let equals = equals?;
        Some(format!("{} &= {}", tex[start..equals].trim(), tex[equals + 1..end].trim()).trim_start().to_owned())
    });
    Some(format!("\\begin{{aligned}}\n{}\n\\end{{aligned}}", rows.collect::<Vec<_>>().join(" \\\\\n")))
}

fn proof_heading(block: &Block) -> Option<(u8, String)> {
    let Block::Heading { level, spans } = block else { return None };
    let text: String = spans.iter().map(|span| span.text.as_str()).collect();
    let term = text.trim_start().split(|c: char| !c.is_alphabetic()).next()?.to_lowercase();
    ["proof", "preuve", "démonstration", &crate::tl_id!("ui.research.proof").to_lowercase()].contains(&term.as_str()).then_some((*level, text))
}

pub(crate) struct ProofFolds {
    headings: Vec<(usize, usize, Id, bool)>,
}

impl ProofFolds {
    pub(crate) fn new(ui: &Ui, page: &Path, blocks: &[Block], range: Range<usize>, caret: Option<usize>) -> Self {
        let jump = ui.data(|data| data.get_temp::<(std::path::PathBuf, usize)>(crate::preview::equation_jump_id()));
        let mut headings = Vec::new();
        let end = range.end.min(blocks.len());
        for start in range.start..end {
            let Some((level, text)) = proof_heading(&blocks[start]) else { continue };
            let until = (start + 1..end).find(|&index| matches!(&blocks[index], Block::Heading { level: next, .. } if *next <= level)).unwrap_or(end);
            let body = start + 1..until;
            if body.is_empty() {
                continue;
            }
            let id = proof_id(page, start, &text);
            let reveal =
                caret.is_some_and(|index| body.contains(&index)) || jump.as_ref().is_some_and(|(path, index)| path == page && body.contains(index));
            let folded = ui.data_mut(|data| {
                if reveal {
                    data.remove::<bool>(id);
                }
                data.get_temp::<bool>(id).unwrap_or_default()
            });
            headings.push((start, until, id, folded));
        }
        Self { headings }
    }

    pub(crate) fn hidden(&self, index: usize) -> bool {
        self.headings.iter().any(|&(start, end, _, folded)| folded && (start + 1..end).contains(&index))
    }

    pub(crate) fn toggle(&self, ui: &mut Ui, index: usize) -> Option<Range<usize>> {
        let &(_, end, id, folded) = self.headings.iter().find(|(start, _, _, _)| *start == index)?;
        let label = if folded { crate::tl_id!("ui.research.expand_proof") } else { crate::tl_id!("ui.research.fold_proof") };
        // A button in the document flow would move all following paragraphs
        // down relative to existing handwritten annotations, even when expanded.
        // Prefer the empty margin and use the trailing edge in a narrow pane.
        let row = ui.available_rect_before_wrap();
        let clip = ui.clip_rect();
        let mut c = egui::pos2(row.left() - 24., row.top() + 17.);
        // A left-hand pencil case can occupy an otherwise generous gutter.
        // Leave the proof accessible without moving text relative to the ink.
        let target = egui::Rect::from_center_size(c, egui::Vec2::splat(44.));
        let obstructed = ui.ctx().memory(|memory| {
            memory
                .areas()
                .visible_layer_ids()
                .iter()
                .any(|layer| layer.order == egui::Order::Foreground && memory.area_rect(layer.id).is_some_and(|rect| rect.intersects(target)))
        });
        if row.left() - clip.left() < 46. || obstructed {
            c.x = row.right().min(clip.right()) - 22.;
        }
        let rect = egui::Rect::from_center_size(c, egui::Vec2::splat(44.));
        let button = ui.interact(rect, ui.make_persistent_id(id), egui::Sense::click());
        button.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), folded, label));
        let ink = ui.visuals().widgets.active.fg_stroke;
        let painter = ui.painter_at(rect);
        if button.has_focus() || button.hovered() {
            painter.circle(c, 13., ui.visuals().faint_bg_color, (1., ink.color));
        }
        let offset = |x, y| c + if folded { egui::vec2(y, x) } else { egui::vec2(x, y) };
        painter.add(egui::Shape::line(vec![offset(-5., -2.5), offset(0., 2.5), offset(5., -2.5)], (1.8, ink.color)));
        if button.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label).clicked() {
            ui.data_mut(|data| data.insert_temp(id, !folded));
            ui.ctx().request_repaint();
            return (!folded).then_some(index + 1..end);
        }
        None
    }
}

fn proof_id(page: &Path, block: usize, title: &str) -> Id {
    Id::new(("proof-fold", page, block, title))
}

pub(crate) fn toggle_proof(ctx: &egui::Context, page: &Path, block: usize, heading: &Block) -> bool {
    let Some((_, text)) = proof_heading(heading) else { return false };
    let id = proof_id(page, block, &text);
    ctx.data_mut(|data| {
        let folded = data.get_temp::<bool>(id).unwrap_or_default();
        data.insert_temp(id, !folded);
    });
    ctx.request_repaint();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_fold_is_presentation_only_and_opens_for_a_research_jump() {
        let blocks =
            nocturne_formats::markdown::parse("### Theorem\n\n### Proof\n\nArgument\n\n#### Step\n\nStep details\n\n### Next theorem\n\nNew result");
        let page = Path::new("notes/algebra");
        let ctx = egui::Context::default();
        let folded = toggle_proof(&ctx, page, 1, &blocks[1]);
        assert!(folded);
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            let folds = ProofFolds::new(ui, page, &blocks, 0..blocks.len(), None);
            assert!(folds.hidden(2));
            assert!(folds.hidden(4));
            assert!(!folds.hidden(5));
            ui.data_mut(|data| data.insert_temp(crate::preview::equation_jump_id(), (page.to_path_buf(), 4usize)));
            let folds = ProofFolds::new(ui, page, &blocks, 0..blocks.len(), None);
            assert!(!folds.hidden(4));
        });
        frame.textures_delta.clear();
    }

    #[test]
    fn disclosure_is_a_touch_target_and_leaves_existing_ink_aligned() {
        use egui_kittest::{Harness, kittest::Queryable};
        let blocks = nocturne_formats::markdown::parse("### Proof\n\nArgument");
        let page = Path::new("notes/algebra");
        let mut h = Harness::builder().with_size(egui::vec2(320., 400.)).build_ui(|ui| {
            let folds = ProofFolds::new(ui, page, &blocks, 0..blocks.len(), None);
            let before = ui.cursor().min;
            let _ = folds.toggle(ui, 0);
            assert_eq!(before, ui.cursor().min);
            ui.heading("Proof");
            if !folds.hidden(1) {
                ui.label("Argument");
            }
        });
        let toggle = h.get_by_label("Collapse proof");
        assert_eq!(toggle.rect().size(), egui::Vec2::splat(44.));
        toggle.click();
        h.run_steps(3);
        assert!(h.query_by_label("Argument").is_none());
        h.get_by_label("Expand proof").click_accesskit();
        h.run_steps(3);
        assert!(h.query_by_label("Argument").is_some());
    }

    #[test]
    fn aligns_first_top_level_equals_and_preserves_groups() {
        let aligned = align_equation(" f_{x=y} = z = a\n g = {v=w}").expect("alignable");
        assert_eq!(aligned, "\\begin{aligned}\nf_{x=y} &= z = a \\\\\ng &= {v=w}\n\\end{aligned}");
        assert!(align_equation(&aligned).is_none());
        assert!(align_equation("").is_none());
        assert!(align_equation("Ordinary text\nwithout equations").is_none());
        assert!(align_equation(r"a=b \\ c=d").is_some());
        assert!(align_equation("a=b\n{c=d}").is_none());
        assert!(align_equation(r"a=b \\[2ex] c=d").is_none());
        let expected = vec![Block::MathBlock(nocturne_formats::equations::with_label(&aligned, "system"))];
        for format in nocturne_model::PageFormat::ALL {
            let body = nocturne_formats::boxes::write(format, &expected, None);
            let actual = nocturne_formats::boxes::read(format, &body).0;
            assert_eq!(actual, expected);
        }
    }
}
