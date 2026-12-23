// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{Color, Path, Pixmap, PixmapMut, Transform};
use capsule_core::Rect;
use tiny_skia::{
    FillRule, FilterQuality, Mask, Paint, PathBuilder, PixmapPaint, PremultipliedColorU8,
};

/// How far a continuous corner reaches along each side, beyond the radius.
/// 0.5 means the curve starts 1.5 radii from the corner.
const SMOOTHING: f32 = 0.5;

/// A rectangle with continuous (superellipse-like) corners. It becomes a true
/// capsule as `radius` reaches half the shorter side, with no visible jump.
pub fn continuous_rect(rect: Rect, radius: f32) -> Option<Path> {
    let Rect {
        x,
        y,
        width,
        height,
    } = rect;
    if !(width > 0.0 && height > 0.0 && x.is_finite() && y.is_finite()) {
        return None;
    }
    let half = width.min(height) / 2.0;
    let r = radius.clamp(0.0, half);
    let mut pb = PathBuilder::new();
    if r < 0.01 {
        return Some(PathBuilder::from_rect(tiny_skia::Rect::from_xywh(
            x, y, width, height,
        )?));
    }

    // Smoothing gives way as the room along the shorter side runs out, so the
    // shape slides into circular arcs.
    let s = SMOOTHING.min(half / r - 1.0).max(0.0);
    let p = (1.0 + s) * r;
    let alpha = std::f32::consts::FRAC_PI_4 * s;
    let (sin, cos) = alpha.sin_cos();
    let sweep = std::f32::consts::FRAC_PI_2 - 2.0 * alpha;
    let handle = 4.0 / 3.0 * (sweep / 4.0).tan() * r;
    let arc_start = (r * (1.0 - sin), r * (1.0 - cos));
    let arc_end = (arc_start.1, arc_start.0);
    let c = r * (alpha / 2.0).tan() * alpha.cos();
    let b = ((p - arc_start.0 - c) / 3.0).max(0.0);
    let a = 2.0 * b;

    // Each corner is described by (distance back along the incoming side,
    // distance along the outgoing side), so one set of numbers serves all four.
    let corners = [
        ((x + width, y), (1.0, 0.0), (0.0, 1.0)),
        ((x + width, y + height), (0.0, 1.0), (-1.0, 0.0)),
        ((x, y + height), (-1.0, 0.0), (0.0, -1.0)),
        ((x, y), (0.0, -1.0), (1.0, 0.0)),
    ];
    for (i, (v, e1, e2)) in corners.into_iter().enumerate() {
        let at = |(back, along): (f32, f32)| {
            (
                v.0 - e1.0 * back + e2.0 * along,
                v.1 - e1.1 * back + e2.1 * along,
            )
        };
        let start = at((p, 0.0));
        if i == 0 {
            pb.move_to(start.0, start.1);
        } else {
            pb.line_to(start.0, start.1);
        }
        let mut cubic = |c1, c2, end| {
            let (c1, c2, end) = (at(c1), at(c2), at(end));
            pb.cubic_to(c1.0, c1.1, c2.0, c2.1, end.0, end.1);
        };
        if s > 0.0 {
            cubic((p - a, 0.0), (p - a - b, 0.0), arc_start);
        }
        cubic(
            (arc_start.0 - handle * cos, arc_start.1 + handle * sin),
            (arc_end.0 + handle * sin, arc_end.1 - handle * cos),
            arc_end,
        );
        if s > 0.0 {
            cubic((0.0, p - a - b), (0.0, p - a), (0.0, p));
        }
    }
    pb.close();
    pb.finish()
}

pub fn fill(canvas: &mut PixmapMut, path: &Path, color: Color, ts: Transform) {
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    canvas.fill_path(path, &paint, FillRule::Winding, ts, None);
}

