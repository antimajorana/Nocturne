//! Rasterize typed text with the same fonts used by the editor for PDF export.

use egui::{Context, Pos2, text::LayoutJob};
use std::io::Cursor;

const SCALE: f32 = 2.0;
const MAX_DIM: usize = 4096;
const MAX_PIXELS: usize = 8_000_000;

/// Returns grayscale PNG bytes as lowercase hex, followed by its width and height in points.
pub(super) fn raster(ctx: &Context, job: LayoutJob) -> Option<(String, f32, f32)> {
    if job.text.is_empty() || job.text.len() > 100_000 || !job.wrap.max_width.is_finite() || job.wrap.max_width <= 0.0 {
        return None;
    }
    let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
    let atlas = ctx.fonts(|fonts| fonts.image());
    let bounds = if galley.mesh_bounds.is_positive() { galley.rect.union(galley.mesh_bounds) } else { galley.rect };
    let w = (bounds.width() * SCALE).ceil().max(1.0) as usize;
    let h = (bounds.height() * SCALE).ceil().max(1.0) as usize;
    if w > MAX_DIM || h > MAX_DIM || w.checked_mul(h)? > MAX_PIXELS {
        return None;
    }
    let mut pixels = vec![255_u8; w * h];
    for row in &galley.rows {
        let mesh = &row.visuals.mesh;
        for tri in mesh.indices.as_chunks::<3>().0.iter() {
            let Some(a) = mesh.vertices.get(tri[0] as usize) else { continue };
            let Some(b) = mesh.vertices.get(tri[1] as usize) else { continue };
            let Some(c) = mesh.vertices.get(tri[2] as usize) else { continue };
            let offset = row.pos.to_vec2() - bounds.min.to_vec2();
            let p = [(a.pos + offset) * SCALE, (b.pos + offset) * SCALE, (c.pos + offset) * SCALE];
            let area = cross(p[1] - p[0], p[2] - p[0]);
            if area.abs() < f32::EPSILON {
                continue;
            }
            let min_x = p.iter().map(|p| p.x).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
            let max_x = (p.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max).ceil().max(0.0) as usize).min(w);
            let min_y = p.iter().map(|p| p.y).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
            let max_y = (p.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max).ceil().max(0.0) as usize).min(h);
            for y in min_y..max_y {
                for x in min_x..max_x {
                    let point = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                    let wa = cross(p[1] - point, p[2] - point) / area;
                    let wb = cross(p[2] - point, p[0] - point) / area;
                    let wc = 1.0 - wa - wb;
                    if wa < -0.0001 || wb < -0.0001 || wc < -0.0001 {
                        continue;
                    }
                    // Galley vertices store pixel coordinates until epaint tessellates them.
                    let uv = a.uv.to_vec2() * wa + b.uv.to_vec2() * wb + c.uv.to_vec2() * wc;
                    let sx = (uv.x.floor().max(0.0) as usize).min(atlas.size[0].saturating_sub(1));
                    let sy = (uv.y.floor().max(0.0) as usize).min(atlas.size[1].saturating_sub(1));
                    if let Some(sample) = atlas.pixels.get(sy * atlas.size[0] + sx) {
                        pixels[y * w + x] = pixels[y * w + x].min(255 - sample.a());
                    }
                }
            }
        }
    }
    let image = image::GrayImage::from_raw(w as u32, h as u32, pixels)?;
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::ImageLuma8(image).write_to(&mut png, image::ImageFormat::Png).ok()?;
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(png.get_ref().len() * 2);
    for byte in png.into_inner() {
        write!(&mut hex, "{byte:02x}").ok()?;
    }
    Some((hex, w as f32 / SCALE, h as f32 / SCALE))
}

fn cross(a: egui::Vec2, b: egui::Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn french_text_raster_has_ink_and_white_background() {
        let ctx = Context::default();
        let mut result = None;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            result = raster(ui.ctx(), LayoutJob::simple("Élève déjà prêt".to_owned(), egui::FontId::proportional(18.0), egui::Color32::BLACK, 240.0))
        });
        output.textures_delta.clear();
        let (hex, width, height) = result.expect("rasterized text");
        let bytes: Vec<u8> =
            hex.as_bytes().as_chunks::<2>().0.iter().map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap()).collect();
        let image = image::load_from_memory(&bytes).unwrap().to_luma8();
        assert!(width > 0.0 && height > 0.0);
        assert!(image.pixels().any(|p| p[0] < 128));
        assert!(image.pixels().any(|p| p[0] == 255));
        assert!(image.pixels().any(|p| (1..255).contains(&p[0])), "the font atlas supplies antialiased glyph edges");
    }
}
