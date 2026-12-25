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
    /// 16 x 20
    MusicNote,
    /// 25 x 12, filled to `percent` (0 to 100)
    Battery { percent: u8 },
    /// 18 x 16, with up to three sound waves, struck through when muted
    Speaker { waves: u8, muted: bool },
    /// 18 x 17
    Headphones,
    /// 14 x 14, a diagonal cross
    Xmark,
    /// 16 x 16, the `fraction` (0 to 1) of a countdown that remains, over a
    /// faint full circle
    Ring { fraction: f32 },
    /// 24 x 24, a thinner ring with room inside for two digits
    Dial { fraction: f32 },
    /// 16 x 16, a calendar page
    Calendar,
    /// 11 x 16, struck through when muted
    Microphone { muted: bool },
    /// 10 x 12
    ArrowDown,
    /// 17 x 14, an open tray
    Tray,
    /// 16 x 16, a check mark in a filled circle
    Check,
    /// 34 x 42, a page with a folded corner
    Page,
    /// 42 x 34
    Folder,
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
        Glyph::MusicNote => note(&mut pb),
        Glyph::Battery { percent } => {
            battery(canvas, percent, color, ts);
            return;
        }
        Glyph::Speaker { waves, muted } => {
            speaker(canvas, waves, muted, color, ts);
            return;
        }
        Glyph::Headphones => {
            headphones(canvas, color, ts);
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
        Glyph::Calendar => {
            calendar(canvas, color, ts);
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
        Glyph::Tray => {
            tray(canvas, color, ts);
            return;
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
        Glyph::Page => {
            page(canvas, color, ts);
            return;
        }
        Glyph::Folder => {
            folder(canvas, color, ts);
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

/// An eighth note. Every part winds clockwise so the overlaps stay filled.
fn note(pb: &mut PathBuilder) {
    if let Some(head) = tiny_skia::Rect::from_ltrb(-7.5, 2.0, 1.8, 10.0) {
        pb.push_oval(head);
    }
    pb.move_to(-0.4, -9.0);
    pb.quad_to(-0.4, -10.2, 0.8, -10.0);
    pb.cubic_to(2.0, -6.0, 8.0, -5.5, 7.6, 0.5);
    pb.quad_to(7.4, 2.6, 6.2, 3.6);
    pb.cubic_to(7.0, -1.0, 4.5, -3.0, 1.8, -3.6);
    pb.line_to(1.8, 6.0);
    pb.line_to(-0.4, 6.0);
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

fn headphones(canvas: &mut PixmapMut, color: Color, ts: Transform) {
    let mut band = PathBuilder::new();
    arc(&mut band, (0.0, 0.4), 7.8, 160.0, 220.0);
    stroke(canvas, band, 1.7, color, ts);
    for x in [-8.6, 4.2] {
        let cup = Rect::new(x, 0.6, 4.4, 7.8);
        if let Some(path) = shape::continuous_rect(cup, 1.8) {
            shape::fill(canvas, &path, color, ts);
        }
    }
}

fn calendar(canvas: &mut PixmapMut, color: Color, ts: Transform) {
    let page = Rect::new(-6.9, -5.9, 13.8, 13.0);
    if let Some(path) = shape::continuous_rect(page, 3.4) {
        let mut paint = Paint::default();
        paint.set_color(color);
        let line = Stroke {
            width: 1.7,
            ..Stroke::default()
        };
        canvas.stroke_path(&path, &paint, &line, ts, None);
    }
    let head = Rect::new(-6.4, -5.4, 12.8, 3.9);
    if let Some(path) = shape::continuous_rect(head, 1.6) {
        shape::fill(canvas, &path, color, ts);
    }
    for x in [-3.6, 3.6] {
        let mut pb = PathBuilder::new();
        pb.move_to(x, -7.6);
        pb.line_to(x, -5.0);
        stroke(canvas, pb, 1.7, color, ts);
    }
    let day = Rect::new(0.9, 1.6, 3.2, 3.2);
    if let Some(path) = shape::continuous_rect(day, 0.9) {
        shape::fill(canvas, &path, color, ts);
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

fn tray(canvas: &mut PixmapMut, color: Color, ts: Transform) {
    let mut outline = PathBuilder::new();
    outline.move_to(-7.6, 0.6);
    outline.line_to(-5.2, -5.0);
    outline.quad_to(-4.8, -6.0, -3.8, -6.0);
    outline.line_to(3.8, -6.0);
    outline.quad_to(4.8, -6.0, 5.2, -5.0);
    outline.line_to(7.6, 0.6);
    stroke(canvas, outline, 1.6, color, ts);
    // The front, with the notch that makes it a tray.
    let mut front = PathBuilder::new();
    front.move_to(-7.6, 0.6);
    front.line_to(-3.1, 0.6);
    front.quad_to(-2.6, 3.0, 0.0, 3.0);
    front.quad_to(2.6, 3.0, 3.1, 0.6);
    front.line_to(7.6, 0.6);
    front.line_to(7.6, 4.4);
    front.quad_to(7.6, 6.2, 5.8, 6.2);
    front.line_to(-5.8, 6.2);
    front.quad_to(-7.6, 6.2, -7.6, 4.4);
    front.close();
    if let Some(path) = front.clone().finish() {
        shape::fill(canvas, &path, color, ts);
    }
    stroke(canvas, front, 1.6, color, ts);
}

/// Darker, for the parts of a page or folder that lie behind.
fn shaded(color: Color, by: f32) -> Color {
    Color::from_rgba(
        color.red() * by,
        color.green() * by,
        color.blue() * by,
        color.alpha(),
    )
    .unwrap_or(color)
}

fn page(canvas: &mut PixmapMut, color: Color, ts: Transform) {
    const FOLD: f32 = 10.0;
    let (x, y, round) = (17.0, 21.0, 4.0);
    let mut sheet = PathBuilder::new();
    sheet.move_to(-x + round, -y);
    sheet.line_to(x - FOLD, -y);
    sheet.line_to(x, -y + FOLD);
    sheet.line_to(x, y - round);
    sheet.quad_to(x, y, x - round, y);
    sheet.line_to(-x + round, y);
    sheet.quad_to(-x, y, -x, y - round);
    sheet.line_to(-x, -y + round);
    sheet.quad_to(-x, -y, -x + round, -y);
    sheet.close();
    if let Some(path) = sheet.finish() {
        shape::fill(canvas, &path, color, ts);
    }
    let mut fold = PathBuilder::new();
    fold.move_to(x - FOLD, -y);
    fold.line_to(x, -y + FOLD);
    fold.line_to(x - FOLD + 2.5, -y + FOLD);
    fold.quad_to(x - FOLD, -y + FOLD, x - FOLD, -y + FOLD - 2.5);
    fold.close();
    if let Some(path) = fold.finish() {
        shape::fill(canvas, &path, shaded(color, 0.72), ts);
    }
}

fn folder(canvas: &mut PixmapMut, color: Color, ts: Transform) {
    let back = shaded(color, 0.78);
    for (rect, radius, color) in [
        (Rect::new(-21.0, -17.0, 18.0, 12.0), 4.0, back),
        (Rect::new(-21.0, -13.0, 42.0, 28.0), 4.5, back),
        (Rect::new(-21.0, -8.5, 42.0, 25.5), 4.5, color),
    ] {
        if let Some(path) = shape::continuous_rect(rect, radius) {
            shape::fill(canvas, &path, color, ts);
        }
    }
}