/// A soft shadow of `continuous_rect(rect, radius)`.
///
/// `blur` is the CSS blur radius in logical pixels. The shadow is rendered at
/// reduced resolution, which a blur hides, so it is cheap enough to redo while
/// the shape animates.
pub fn shadow(
    canvas: &mut PixmapMut,
    rect: Rect,
    radius: f32,
    offset_y: f32,
    blur: f32,
    color: Color,
    ts: Transform,
) {
    if color.alpha() <= 0.0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let sigma = (blur / 2.0).clamp(0.0, 100.0);
    let scale = (ts.sx * ts.sx + ts.ky * ts.ky).sqrt().max(0.01);
    // Low-resolution pixels per logical pixel: about 3 per sigma.
    let low = (3.0 / sigma.max(0.01)).min(scale);
    let margin = sigma * 3.0 + 2.0 / low;
    let left = rect.x - margin;
    let top = rect.y + offset_y - margin;
    let w = ((rect.width + 2.0 * margin) * low).ceil().min(2048.0) as u32;
    let h = ((rect.height + 2.0 * margin) * low).ceil().min(2048.0) as u32;
    let (Some(mut img), Some(path)) = (
        Pixmap::new(w, h),
        continuous_rect(Rect::new(margin, margin, rect.width, rect.height), radius),
    ) else {
        return;
    };
    fill(
        &mut img.as_mut(),
        &path,
        color,
        Transform::from_scale(low, low),
    );
    box_blur(img.data_mut(), w as usize, h as usize, sigma * low);
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    let place = ts.pre_translate(left, top).pre_scale(1.0 / low, 1.0 / low);
    canvas.draw_pixmap(0, 0, img.as_ref(), &paint, place, None);
}

/// Draws `layer`, a pixmap of the canvas's size, with an opacity, a blur in
/// physical pixels, and an optional clip path in logical coordinates.
pub fn composite(
    canvas: &mut PixmapMut,
    layer: &mut Pixmap,
    opacity: f32,
    blur: f32,
    clip: Option<&Path>,
    ts: Transform,
) {
    if opacity <= 0.0 {
        return;
    }
    if blur > 0.05 {
        let (w, h) = (layer.width() as usize, layer.height() as usize);
        blur_content(layer.pixels_mut(), w, h, blur.min(64.0));
    }
    let mask = match clip {
        Some(path) => {
            let Some(mut mask) = Mask::new(canvas.width(), canvas.height()) else {
                return;
            };
            mask.fill_path(path, FillRule::Winding, true, ts);
            Some(mask)
        }
        None => None,
    };
    let paint = PixmapPaint {
        opacity: opacity.min(1.0),
        ..PixmapPaint::default()
    };
    canvas.draw_pixmap(
        0,
        0,
        layer.as_ref(),
        &paint,
        Transform::identity(),
        mask.as_ref(),
    );
}

/// Blurs only the part of the layer that has something in it.
fn blur_content(pixels: &mut [PremultipliedColorU8], w: usize, h: usize, sigma: f32) {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (y, row) in pixels.chunks_exact(w).enumerate() {
        if let Some(first) = row.iter().position(|p| p.alpha() != 0) {
            let last = row.iter().rposition(|p| p.alpha() != 0).unwrap_or(first);
            x0 = x0.min(first);
            x1 = x1.max(last + 1);
            y0 = y0.min(y);
            y1 = y + 1;
        }
    }
    if x1 <= x0 {
        return;
    }
    let margin = (sigma * 3.0).ceil() as usize + 1;
    let (x0, y0) = (x0.saturating_sub(margin), y0.saturating_sub(margin));
    let (x1, y1) = ((x1 + margin).min(w), (y1 + margin).min(h));
    let (cw, ch) = (x1 - x0, y1 - y0);
    let mut crop = Vec::with_capacity(cw * ch * 4);
    for row in pixels.chunks_exact(w).skip(y0).take(ch) {
        for p in &row[x0..x1] {
            crop.extend_from_slice(&[p.red(), p.green(), p.blue(), p.alpha()]);
        }
    }
    box_blur(&mut crop, cw, ch, sigma);
    let mut src = crop.as_chunks::<4>().0.iter();
    for row in pixels.chunks_exact_mut(w).skip(y0).take(ch) {
        for (dst, s) in row[x0..x1].iter_mut().zip(&mut src) {
            let a = s[3];
            if let Some(c) =
                PremultipliedColorU8::from_rgba(s[0].min(a), s[1].min(a), s[2].min(a), a)
            {
                *dst = c;
            }
        }
    }
}

