//! Colour RGBA rasterizer for copied ink selections.
//!
//! Renders each stroke's closed outline (`nocturne_ink::shape::outline`) onto a transparent
//! RGBA canvas using non-zero winding scanline coverage with 4x vertical supersampling and
//! Porter-Duff source-over compositing, then encodes the result as PNG.

use crate::clipboard::Picture;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use nocturne_ink::{Stroke, shape};

/// Maximum pixel dimension along either axis for clipboard ink PNGs.
const MAX_SIDE: u32 = 4096;
/// Default rasterization scale (2x for crisp HiDPI / Retina pastes).
const DEFAULT_SCALE: f32 = 2.0;
/// Transparent margin around the ink bounds, in pixels.
const MARGIN: f32 = 8.0;
/// Sub-lines per pixel row for anti-aliased edges.
const SUB: usize = 4;
/// Coordinate sanity cap.
const SANE: f32 = 1.0e6;

/// Renders `strokes` in colour on a transparent background as a [`Picture`] (PNG + dimensions).
/// Returns `None` if `strokes` contains no finite geometry.
pub fn render_png(strokes: &[Stroke]) -> Option<Picture> {
    let mut polys: Vec<(Vec<(f32, f32)>, [f32; 4])> = Vec::new();
    let mut x0 = f32::MAX;
    let mut y0 = f32::MAX;
    let mut x1 = f32::MIN;
    let mut y1 = f32::MIN;

    for stroke in strokes {
        if stroke.dabs.is_empty() || !stroke.dabs.iter().all(|d| d.x.is_finite() && d.y.is_finite() && d.x.abs() < SANE && d.y.abs() < SANE) {
            continue;
        }
        let ring = shape::outline(stroke);
        if ring.len() < 3 || !ring.iter().all(|(x, y)| x.is_finite() && y.is_finite()) {
            continue;
        }
        for &(px, py) in &ring {
            x0 = x0.min(px);
            y0 = y0.min(py);
            x1 = x1.max(px);
            y1 = y1.max(py);
        }
        let r = f32::from(stroke.colour.0) / 255.0;
        let g = f32::from(stroke.colour.1) / 255.0;
        let b = f32::from(stroke.colour.2) / 255.0;
        let a = (stroke.tool.opacity() * stroke.opacity).clamp(0.0, 1.0);
        polys.push((ring, [r, g, b, a]));
    }
    if polys.is_empty() || !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return None;
    }

    let extent_x = (x1 - x0).max(1.0);
    let extent_y = (y1 - y0).max(1.0);
    let longest = extent_x.max(extent_y);
    let scale = DEFAULT_SCALE.min(((MAX_SIDE as f32 - 2.0 * MARGIN) / longest).max(0.05));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let width = ((extent_x * scale + 2.0 * MARGIN).ceil() as u32).clamp(1, MAX_SIDE);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let height = ((extent_y * scale + 2.0 * MARGIN).ceil() as u32).clamp(1, MAX_SIDE);
    let (w, h) = (width as usize, height as usize);

    // Premultiplied linear-ish RGBA accumulation buffer (r*a, g*a, b*a, a).
    let mut canvas = vec![0.0f32; w * h * 4];
    let mut stroke_cover = vec![0.0f32; w * h];
    let mut crossings: Vec<(f32, i32)> = Vec::new();
    let weight = 1.0 / SUB as f32;

    for (mut poly, [sr, sg, sb, sa]) in polys {
        for (px, py) in &mut poly {
            *px = (*px - x0) * scale + MARGIN;
            *py = (*py - y0) * scale + MARGIN;
        }
        let (left, top, right, bottom) =
            poly.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(x0, y0, x1, y1), (x, y)| (x0.min(*x), y0.min(*y), x1.max(*x), y1.max(*y)));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (first_x, last_x) = ((left.floor().max(0.0) as usize).min(w), (right.ceil().max(0.0) as usize).min(w));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let first = (top.floor().max(0.0)) as usize;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let last = (bottom.ceil().max(0.0) as usize).min(h);
        if first >= last {
            continue;
        }
        if first_x >= last_x {
            continue;
        }
        for row in first..last {
            stroke_cover[row * w + first_x..row * w + last_x].fill(0.0);
        }
        for row in first..last {
            for sub in 0..SUB {
                let y = row as f32 + (sub as f32 + 0.5) * weight;
                crossings.clear();
                for (i, a) in poly.iter().enumerate() {
                    let b = poly[(i + 1) % poly.len()];
                    if (a.1 <= y) != (b.1 <= y) {
                        let x = a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0);
                        crossings.push((x, if b.1 > a.1 { 1 } else { -1 }));
                    }
                }
                crossings.sort_by(|l, r| l.0.total_cmp(&r.0));
                let mut winding = 0;
                for pair in crossings.windows(2) {
                    winding += pair[0].1;
                    if winding != 0 {
                        fill_span(&mut stroke_cover[row * w..(row + 1) * w], pair[0].0, pair[1].0, weight);
                    }
                }
            }
            for x in first_x..last_x {
                let cov = stroke_cover[row * w + x].clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let src_a = (cov * sa).clamp(0.0, 1.0);
                let inv = 1.0 - src_a;
                let idx = (row * w + x) * 4;
                canvas[idx] = sr * src_a + canvas[idx] * inv;
                canvas[idx + 1] = sg * src_a + canvas[idx + 1] * inv;
                canvas[idx + 2] = sb * src_a + canvas[idx + 2] * inv;
                canvas[idx + 3] = src_a + canvas[idx + 3] * inv;
            }
        }
    }

    let mut rgba = vec![0u8; w * h * 4];
    for (src, dst) in canvas.as_chunks::<4>().0.iter().zip(rgba.as_chunks_mut::<4>().0.iter_mut()) {
        let a = src[3].clamp(0.0, 1.0);
        if a > 1e-5 {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                dst[0] = ((src[0] / a).clamp(0.0, 1.0) * 255.0).round() as u8;
                dst[1] = ((src[1] / a).clamp(0.0, 1.0) * 255.0).round() as u8;
                dst[2] = ((src[2] / a).clamp(0.0, 1.0) * 255.0).round() as u8;
                dst[3] = (a * 255.0).round() as u8;
            }
        }
    }

    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(&rgba, width, height, ExtendedColorType::Rgba8).ok()?;
    Some(Picture { png, width, height })
}

