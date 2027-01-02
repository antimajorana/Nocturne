//! Rotate and Flip for a picture on the page (issue #273).
//!
//! A picture is turned by writing a turned copy beside the page and pointing the page at it,
//! not by changing the file the page named: the original stays in the page's `assets` folder,
//! so Undo has the very file it pointed at before, and a picture shared with another page or
//! linked from elsewhere is never changed under it. Neither page format has a way to say
//! "drawn turned" that the other could read, and a turned file reads the same everywhere.

use std::io::Cursor;

/// A gesture or explicit rotation from the picture menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Whole clockwise degrees, from -180 through 180.
    Angle(i16),
    /// A quarter turn clockwise.
    Right,
    /// A quarter turn anticlockwise.
    Left,
    /// Mirrored left to right.
    FlipHorizontal,
    /// Mirrored top to bottom.
    FlipVertical,
}

impl Turn {
    /// True for a quarter turn, which swaps the picture's width and height.
    pub fn swaps_sides(self) -> bool {
        matches!(self, Turn::Right | Turn::Left | Turn::Angle(-90 | 90))
    }

    /// What the turned copy's name says it is.
    fn tag(self) -> &'static str {
        match self {
            Turn::Right | Turn::Left | Turn::Angle(_) => "rotated",
            Turn::FlipHorizontal | Turn::FlipVertical => "flipped",
        }
    }
}

/// Keep the same display scale when the rotated bitmap gains transparent
/// corners. Missing dimensions continue to follow the picture's aspect ratio.
pub fn fit_box(how: Turn, width: &mut Option<f32>, height: &mut Option<f32>, source: (u32, u32)) {
    if how.swaps_sides() {
        std::mem::swap(width, height);
    } else if let Turn::Angle(degrees) = how
        && degrees % 90 != 0
    {
        let (w, h) = (f64::from(source.0), f64::from(source.1));
        if w == 0. || h == 0. {
            return;
        }
        let (s, c) = f64::from(degrees).to_radians().sin_cos();
        // Width or height can be absent, or be any finite f32 imported from
        // markup. Do not write an infinity or discard one side on overflow.
        let a = width.map(f64::from).unwrap_or_else(|| height.map(f64::from).unwrap_or(h) * w / h);
        let b = height.map(f64::from).unwrap_or(a * h / w);
        let new_width = (a * c.abs() + b * s.abs()) as f32;
        let new_height = (a * s.abs() + b * c.abs()) as f32;
        if new_width.is_finite() && new_height.is_finite() && new_width > 0. && new_height > 0. {
            *width = width.map(|_| new_width);
            *height = height.map(|_| new_height);
        }
    }
}

fn fits(w: u32, h: u32) -> bool {
    w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 32_000_000
}

fn rotated_size(w: u32, h: u32, angle: i16) -> Option<(u32, u32)> {
    // At shallow angles f32 can round an extent down to an integer before
    // ceil(), losing the final column and shifting the centre by half a pixel.
    let (width, height) = (f64::from(w), f64::from(h));
    let (s, c) = f64::from(angle).to_radians().sin_cos();
    let cols = (width * c.abs() + height * s.abs()).ceil() as u32;
    let rows = (width * s.abs() + height * c.abs()).ceil() as u32;
    fits(cols, rows).then_some((cols, rows))
}

/// Inverse mapping through pixel centres. Premultiply during interpolation
/// to avoid dark or coloured fringes where transparent pixels meet ink.
fn rotate_bitmap(input: image::DynamicImage, angle: i16, (cols, rows): (u32, u32)) -> image::DynamicImage {
    let source = input.into_rgba8();
    let (width, height) = (source.width() as f32, source.height() as f32);
    let (s, c) = f32::from(angle).to_radians().sin_cos();
    let rotated = image::RgbaImage::from_fn(cols, rows, |x, y| {
        let x = x as f32 + 0.5 - cols as f32 * 0.5;
        let y = y as f32 + 0.5 - rows as f32 * 0.5;
        let u = c * x + s * y + (width - 1.) * 0.5;
        let v = -s * x + c * y + (height - 1.) * 0.5;
        let (du, dv) = (u - u.floor(), v - v.floor());
        let mut sum = [0.0_f32; 4];
        for (dy, wy) in [(0, 1. - dv), (1, dv)] {
            for (dx, wx) in [(0, 1. - du), (1, du)] {
                let (i, j) = (u.floor() as i32 + dx, v.floor() as i32 + dy);
                let Some(pixel) = source.get_pixel_checked(i as u32, j as u32) else { continue };
                let weight = f32::from(pixel[3]) * wx * wy;
                for k in 0..3 {
                    sum[k] += f32::from(pixel[k]) * weight;
                }
                sum[3] += weight;
            }
        }
        let alpha = sum[3];
        if alpha < 0.5 {
            return image::Rgba([0; 4]);
        }
        let channel = |k: usize| (sum[k] / alpha).round() as u8;
        image::Rgba([channel(0), channel(1), channel(2), alpha.round() as u8])
    });
    image::DynamicImage::ImageRgba8(rotated)
}