/// Three box passes approximate a Gaussian. The box edge is weighted by its
/// fraction so that an animated blur changes smoothly.
fn box_blur(data: &mut [u8], w: usize, h: usize, sigma: f32) {
    let exact = ((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0;
    if exact <= 0.01 || w == 0 || h == 0 {
        return;
    }
    let r = exact.floor() as usize;
    let frac = exact - r as f32;
    let mut line = vec![[0u8; 4]; w.max(h)];
    for _ in 0..3 {
        for y in 0..h {
            blur_line(data, y * w, 1, w, r, frac, &mut line);
        }
        for x in 0..w {
            blur_line(data, x, w, h, r, frac, &mut line);
        }
    }
}

fn blur_line(
    data: &mut [u8],
    start: usize,
    stride: usize,
    len: usize,
    r: usize,
    frac: f32,
    line: &mut [[u8; 4]],
) {
    for (i, px) in line.iter_mut().take(len).enumerate() {
        let at = (start + i * stride) * 4;
        px.copy_from_slice(&data[at..at + 4]);
    }
    let get = |i: isize| -> [u8; 4] {
        if i < 0 || i >= len as isize {
            [0; 4]
        } else {
            line[i as usize]
        }
    };
    let r = r as isize;
    let inv = 1.0 / (2.0 * r as f32 + 1.0 + 2.0 * frac);
    let mut sum = [0u32; 4];
    for i in -r..=r {
        for (s, v) in sum.iter_mut().zip(get(i)) {
            *s += u32::from(v);
        }
    }
    for i in 0..len as isize {
        let at = (start + i as usize * stride) * 4;
        let (before, after) = (get(i - r - 1), get(i + r + 1));
        for c in 0..4 {
            let edge = f32::from(before[c]) + f32::from(after[c]);
            data[at + c] = ((sum[c] as f32 + frac * edge) * inv + 0.5) as u8;
        }
        let leaving = get(i - r);
        for c in 0..4 {
            sum[c] = sum[c] + u32::from(after[c]) - u32::from(leaving[c]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the path covers the given point.
    fn covers(path: &Path, x: f32, y: f32) -> bool {
        let Some(mut mask) = Mask::new(200, 200) else {
            return false;
        };
        mask.fill_path(path, FillRule::Winding, false, Transform::identity());
        mask.data()[y as usize * 200 + x as usize] > 0
    }

    #[test]
    fn full_radius_is_a_true_capsule() {
        let path = continuous_rect(Rect::new(0.0, 0.0, 160.0, 60.0), 30.0).expect("path");
        let same = continuous_rect(Rect::new(0.0, 0.0, 160.0, 60.0), 500.0).expect("path");
        assert_eq!(path, same);
        // A point on the circle of radius 30 at 45 degrees from the left cap.
        let edge = 30.0 - 30.0 * std::f32::consts::FRAC_1_SQRT_2;
        assert!(covers(&path, edge + 1.5, edge + 1.5));
        assert!(!covers(&path, edge - 1.5, edge - 1.5));
        assert!(covers(&path, 80.0, 0.5));
    }

    #[test]
    fn corners_ease_in_past_the_radius() {
        let path = continuous_rect(Rect::new(0.0, 0.0, 190.0, 190.0), 40.0).expect("path");
        let b = path.bounds();
        assert_eq!((b.width().round(), b.height().round()), (190.0, 190.0));
        // The first segment starts 1.5 radii from the corner.
        assert_eq!(path.points()[0].x, 190.0 - 60.0);
    }

    #[test]
    fn shadow_and_composite_draw_something() {
        let mut canvas = Pixmap::new(100, 100).expect("canvas");
        shadow(
            &mut canvas.as_mut(),
            Rect::new(20.0, 20.0, 60.0, 60.0),
            12.0,
            5.0,
            20.0,
            Color::BLACK,
            Transform::identity(),
        );
        let below = canvas.pixels()[88 * 100 + 50].alpha();
        assert!(below > 0 && below < 200);

        let mut layer = Pixmap::new(100, 100).expect("layer");
        layer.fill(Color::WHITE);
        let mut out = Pixmap::new(100, 100).expect("canvas");
        composite(
            &mut out.as_mut(),
            &mut layer,
            0.5,
            3.0,
            None,
            Transform::identity(),
        );
        assert!((i32::from(out.pixels()[5050].alpha()) - 128).abs() <= 2);
    }
}
