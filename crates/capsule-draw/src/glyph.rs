// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{shape, Color, PixmapMut, Transform};
use capsule_core::Rect;
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, Stroke};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Glyph {
    /// 22 x 30
    Pause,
    /// 24 x 30
    Play,
    /// 30 x 17
    Previous,
    /// 30 x 17
    Next,
    /// 25 x 12, filled to `percent` (0 to 100)
    Battery { percent: u8 },
    /// 18 x 16, with up to three sound waves, struck through when muted
    Speaker { waves: u8, muted: bool },
    /// 14 x 14, a diagonal cross
    Xmark,
    /// 16 x 16, the `fraction` (0 to 1) of a countdown that remains, over a
    /// faint full circle
    Ring { fraction: f32 },
    /// 24 x 24, a thinner ring with room inside for two digits
    Dial { fraction: f32 },
    /// 11 x 16, struck through when muted
    Microphone { muted: bool },
    /// 10 x 12
    ArrowDown,
    /// 16 x 16, a check mark in a filled circle
    Check,
    /// 13 x 16, a padlock whose shackle has risen by `open` (0 to 1)
    Lock { open: f32 },
    /// 22 x 11, the app's own mark: a pill with its waveform
    Pill,
    /// 14 x 14, an arrow for a location, struck through as far as `crossed`
    /// (0 to 1)
    Location { crossed: f32 },
    /// 14 x 14, a crescent
    Moon,
}

/// Draws a glyph centered on `center` at its natural size times `scale`.
pub fn draw(
    canvas: &mut PixmapMut,
    glyph: Glyph,
    center: (f32, f32),
    scale: f32,
    color: Color,
    ts: Transform,
) {
    // Everything below is drawn around the origin.
    let ts = ts.pre_translate(center.0, center.1).pre_scale(scale, scale);
    let mut pb = PathBuilder::new();
    match glyph {
        Glyph::Pause => {
            for x in [-11.0, 2.2] {
                let bar = Rect::new(x, -14.7, 8.8, 29.4);
                if let Some(path) = shape::continuous_rect(bar, 2.2) {
                    shape::fill(canvas, &path, color, ts);
                }
            }
            return;
        }
        Glyph::Play => triangle(&mut pb, -10.5, 12.6, 14.6, 2.6),
        Glyph::Next => {
            triangle(&mut pb, -15.0, 0.9, 8.8, 1.7);
            triangle(&mut pb, -0.3, 15.6, 8.8, 1.7);
        }
        Glyph::Previous => {
            triangle(&mut pb, 15.0, -0.9, 8.8, 1.7);
            triangle(&mut pb, 0.3, -15.6, 8.8, 1.7);
        }
        Glyph::Battery { percent } => {
            battery(canvas, percent, color, ts);
            return;
        }
        Glyph::Speaker { waves, muted } => {
            speaker(canvas, waves, muted, color, ts);
            return;
        }
        Glyph::Xmark => {
            for x in [-5.6, 5.6] {
                pb.move_to(x, -5.6);
                pb.line_to(-x, 5.6);
            }
            stroke(canvas, pb, 2.6, color, ts);
            return;
        }
        Glyph::Ring { fraction } => {
            ring(canvas, fraction, (6.75, 2.5), color, ts);
            return;
        }
        Glyph::Dial { fraction } => {
            ring(canvas, fraction, (10.9, 2.2), color, ts);
            return;
        }
        Glyph::Microphone { muted } => {
            microphone(canvas, muted, color, ts);
            return;
        }
        Glyph::ArrowDown => {
            pb.move_to(0.0, -5.0);
            pb.line_to(0.0, 4.6);
            pb.move_to(-4.0, 0.8);
            pb.line_to(0.0, 4.8);
            pb.line_to(4.0, 0.8);
            stroke(canvas, pb, 2.0, color, ts);
            return;
        }
        Glyph::Moon => {
            // Between two circles that cross at the tips.
            let arc =
                |pb: &mut PathBuilder, center: (f32, f32), radius: f32, from: f32, to: f32| {
                    for step in 0..=40 {
                        let (sin, cos) = (from + (to - from) * step as f32 / 40.0).sin_cos();
                        let at = (center.0 + radius * cos, center.1 + radius * sin);
                        if pb.is_empty() {
                            pb.move_to(at.0, at.1);
                        } else {
                            pb.line_to(at.0, at.1);
                        }
                    }
                };
            // The bite, seen from its own center, spans as far as the tips do.
            let (radius, bite, apart) = (7.0f32, 6.0f32, 4.6f32);
            let along = (radius * radius - bite * bite + apart * apart) / (2.0 * apart);
            let tip = (along / radius).acos();
            let inner = (radius * tip.sin()).atan2(along - apart);
            let turn = -std::f32::consts::FRAC_PI_4;
            let center = (apart * turn.cos(), apart * turn.sin());
            let around = std::f32::consts::TAU;
            arc(&mut pb, (0.0, 0.0), radius, turn + tip, turn + around - tip);
            arc(&mut pb, center, bite, turn + around - inner, turn + inner);
            pb.close();
        }
        Glyph::Check => {
            let mut disc = PathBuilder::new();
            disc.push_circle(0.0, 0.0, 8.0);
            if let Some(path) = disc.finish() {
                shape::fill(canvas, &path, color, ts);
            }
            pb.move_to(-3.4, 0.3);
            pb.line_to(-0.9, 2.9);
            pb.line_to(3.5, -2.9);
            stroke(canvas, pb, 1.9, Color::BLACK, ts);
            return;
        }
        Glyph::Lock { open } => {
            padlock(canvas, open, color, ts);
            return;
        }
        Glyph::Pill => {
            pill(canvas, color, ts);
            return;
        }
        Glyph::Location { crossed } => {
            location(canvas, crossed, color, ts);
            return;
        }
    }
    if let Some(path) = pb.finish() {
        shape::fill(canvas, &path, color, ts);
    }
}