/// Arbitrary angles use transparent PNG corners. Exact quarter turns and
/// flips retain the original JPEG encoding for photographs.
pub fn turn(bytes: &[u8], how: Turn) -> Result<(Vec<u8>, &'static str), String> {
    turn_with_size(bytes, how).map(|(bytes, ext, _)| (bytes, ext))
}

pub fn turn_with_size(bytes: &[u8], how: Turn) -> Result<(Vec<u8>, &'static str, (u32, u32)), String> {
    let format = image::guess_format(bytes).map_err(|e| e.to_string())?;
    if let Turn::Angle(n) = how
        && (n == 0 || !(-180..=180).contains(&n))
    {
        return Err("Invalid picture angle".into());
    }
    let (w, h) = image::ImageReader::with_format(Cursor::new(bytes), format).into_dimensions().map_err(|e| e.to_string())?;
    if !fits(w, h) {
        return Err("The picture is too large".into());
    }
    // Reject oversized destinations before allocating even the source.
    let output_size = match how {
        Turn::Angle(n) if n % 90 != 0 => rotated_size(w, h, n).ok_or("The rotated picture is too large")?,
        _ => (w, h),
    };
    let picture = image::load_from_memory_with_format(bytes, format).map_err(|e| e.to_string())?;
    let size = (picture.width(), picture.height());
    let turned = match how {
        Turn::Right | Turn::Angle(90) => picture.rotate90(),
        Turn::Left | Turn::Angle(-90) => picture.rotate270(),
        Turn::Angle(-180 | 180) => picture.rotate180(),
        Turn::Angle(n) => rotate_bitmap(picture, n, output_size),
        Turn::FlipHorizontal => picture.fliph(),
        Turn::FlipVertical => picture.flipv(),
    };
    let mut out = Cursor::new(Vec::new());
    if format == image::ImageFormat::Jpeg && !matches!(how, Turn::Angle(n) if n % 90 != 0) {
        let rgb = turned.to_rgb8();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92);
        encoder.encode_image(&rgb).map_err(|e| e.to_string())?;
        return Ok((out.into_inner(), "jpg", size));
    }
    turned.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok((out.into_inner(), "png", size))
}

