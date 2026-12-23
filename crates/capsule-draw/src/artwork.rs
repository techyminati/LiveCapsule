// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{shape, Color, Pixmap, PixmapMut, Transform};
use capsule_core::Rect;
use image::{imageops, imageops::FilterType, RgbaImage};
use std::io::Cursor;
use tiny_skia::{FillRule, FilterQuality, IntSize, Paint, Pattern, SpreadMode};

const MAX_SIDE: u32 = 6000;
const MAX_ALLOC: u64 = 96 * 1024 * 1024;

/// Sizes kept ready, largest first. They include the on-screen sizes of the
/// compact (18) and expanded (54) artwork at scales 1 to 3, and neighbors are
/// close enough that bilinear sampling between them does not shimmer.
const LEVELS: [u32; 11] = [256, 208, 162, 132, 108, 81, 66, 54, 36, 27, 18];

/// Decoded album art, cropped square and kept small.
pub struct Artwork {
    levels: Vec<Pixmap>,
    accent: Color,
}

impl Artwork {
    /// `None` when the bytes are not a readable image.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        limits.max_alloc = Some(MAX_ALLOC);
        reader.limits(limits);
        let mut rgba = reader.decode().ok()?.into_rgba8();
        let (w, h) = rgba.dimensions();
        let side = w.min(h);
        if side == 0 {
            return None;
        }
        // Filtering premultiplied pixels keeps transparent edges from haloing.
        for p in rgba.pixels_mut() {
            let a = u16::from(p[3]);
            for c in &mut p.0[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
        let square =
            imageops::crop_imm(&rgba, (w - side) / 2, (h - side) / 2, side, side).to_image();
        let top = side.min(LEVELS[0]);
        let base = if side > top {
            imageops::resize(&square, top, top, FilterType::Lanczos3)
        } else {
            square
        };

        let accent = dominant(&base);
        let mut levels = Vec::new();
        for size in LEVELS.into_iter().filter(|&s| s < top) {
            levels.push(to_pixmap(imageops::resize(
                &base,
                size,
                size,
                FilterType::CatmullRom,
            ))?);
        }
        levels.insert(0, to_pixmap(base)?);
        Some(Self { levels, accent })
    }

    /// The artwork's most characteristic color, lightened until it reaches at
    /// least 4.5:1 on black.
    pub fn accent(&self) -> Color {
        self.accent
    }

    /// Draws the image in a `continuous_rect`. Must be cheap to call every frame.
    pub fn draw(
        &self,
        canvas: &mut PixmapMut,
        rect: Rect,
        radius: f32,
        opacity: f32,
        ts: Transform,
    ) {
        if opacity <= 0.0 {
            return;
        }
        let Some(path) = shape::continuous_rect(rect, radius) else {
            return;
        };
        let target = rect.width.max(rect.height) * ts.sx.hypot(ts.ky);
        // The smallest level that is not visibly below the size on screen.
        let Some(level) = self
            .levels
            .iter()
            .rev()
            .find(|l| l.width() as f32 >= target - 0.5)
            .or_else(|| self.levels.first())
        else {
            return;
        };
        let place = Transform::from_row(
            rect.width / level.width() as f32,
            0.0,
            0.0,
            rect.height / level.height() as f32,
            rect.x,
            rect.y,
        );
        let paint = Paint {
            shader: Pattern::new(
                level.as_ref(),
                SpreadMode::Pad,
                FilterQuality::Bilinear,
                opacity.min(1.0),
                place,
            ),
            anti_alias: true,
            ..Paint::default()
        };
        canvas.fill_path(&path, &paint, FillRule::Winding, ts, None);
    }
}

/// Expects premultiplied pixels.
fn to_pixmap(mut image: RgbaImage) -> Option<Pixmap> {
    // Resampling can overshoot a color past its alpha.
    for p in image.pixels_mut() {
        let a = p[3];
        for c in &mut p.0[..3] {
            *c = (*c).min(a);
        }
    }
    let size = IntSize::from_wh(image.width(), image.height())?;
    Pixmap::from_vec(image.into_raw(), size)
}

/// The most common vivid hue, or a light gray when the art has none.
fn dominant(image: &RgbaImage) -> Color {
    const BINS: usize = 24;
    let mut bins = [[0.0f32; 4]; BINS];
    for p in image.pixels() {
        let [r, g, b, _] = p.0.map(|c| f32::from(c) / 255.0);
        let max = r.max(g).max(b);
        let delta = max - r.min(g).min(b);
        if max < 0.2 || delta / max < 0.25 {
            continue;
        }
        let hue = if max == r {
            ((g - b) / delta).rem_euclid(6.0)
        } else if max == g {
            (b - r) / delta + 2.0
        } else {
            (r - g) / delta + 4.0
        };
        let weight = delta * delta / max;
        let bin = &mut bins[(hue / 6.0 * BINS as f32) as usize % BINS];
        for (sum, v) in bin.iter_mut().zip([r * weight, g * weight, b * weight]) {
            *sum += v;
        }
        bin[3] += weight;
    }

    let around = |i: usize| [(i + BINS - 1) % BINS, i, (i + 1) % BINS];
    let score = |i: usize| around(i).iter().map(|&j| bins[j][3]).sum::<f32>();
    let best = (0..BINS)
        .max_by(|&a, &b| score(a).total_cmp(&score(b)))
        .unwrap_or(0);
    let total = score(best);
    let pixels = (image.width() * image.height()) as f32;
    if total < pixels * 0.01 {
        return rgb([0.78, 0.78, 0.8]);
    }
    let mut color = [0.0; 3];
    for j in around(best) {
        for (c, v) in color.iter_mut().zip(bins[j]) {
            *c += v / total;
        }
    }
    // Bright enough to glow on black, then lightened until it is legible.
    let max = color.iter().copied().fold(0.01, f32::max);
    let mut color = color.map(|c| c * (0.9 / max).max(1.0));
    while luminance(color) < 0.22 {
        color = color.map(|c| c + (1.0 - c) * 0.1);
    }
    rgb(color)
}

fn rgb([r, g, b]: [f32; 3]) -> Color {
    let channel = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color::from_rgba8(channel(r), channel(g), channel(b), 255)
}

/// WCAG relative luminance.
fn luminance(color: [f32; 3]) -> f32 {
    let [r, g, b] = color.map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(color: [u8; 3], w: u32, h: u32) -> Vec<u8> {
        let img = RgbaImage::from_pixel(w, h, image::Rgba([color[0], color[1], color[2], 255]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png)
            .expect("encode");
        out.into_inner()
    }

    #[test]
    fn accent_reaches_contrast_on_black() {
        for color in [[20, 0, 120], [120, 0, 0], [0, 0, 0], [128, 128, 128]] {
            let art = Artwork::decode(&png(color, 40, 30)).expect("decode");
            let c = art.accent();
            let l = luminance([c.red(), c.green(), c.blue()]);
            assert!((l + 0.05) / 0.05 >= 4.5, "{color:?} gave {c:?}");
        }
    }

    #[test]
    fn keeps_a_small_square() {
        let art = Artwork::decode(&png([200, 100, 0], 700, 400)).expect("decode");
        assert!(art.levels.iter().all(|l| l.width() == l.height()));
        assert_eq!(art.levels[0].width(), 256);
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(Artwork::decode(b"").is_none());
        assert!(Artwork::decode(b"not an image at all").is_none());
        assert!(Artwork::decode(b"\x89PNG\r\n\x1a\n\0\0\0").is_none());
    }
}
