//! A transient connection between the selected library card and the live page.
use crate::theme::Tokens;
use egui::{Context, Id, LayerId, Order, Rect, Stroke, StrokeKind};
use std::path::{Path, PathBuf};

const DURATION: f64 = 0.22;
const KEY: &str = "folio-thumbnail-transition";
const PAGE_FADE: &str = "folio-page-fade";

#[derive(Clone)]
struct Transition {
    path: PathBuf,
    card: Rect,
    started: f64,
    opening: bool,
    active: bool,
    seen_frame: u64,
}

pub(super) fn card(ctx: &Context, path: &Path, rect: Rect) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| {
        if let Some(mut state) = d.get_temp::<Transition>(Id::new(KEY))
            && state.path == path
        {
            state.card = rect;
            state.seen_frame = frame;
            d.insert_temp(Id::new(KEY), state);
        }
    });
}

pub(super) fn begin(ctx: &Context, path: &Path, rect: Rect) {
    let options = crate::app::folio::options(ctx);
    if options.reduce_motion || options.low_power {
        return;
    }
    let started = ctx.input(|i| i.time);
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| {
        d.insert_temp(Id::new(KEY), Transition { path: path.to_path_buf(), card: rect, started, opening: true, active: true, seen_frame: frame })
    });
}

/// Paint after the canvas and library, without taking input or delaying page changes.
pub(crate) fn paint(ctx: &Context, page: Option<&Path>, page_rect: Option<Rect>, tokens: &Tokens) {
    let options = crate::app::folio::options(ctx);
    let now = ctx.input(|i| i.time);
    let previous = ctx.data_mut(|d| {
        let old = d.get_temp::<Option<PathBuf>>(Id::new("folio-transition-page")).flatten();
        d.insert_temp(Id::new("folio-transition-page"), page.map(Path::to_path_buf));
        old
    });
    let mut state = ctx.data(|d| d.get_temp::<Transition>(Id::new(KEY)));
    if options.reduce_motion || options.low_power || page.is_none() {
        ctx.data_mut(|d| d.remove::<f64>(Id::new(PAGE_FADE)));
    } else if previous.as_deref() != page && !state.as_ref().is_some_and(|s| s.active && Some(s.path.as_path()) == page) {
        ctx.data_mut(|d| d.insert_temp(Id::new(PAGE_FADE), now));
    }
    if let Some(frame) = page_rect
        && let Some(since) = ctx.data(|d| d.get_temp::<f64>(Id::new(PAGE_FADE)))
    {
        let remaining = (1.0 - (now - since) / 0.16).clamp(0.0, 1.0) as f32;
        if remaining > 0.0 {
            ctx.layer_painter(LayerId::new(Order::Middle, Id::new(PAGE_FADE))).rect_filled(
                frame.intersect(ctx.content_rect()),
                0,
                tokens.editor.gamma_multiply(0.16 * remaining * remaining),
            );
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
    if let Some(s) = &mut state {
        if previous.as_deref() == Some(s.path.as_path()) && page.is_none() {
            s.opening = false;
            s.active = true;
            s.started = now;
        }
        if options.reduce_motion || options.low_power || page.is_some_and(|p| p != s.path) {
            s.active = false;
        }
        let fraction = ((now - s.started) / DURATION).clamp(0.0, 1.0) as f32;
        if s.active && fraction < 1.0 && !s.opening && s.seen_frame != ctx.cumulative_frame_nr() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else if s.active && fraction < 1.0 {
            let progress = if s.opening { fraction } else { 1.0 - fraction };
            let eased = progress * progress * (3.0 - 2.0 * progress);
            let target = page_rect.unwrap_or_else(|| ctx.content_rect()).intersect(ctx.content_rect());
            let rect = Rect::from_min_max(s.card.min + (target.min - s.card.min) * eased, s.card.max + (target.max - s.card.max) * eased);
            let alpha = if s.opening { 1.0 - fraction } else { fraction };
            let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("folio-transition-overlay")));
            painter.rect_stroke(rect, 9.0 * (1.0 - eased), Stroke::new(2.0, tokens.accent.gamma_multiply(alpha)), StrokeKind::Inside);
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else {
            s.active = false;
        }
        ctx.data_mut(|d| d.insert_temp(Id::new(KEY), s.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    #[test]
    fn transition_is_short_and_disabled_by_accessibility_and_power_options() {
        let ctx = Context::default();
        let rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(80.0, 100.0));
        let page = Path::new("/notebook/page");
        begin(&ctx, page, rect);
        assert!(ctx.data(|d| d.get_temp::<Transition>(Id::new(KEY))).is_some());
        let tokens = crate::theme::Theme::DEFAULT.tokens();
        paint(&ctx, Some(page), Some(rect.expand(100.0)), &tokens);
        assert!(ctx.data(|d| d.get_temp::<Transition>(Id::new(KEY))).is_some_and(|s| s.active));
        ctx.data_mut(|d| d.insert_temp(Id::new("folio-options"), nocturne_engine::folio::FolioOptions { reduce_motion: true, ..Default::default() }));
        paint(&ctx, Some(page), Some(rect), &tokens);
        assert!(!ctx.data(|d| d.get_temp::<Transition>(Id::new(KEY))).is_some_and(|s| s.active));
        ctx.data_mut(|d| d.remove::<Transition>(Id::new(KEY)));
        begin(&ctx, page, rect);
        assert!(ctx.data(|d| d.get_temp::<Transition>(Id::new(KEY))).is_none());
    }
}
