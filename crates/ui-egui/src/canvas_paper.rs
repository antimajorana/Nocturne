use crate::ribbon::{RuleLines, paint_paper_canvas};
use crate::theme::Tokens;
use egui::{Color32, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2, pos2, vec2};
use nocturne_store::page::CanvasLayout;

const MARGIN: f32 = 22.0;
// The title ends above the body origin, so the sheet needs room for it.
const TOP_MARGIN: f32 = 48.0;

pub(crate) fn sheet_size(layout: CanvasLayout) -> Option<Vec2> {
    match layout {
        CanvasLayout::Infinite => None,
        CanvasLayout::Portrait => Some(vec2(820.0, 1160.0)),
        CanvasLayout::Landscape => Some(vec2(1160.0, 820.0)),
        CanvasLayout::LetterPortrait => Some(vec2(830.0, 1074.0)),
        CanvasLayout::LetterLandscape => Some(vec2(1074.0, 830.0)),
        CanvasLayout::A3Portrait => Some(vec2(1160.0, 1640.0)),
        CanvasLayout::A3Landscape => Some(vec2(1640.0, 1160.0)),
        CanvasLayout::Square => Some(vec2(820.0, 820.0)),
        CanvasLayout::Widescreen => Some(vec2(1280.0, 720.0)),
    }
}

pub(crate) fn sheet_end(layout: CanvasLayout, content_bottom: f32) -> Option<f32> {
    let height = sheet_size(layout)?.y;
    let index = ((content_bottom + TOP_MARGIN + MARGIN).max(0.0) / height).floor();
    Some((index + 1.0) * height - TOP_MARGIN)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint(
    painter: &Painter,
    viewport: Rect,
    origin: Pos2,
    zoom: f32,
    sheet: Vec2,
    title_top: f32,
    rules: RuleLines,
    lines: (Color32, Color32),
    paper: Color32,
    t: &Tokens,
) {
    let clip = viewport.intersect(painter.clip_rect());
    if !clip.is_positive() {
        return;
    }
    let painter = painter.with_clip_rect(clip);
    // Existing freehand marks may sit outside a sheet. The narrow surround
    // stays close to the paper so those marks retain their contrast.
    painter.rect_filled(clip, 0.0, crate::theme::mix(paper, t.text, 0.07));
    let start = origin - vec2(MARGIN, TOP_MARGIN) * zoom;
    let sheet = sheet * zoom;
    // Contiguous guides keep the same paper beneath strokes spanning two sheets.
    let stride = sheet.y;
    // Visit only paper visible in this frame. Sheet breaks stay in page coordinates
    // while the camera moves. Ink and text keep their existing page coordinates.
    let first = ((clip.min.y - start.y) / stride).floor().max(0.0);
    let last = ((clip.max.y - start.y) / stride).floor().max(0.0);
    let mut page = first;
    while page <= last {
        let mut rect = Rect::from_min_size(pos2(start.x, start.y + page * stride), sheet);
        if page == 0.0 {
            rect.min.y = rect.min.y.min(title_top);
        }
        if rect.intersects(clip) {
            painter.rect_filled(rect, 0.0, paper);
            painter.rect_stroke(rect, 0.0, Stroke::new(1.0, lines.0), StrokeKind::Inside);
            if rules.on() {
                let visible = rect.intersect(clip);
                paint_paper_canvas(&painter.with_clip_rect(visible), visible, rules, zoom, origin, lines.0, lines.1);
            }
        }
        page += 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_dimensions_and_sheet_breaks_cover_every_layout() {
        assert_eq!(sheet_size(CanvasLayout::Infinite), None);
        assert_eq!(sheet_size(CanvasLayout::Portrait), Some(vec2(820.0, 1160.0)));
        assert_eq!(sheet_size(CanvasLayout::Landscape), Some(vec2(1160.0, 820.0)));
        for layout in CanvasLayout::ALL.into_iter().filter(|layout| *layout != CanvasLayout::Infinite) {
            let size = sheet_size(layout).expect("finite sheet");
            assert!(size.x > 0.0 && size.y > 0.0);
            let first_end = sheet_end(layout, 0.0).expect("first sheet");
            assert_eq!(sheet_end(layout, first_end + MARGIN).expect("next sheet"), first_end + size.y);
        }
        let portrait = sheet_size(CanvasLayout::LetterPortrait).expect("letter");
        let landscape = sheet_size(CanvasLayout::LetterLandscape).expect("letter");
        assert_eq!(portrait, vec2(landscape.y, landscape.x));
        let portrait = sheet_size(CanvasLayout::A3Portrait).expect("A3");
        let landscape = sheet_size(CanvasLayout::A3Landscape).expect("A3");
        assert_eq!(portrait, vec2(landscape.y, landscape.x));
    }
}