/// An isosceles triangle from the vertical side at `base` to the point at
/// `tip`, `half` tall on each side of the axis, with rounded corners. A
/// mirrored triangle keeps the same winding, so overlapping ones merge.
fn padlock(canvas: &mut PixmapMut, open: f32, color: Color, ts: Transform) {
    let body = Rect::new(-6.25, -1.0, 12.5, 9.0);
    if let Some(path) = shape::continuous_rect(body, 2.2) {
        shape::fill(canvas, &path, color, ts);
    }
    // Closed, both legs reach into the body. Open, the right one is lifted out.
    let rise = 2.6 * open.clamp(0.0, 1.0);
    let top = -4.6 - rise;
    let mut pb = PathBuilder::new();
    pb.move_to(-3.8, 0.0);
    pb.line_to(-3.8, top);
    pb.cubic_to(-3.8, top - 4.8, 3.8, top - 4.8, 3.8, top);
    pb.line_to(3.8, -1.0 - 1.9 * rise);
    stroke(canvas, pb, 1.8, color, ts);
}

fn pill(canvas: &mut PixmapMut, color: Color, ts: Transform) {
    let body = Rect::new(-11.0, -5.5, 22.0, 11.0);
    if let Some(path) = shape::continuous_rect(body, 5.5) {
        shape::fill(canvas, &path, color, ts);
    }
    let mut bars = PathBuilder::new();
    for (i, half) in [0.6, 1.6, 2.6, 1.6, 0.6].into_iter().enumerate() {
        let x = 0.3 + 1.8 * i as f32;
        bars.move_to(x, -half);
        bars.line_to(x, half);
    }
    stroke(canvas, bars, 1.0, Color::BLACK, ts);
}

fn location(canvas: &mut PixmapMut, crossed: f32, color: Color, ts: Transform) {
    let mut arrow = PathBuilder::new();
    arrow.move_to(6.4, -6.4);
    arrow.line_to(-6.4, -0.8);
    arrow.line_to(0.2, -0.2);
    arrow.line_to(0.8, 6.4);
    arrow.close();
    if let Some(path) = arrow.clone().finish() {
        shape::fill(canvas, &path, color, ts);
    }
    // Takes the sharpness off the corners.
    stroke(canvas, arrow, 1.2, color, ts);
    let drawn = crossed.clamp(0.0, 1.0);
    if drawn <= 0.0 {
        return;
    }
    let end = -6.4 + 13.0 * drawn;
    for (width, color) in [(4.2, Color::BLACK), (1.7, color)] {
        let mut slash = PathBuilder::new();
        slash.move_to(-6.4, -6.4);
        slash.line_to(end, end);
        stroke(canvas, slash, width, color, ts);
    }
}

fn triangle(pb: &mut PathBuilder, base: f32, tip: f32, half: f32, round: f32) {
    let mut v = [(base, -half), (tip, 0.0), (base, half)];
    if tip < base {
        v.reverse();
    }
    for i in 0..3 {
        let (p, prev, next) = (v[i], v[(i + 2) % 3], v[(i + 1) % 3]);
        let toward = |q: (f32, f32)| {
            let (dx, dy) = (q.0 - p.0, q.1 - p.1);
            let k = round / dx.hypot(dy);
            (p.0 + dx * k, p.1 + dy * k)
        };
        let (a, b) = (toward(prev), toward(next));
        if i == 0 {
            pb.move_to(a.0, a.1);
        } else {
            pb.line_to(a.0, a.1);
        }
        pb.quad_to(p.0, p.1, b.0, b.1);
    }
    pb.close();
}

