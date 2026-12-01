//! Windows multi-format ink clipboard writer (`clipboard.win.rs`).
//!
//! Writes Nocturne's editable SVG as `CF_UNICODETEXT` and `image/svg+xml` alongside
//! `PNG` and `CF_DIBV5` in a single `OpenClipboard` session so Nocturne pastes editable
//! ink while Word, Paint, PowerPoint, and browsers paste a crisp image.

use crate::clipboard::Picture;
use clipboard_win::{Clipboard, formats, options, raw};

const BI_BITFIELDS: u32 = 3;
const LCS_SRGB: u32 = 0x7352_4742;

/// Writes `svg` and an optional rendered `png` to the Windows clipboard in one session.
pub(crate) fn set_ink(svg: &str, png: Option<&Picture>) -> Result<(), String> {
    let _clip = Clipboard::new_attempts(5).map_err(|e| e.to_string())?;
    raw::empty().map_err(|e| e.to_string())?;
    raw::set_string_with(svg, options::NoClear).map_err(|e| e.to_string())?;
    if nocturne_ink::svg::has_visible_outlines(svg)
        && let Some(svg_fmt) = raw::register_format("image/svg+xml")
    {
        let _ = raw::set_without_clear(svg_fmt.get(), svg.as_bytes());
    }
    if let Some(pic) = png {
        if let Some(png_fmt) = raw::register_format("PNG") {
            let _ = raw::set_without_clear(png_fmt.get(), &pic.png);
        }
        if let Some(dibv5) = png_to_dibv5(&pic.png) {
            let _ = raw::set_without_clear(formats::CF_DIBV5, &dibv5);
        }
    }
    Ok(())
}

/// Converts PNG bytes into a bottom-up 32-bit BGRA `CF_DIBV5` buffer.
fn png_to_dibv5(png: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(png).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let w_i32 = i32::try_from(w).ok()?;
    let h_i32 = i32::try_from(h).ok()?;
    let pixel_bytes = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    let image_size = u32::try_from(pixel_bytes).ok()?;
    let mut out = Vec::with_capacity(124 + pixel_bytes);

    // BITMAPV5HEADER (124 bytes, little-endian).
    out.extend_from_slice(&124u32.to_le_bytes()); // bV5Size
    out.extend_from_slice(&w_i32.to_le_bytes()); // bV5Width
    out.extend_from_slice(&h_i32.to_le_bytes()); // bV5Height (positive = bottom-up)
    out.extend_from_slice(&1u16.to_le_bytes()); // bV5Planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bV5BitCount
    out.extend_from_slice(&BI_BITFIELDS.to_le_bytes()); // bV5Compression
    out.extend_from_slice(&image_size.to_le_bytes()); // bV5SizeImage
    out.extend_from_slice(&0i32.to_le_bytes()); // bV5XPelsPerMeter
    out.extend_from_slice(&0i32.to_le_bytes()); // bV5YPelsPerMeter
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5ClrUsed
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5ClrImportant
    out.extend_from_slice(&0x00FF_0000u32.to_le_bytes()); // bV5RedMask
    out.extend_from_slice(&0x0000_FF00u32.to_le_bytes()); // bV5GreenMask
    out.extend_from_slice(&0x0000_00FFu32.to_le_bytes()); // bV5BlueMask
    out.extend_from_slice(&0xFF00_0000u32.to_le_bytes()); // bV5AlphaMask
    out.extend_from_slice(&LCS_SRGB.to_le_bytes()); // bV5CSType
    out.extend_from_slice(&[0u8; 36]); // bV5Endpoints (CIEXYZTRIPLE)
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5GammaRed
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5GammaGreen
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5GammaBlue
    out.extend_from_slice(&4u32.to_le_bytes()); // bV5Intent (LCS_GM_IMAGES)
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5ProfileData
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5ProfileSize
    out.extend_from_slice(&0u32.to_le_bytes()); // bV5Reserved
    debug_assert_eq!(out.len(), 124);

    // Bottom-up BGRA rows.
    for y in (0..h).rev() {
        for x in 0..w {
            let [r, g, b, a] = img.get_pixel(x, y).0;
            out.extend_from_slice(&[b, g, r, a]);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ink_raster;
    use nocturne_ink::{Dab, Rgb, Stroke, Tool};

    #[test]
    fn dibv5_header_and_pixel_buffer_have_expected_size() {
        let mut s = Stroke::new(Tool::Pen, Rgb(0x10, 0x20, 0x30), 4.0);
        s.add(Dab::new(0.0, 0.0, 1.0));
        s.add(Dab::new(20.0, 10.0, 1.0));
        let pic = ink_raster::render_png(&[s]).expect("png");
        let dib = png_to_dibv5(&pic.png).expect("dibv5");
        assert_eq!(dib.len(), 124 + (pic.width as usize) * (pic.height as usize) * 4);
        assert_eq!(u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]), 124);
    }
}