/// The name the turned copy is offered under: `photo.png` becomes `photo-rotated.png`. A
/// copy of a copy keeps one tag, so turning a picture four times does not grow its name four
/// times; the store adds a number when the name is taken.
pub fn turned_name(src: &str, how: Turn, ext: &str) -> String {
    let file = src.rsplit('/').next().unwrap_or(src);
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let mut base = stem;
    for tag in ["-rotated", "-flipped"] {
        if let Some(cut) = base.find(tag) {
            base = &base[..cut];
        }
    }
    let base = if base.is_empty() { "picture" } else { base };
    format!("{base}-{}.{ext}", how.tag())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 3 by 2 picture whose top-left pixel is red and the rest white.
    fn picture() -> Vec<u8> {
        let mut img = image::RgbaImage::from_pixel(3, 2, image::Rgba([255, 255, 255, 255]));
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).expect("png");
        out.into_inner()
    }

    fn read(bytes: &[u8]) -> image::RgbaImage {
        image::load_from_memory(bytes).expect("read").to_rgba8()
    }

    fn red_at(img: &image::RgbaImage) -> (u32, u32) {
        img.enumerate_pixels().find(|(_, _, p)| p.0 == [255, 0, 0, 255]).map(|(x, y, _)| (x, y)).expect("the red pixel")
    }

    #[test]
    fn each_turn_moves_the_corner_where_it_should() {
        let src = picture();
        for (how, size, corner) in [
            (Turn::Right, (2, 3), (1, 0)),
            (Turn::Left, (2, 3), (0, 2)),
            (Turn::FlipHorizontal, (3, 2), (2, 0)),
            (Turn::FlipVertical, (3, 2), (0, 1)),
        ] {
            let (bytes, ext) = turn(&src, how).expect("turned");
            assert_eq!(ext, "png");
            let img = read(&bytes);
            assert_eq!(img.dimensions(), size, "{how:?}");
            assert_eq!(red_at(&img), corner, "{how:?}");
            assert_eq!(how.swaps_sides(), size != (3, 2));
        }
        // Four quarter turns are the picture again.
        let mut bytes = src.clone();
        for _ in 0..4 {
            bytes = turn(&bytes, Turn::Right).expect("turned").0;
        }
        assert_eq!(read(&bytes), read(&src));
    }

    #[test]
    fn precise_angle_rotates_about_the_center_with_transparent_padding() {
        let src = picture();
        let (bytes, ext) = turn(&src, Turn::Angle(45)).expect("diagonal");
        assert_eq!(ext, "png");
        let bitmap = read(&bytes);
        assert_eq!(bitmap.dimensions(), (4, 4));
        assert_eq!(bitmap.get_pixel(3, 0)[3], 0);
        assert!(bitmap.pixels().any(|p| p[3] > 0 && p[3] < 255));
        assert_eq!(read(&turn(&src, Turn::Angle(90)).expect("90").0), read(&turn(&src, Turn::Right).expect("right").0));
        for n in [0, 181, -181] {
            assert!(turn(&src, Turn::Angle(n)).is_err());
        }
        let (mut width, mut height) = (Some(30.), Some(20.));
        fit_box(Turn::Angle(45), &mut width, &mut height, (3, 2));
        assert_eq!(width, height);
        assert!((width.expect("width") - 35.355).abs() < 0.01);
    }

    #[test]
    fn diagonal_bounds_keep_the_last_column_and_reject_extreme_allocations() {
        assert_eq!(rotated_size(1948, 17, 1), Some((1949, 51)));
        assert_eq!(rotated_size(1948, 17, -1), Some((1949, 51)));
        assert!(fits(8_000, 4_000));
        assert!(!fits(0, 100));
        assert!(!fits(u32::MAX, u32::MAX));
        assert_eq!(rotated_size(8_000, 4_000, 45), None);
        let (mut width, mut height) = (Some(f32::MAX), Some(f32::MAX));
        fit_box(Turn::Angle(45), &mut width, &mut height, (3, 2));
        assert_eq!((width, height), (Some(f32::MAX), Some(f32::MAX)));
        width = None;
        height = Some(20.);
        fit_box(Turn::Angle(-45), &mut width, &mut height, (3, 2));
        assert!(width.is_none());
        assert!((height.expect("height") - 35.355).abs() < 0.01);
    }

    #[test]
    fn a_jpeg_stays_a_jpeg_and_nonsense_is_refused() {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 2, image::Rgb([10, 200, 30])));
        let mut jpeg = Cursor::new(Vec::new());
        img.write_to(&mut jpeg, image::ImageFormat::Jpeg).expect("jpeg");
        let (bytes, ext) = turn(&jpeg.into_inner(), Turn::Left).expect("turned");
        assert_eq!(ext, "jpg");
        assert_eq!(image::guess_format(&bytes).expect("format"), image::ImageFormat::Jpeg);
        assert_eq!(read(&bytes).dimensions(), (2, 4));
        assert!(turn(b"<svg xmlns='http://www.w3.org/2000/svg'/>", Turn::Right).is_err());
    }

    #[test]
    fn the_copy_is_named_after_the_picture_once() {
        assert_eq!(turned_name("assets/photo.png", Turn::Right, "png"), "photo-rotated.png");
        assert_eq!(turned_name("assets/photo-rotated.png", Turn::Left, "png"), "photo-rotated.png");
        assert_eq!(turned_name("assets/photo-rotated-2.jpg", Turn::FlipVertical, "jpg"), "photo-flipped.jpg");
        assert_eq!(turned_name("assets/scan.webp", Turn::FlipHorizontal, "png"), "scan-flipped.png");
        assert_eq!(turned_name("assets/.png", Turn::Right, "png"), "picture-rotated.png");
    }
}