fn battery(canvas: &mut PixmapMut, percent: u8, color: Color, ts: Transform) {
    let mut dim = color;
    dim.set_alpha(color.alpha() * 0.45);

    let outline = Rect::new(-12.0, -5.5, 21.0, 11.0);
    if let Some(path) = shape::continuous_rect(outline, 3.2) {
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(dim);
        let stroke = tiny_skia::Stroke {
            width: 1.0,
            ..tiny_skia::Stroke::default()
        };
        canvas.stroke_path(&path, &paint, &stroke, ts, None);
    }
    let nub = Rect::new(10.7, -2.0, 1.6, 4.0);
    if let Some(path) = shape::continuous_rect(nub, 0.8) {
        shape::fill(canvas, &path, dim, ts);
    }
    let level = f32::from(percent.min(100)) / 100.0;
    let inner = Rect::new(-10.5, -4.0, 18.0 * level, 8.0);
    if let Some(path) = shape::continuous_rect(inner, 1.8) {
        shape::fill(canvas, &path, color, ts);
    }
}

fn stroke(canvas: &mut PixmapMut, pb: PathBuilder, width: f32, color: Color, ts: Transform) {
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    if let Some(path) = pb.finish() {
        canvas.stroke_path(&path, &paint, &stroke, ts, None);
    }
}

/// Part of a circle, clockwise in degrees from three o'clock. Short chords
/// are indistinguishable from a curve at glyph sizes.
fn arc(pb: &mut PathBuilder, (x, y): (f32, f32), radius: f32, from: f32, sweep: f32) {
    let steps = (sweep.abs() / 6.0).ceil().max(1.0) as u32;
    for i in 0..=steps {
        let (sin, cos) = (from + sweep * i as f32 / steps as f32)
            .to_radians()
            .sin_cos();
        let point = (x + radius * cos, y + radius * sin);
        if i == 0 {
            pb.move_to(point.0, point.1);
        } else {
            pb.line_to(point.0, point.1);
        }
    }
}

/// The body stays put while waves come and go.
fn speaker(canvas: &mut PixmapMut, waves: u8, muted: bool, color: Color, ts: Transform) {
    let mut body = PathBuilder::new();
    body.move_to(-8.4, -2.8);
    body.line_to(-5.6, -2.8);
    body.line_to(-1.6, -6.6);
    body.line_to(-1.6, 6.6);
    body.line_to(-5.6, 2.8);
    body.line_to(-8.4, 2.8);
    body.close();
    if let Some(path) = body.clone().finish() {
        shape::fill(canvas, &path, color, ts);
    }
    // Stroking the outline rounds its corners.
    stroke(canvas, body, 1.4, color, ts);
    if muted {
        let line = |canvas: &mut PixmapMut, width, color| {
            let mut pb = PathBuilder::new();
            pb.move_to(-8.0, -7.4);
            pb.line_to(3.6, 7.4);
            stroke(canvas, pb, width, color, ts);
        };
        // The gap that separates the slash from the speaker, on a black island.
        line(canvas, 4.2, Color::BLACK);
        line(canvas, 1.7, color);
        return;
    }
    for radius in [3.4, 6.4, 9.4].into_iter().take(usize::from(waves)) {
        let mut pb = PathBuilder::new();
        arc(&mut pb, (-1.4, 0.0), radius, -44.0, 88.0);
        stroke(canvas, pb, 1.5, color, ts);
    }
}

fn ring(
    canvas: &mut PixmapMut,
    fraction: f32,
    (radius, width): (f32, f32),
    color: Color,
    ts: Transform,
) {
    let mut faint = color;
    faint.set_alpha(color.alpha() * 0.28);
    let mut track = PathBuilder::new();
    track.push_circle(0.0, 0.0, radius);
    stroke(canvas, track, width, faint, ts);
    let fraction = fraction.clamp(0.0, 1.0);
    if fraction > 0.0 {
        let mut left = PathBuilder::new();
        arc(&mut left, (0.0, 0.0), radius, -90.0, 360.0 * fraction);
        stroke(canvas, left, width, color, ts);
    }
}

fn microphone(canvas: &mut PixmapMut, muted: bool, color: Color, ts: Transform) {
    if let Some(path) = shape::continuous_rect(Rect::new(-2.6, -7.8, 5.2, 9.6), 2.6) {
        shape::fill(canvas, &path, color, ts);
    }
    let mut stand = PathBuilder::new();
    arc(&mut stand, (0.0, -0.6), 4.9, 0.0, 180.0);
    stand.move_to(0.0, 4.3);
    stand.line_to(0.0, 7.0);
    stand.move_to(-2.5, 7.2);
    stand.line_to(2.5, 7.2);
    stroke(canvas, stand, 1.4, color, ts);
    if muted {
        for (width, color) in [(4.0, Color::BLACK), (1.6, color)] {
            let mut slash = PathBuilder::new();
            slash.move_to(-5.6, -6.8);
            slash.line_to(5.6, 6.8);
            stroke(canvas, slash, width, color, ts);
        }
    }
}