fn fill_span(row: &mut [f32], from: f32, to: f32, weight: f32) {
    let (from, to) = (from.max(0.0), to.min(row.len() as f32));
    if to <= from {
        return;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (first, last) = (from.floor() as usize, (to.ceil() as usize).min(row.len()));
    for (x, px) in row.iter_mut().enumerate().take(last).skip(first) {
        let covered = (to.min(x as f32 + 1.0) - from.max(x as f32)).clamp(0.0, 1.0);
        *px += covered * weight;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocturne_ink::{Dab, Rgb, Tool};

    #[test]
    fn separated_strokes_keep_their_own_coverage() {
        let mut left = Stroke::new(Tool::Pen, Rgb(255, 0, 0), 6.0);
        left.add(Dab::new(0.0, 0.0, 1.0));
        left.add(Dab::new(10.0, 0.0, 1.0));
        let mut right = Stroke::new(Tool::Pen, Rgb(0, 0, 255), 6.0);
        right.add(Dab::new(100.0, 0.0, 1.0));
        right.add(Dab::new(110.0, 0.0, 1.0));
        let pic = render_png(&[left, right]).expect("render");
        let image = image::load_from_memory(&pic.png).expect("png").to_rgba8();
        assert!(image.pixels().any(|p| p.0[0] > 200 && p.0[2] < 10 && p.0[3] > 200));
        assert!(image.pixels().any(|p| p.0[2] > 200 && p.0[0] < 10 && p.0[3] > 200));
        assert_eq!(image.get_pixel(pic.width / 2, pic.height / 2).0[3], 0);
    }

    #[test]
    fn renders_coloured_stroke_onto_transparent_png() {
        let blue = Rgb(0x18, 0x55, 0xc4);
        let mut s = Stroke::new(Tool::Pen, blue, 6.0);
        s.add(Dab::new(4112.0, 3000.0, 1.0));
        s.add(Dab::new(4212.0, 3000.0, 1.0));
        let pic = render_png(&[s]).expect("png rendered");
        assert!(pic.width > pic.height, "horizontal stroke should be wider than tall: {}x{}", pic.width, pic.height);
        let decoded = image::load_from_memory(&pic.png).expect("valid png").to_rgba8();
        assert_eq!(decoded.dimensions(), (pic.width, pic.height));
        // Corner pixel is transparent background.
        assert_eq!(decoded.get_pixel(0, 0).0[3], 0);
        // At least one pixel matches the stroke's blue colour.
        let has_blue = decoded.pixels().any(|p| {
            let [r, g, b, a] = p.0;
            a > 200 && r.abs_diff(blue.0) <= 3 && g.abs_diff(blue.1) <= 3 && b.abs_diff(blue.2) <= 3
        });
        assert!(has_blue, "rendered PNG must contain the stroke's colour");
    }
}
