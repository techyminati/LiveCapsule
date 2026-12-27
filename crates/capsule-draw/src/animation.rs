// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The animated face of the face unlock, as vectors on a 432 unit square at 60
//! frames a second. The turning rings in the middle are ellipses, measured
//! frame by frame and packed in `assets/scan.bin`; everything else is geometry.

use crate::{Color, Pixmap, PixmapMut, Transform};
use capsule_core::Rect;
use std::time::Duration;
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, PremultipliedColorU8, Stroke};

/// The side of the square that everything here is measured on.
const SIDE: f32 = 432.0;
const LINE: f32 = 22.5;
const FPS: f32 = 60.0;

/// Which picture is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scan {
    /// The face at rest, which both animations start from.
    Still,
    /// Rings into a circle, with a check mark.
    Success,
    /// Rings, then back to a dim face that shakes its head.
    Failure,
}

impl Scan {
    fn frames(self) -> usize {
        match self {
            Self::Still => 1,
            Self::Success => 70,
            Self::Failure => 88,
        }
    }

    /// How long it plays. The last frame holds after that.
    pub fn length(self) -> Duration {
        Duration::from_secs_f32(self.frames() as f32 / FPS)
    }
}

/// The blue of everything in the pictures.
pub fn accent(alpha: f32) -> Color {
    let mut color = Color::from_rgba8(0x32, 0x99, 0xfd, 255);
    color.set_alpha(alpha.clamp(0.0, 1.0));
    color
}

/// Draws the frame `elapsed` into the animation, filling `place`.
pub fn draw(canvas: &mut PixmapMut, scan: Scan, elapsed: Duration, place: Rect, ts: Transform) {
    let ts = ts
        .pre_translate(place.x, place.y)
        .pre_scale(place.width / SIDE, place.height / SIDE);
    // Counted from 1, as the frames were measured.
    let frame = 1 + ((elapsed.as_secs_f32() * FPS) as usize).min(scan.frames() - 1);
    match (scan, frame) {
        (Scan::Still, _) => face(canvas, 0.0, 0.0, 1.0, 1.0, ts),
        // Both begin the same way: the corners close into a square.
        (_, 1..=10) => {
            let gone = FEATURES[frame - 1];
            let t = (frame - 1) as f32 / 9.0;
            face(canvas, t, 0.0, 1.0, gone, ts);
        }
        (_, 11) => outline(
            canvas,
            &Outline::SQUARE.toward(Outline::CIRCLE, 0.5),
            1.0,
            ts,
        ),
        (Scan::Success, 12..=42) => rings(canvas, frame - 12, ts),
        (Scan::Success, _) => {
            outline(canvas, &Outline::CIRCLE, 1.0, ts);
            check(canvas, CHECK[(frame - 43).min(CHECK.len() - 1)], ts);
        }
        (Scan::Failure, 12..=41) => rings(canvas, SUCCESS_RINGS + frame - 12, ts),
        (Scan::Failure, 42..=45) => {
            let k = (frame - 41) as f32 / 4.0;
            outline(canvas, &Outline::DIMMED.toward(Outline::SQUARE, k), DIM, ts);
        }
        (Scan::Failure, _) => {
            let at = frame - 46;
            let t = OPENING.get(at).copied().unwrap_or(0.0);
            let shake = f32::from(SHAKE.get(at).copied().unwrap_or(0));
            let features = APPEARING.get(at).copied().unwrap_or(DIM);
            face(canvas, t, shake, DIM, features, ts);
        }
    }
}

/// The eyes, nose and mouth as they fade behind the closing corners.
const FEATURES: [f32; 10] = [
    1.0, 1.0, 0.956, 0.869, 0.725, 0.546, 0.355, 0.191, 0.092, 0.0,
];
/// How much of the failed face is left.
const DIM: f32 = 0.415;
/// From frame 46 of a failure: how closed the corners still are, the features
/// coming back, and the head shaking.
const OPENING: [f32; 10] = [0.84, 0.67, 0.53, 0.41, 0.31, 0.22, 0.15, 0.07, 0.03, 0.0];
const APPEARING: [f32; 5] = [0.06, 0.147, 0.239, 0.327, 0.386];
const SHAKE: [i8; 38] = [
    0, 3, 6, 9, 12, 15, 18, 20, 13, 6, -1, -8, -14, -22, -28, -25, -18, -10, -3, 4, 11, 10, 6, 2,
    -3, -7, -12, -16, -20, -18, -15, -12, -8, -6, -4, -2, -1, 0,
];
/// How long the drawn part of the check mark is, from frame 43 of a success.
const CHECK: [f32; 23] = [
    0.0, 3.5, 9.0, 16.0, 26.0, 40.0, 54.0, 67.0, 83.0, 98.0, 112.0, 127.0, 137.0, 148.0, 158.0,
    166.0, 172.0, 177.0, 180.0, 183.0, 186.0, 187.0, 188.0,
];

fn stroke(canvas: &mut PixmapMut, path: PathBuilder, width: f32, color: Color, ts: Transform) {
    let Some(path) = path.finish() else { return };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    canvas.stroke_path(&path, &paint, &stroke, ts, None);
}

/// Four corner brackets and a face. At `closed` 1 the corners have met.
fn face(canvas: &mut PixmapMut, closed: f32, shake: f32, alpha: f32, features: f32, ts: Transform) {
    let ts = ts.pre_translate(shake, 0.0);
    let lerp = |a: f32, b: f32| a + (b - a) * closed;
    let square = Outline::SQUARE;
    let (left, top) = (square.cx - square.hw, square.cy - square.hh);
    let (rx, ry) = (lerp(47.0, square.rx), lerp(52.0, square.ry));
    let (across, down) = (lerp(123.0, square.cx), lerp(128.0, square.cy));
    let k = lerp(0.56, square.k);
    let mut pb = PathBuilder::new();
    pb.move_to(across, top);
    pb.line_to(left + rx, top);
    pb.cubic_to(
        left + rx * (1.0 - k),
        top,
        left,
        top + ry * (1.0 - k),
        left,
        top + ry,
    );
    pb.line_to(left, down);
    let Some(corner) = pb.finish() else { return };
    let mut paint = Paint::default();
    paint.set_color(accent(alpha));
    paint.anti_alias = true;
    let line = Stroke {
        width: LINE,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        let mirrored = ts
            .pre_translate(square.cx, square.cy)
            .pre_scale(x, y)
            .pre_translate(-square.cx, -square.cy);
        canvas.stroke_path(&corner, &paint, &line, mirrored, None);
    }
    if features <= 0.0 {
        return;
    }
    let mut pb = PathBuilder::new();
    for x in [145.5, 294.0] {
        pb.move_to(x, 141.0);
        pb.line_to(x, 182.0);
    }
    pb.move_to(229.0, 141.0);
    pb.line_to(198.5, 232.0);
    pb.line_to(229.0, 232.0);
    pb.move_to(140.0, 275.0);
    pb.cubic_to(176.0, 315.0, 263.0, 315.0, 299.0, 275.0);
    stroke(canvas, pb, LINE, accent(features), ts);
}

/// Anything between the rounded square that the corners make and a circle.
#[derive(Clone, Copy)]
struct Outline {
    cx: f32,
    cy: f32,
    hw: f32,
    hh: f32,
    /// The corner's reach along each side, and how full its curve is.
    rx: f32,
    ry: f32,
    k: f32,
}

impl Outline {
    const SQUARE: Self = Self {
        cx: 217.0,
        cy: 216.75,
        hw: 159.5,
        hh: 152.75,
        rx: 124.0,
        ry: 136.0,
        k: 0.6,
    };
    /// Where the success rings come to rest.
    const CIRCLE: Self = Self::round(217.5, 214.5, 161.2, 161.2);
    /// Where the failure rings come to rest.
    const DIMMED: Self = Self::round(216.0, 213.0, 159.5, 156.0);

    const fn round(cx: f32, cy: f32, hw: f32, hh: f32) -> Self {
        Self {
            cx,
            cy,
            hw,
            hh,
            rx: hw,
            ry: hh,
            k: 0.5523,
        }
    }

    fn toward(self, other: Self, t: f32) -> Self {
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        Self {
            cx: lerp(self.cx, other.cx),
            cy: lerp(self.cy, other.cy),
            hw: lerp(self.hw, other.hw),
            hh: lerp(self.hh, other.hh),
            rx: lerp(self.rx, other.rx),
            ry: lerp(self.ry, other.ry),
            k: lerp(self.k, other.k),
        }
    }
}

fn outline(canvas: &mut PixmapMut, o: &Outline, alpha: f32, ts: Transform) {
    let (l, r, t, b) = (o.cx - o.hw, o.cx + o.hw, o.cy - o.hh, o.cy + o.hh);
    let (cx, cy) = (o.rx * (1.0 - o.k), o.ry * (1.0 - o.k));
    let mut pb = PathBuilder::new();
    pb.move_to(l + o.rx, t);
    pb.line_to(r - o.rx, t);
    pb.cubic_to(r - cx, t, r, t + cy, r, t + o.ry);
    pb.line_to(r, b - o.ry);
    pb.cubic_to(r, b - cy, r - cx, b, r - o.rx, b);
    pb.line_to(l + o.rx, b);
    pb.cubic_to(l + cx, b, l, b - cy, l, b - o.ry);
    pb.line_to(l, t + o.ry);
    pb.cubic_to(l, t + cy, l + cx, t, l + o.rx, t);
    pb.close();
    stroke(canvas, pb, LINE, accent(alpha), ts);
}

fn check(canvas: &mut PixmapMut, length: f32, ts: Transform) {
    let points = [(156.5_f32, 223.5_f32), (204.5, 270.0), (282.0, 177.0)];
    let mut pb = PathBuilder::new();
    pb.move_to(points[0].0, points[0].1);
    // A line of no length still shows its round caps, as a dot.
    let mut left = length.max(0.1);
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let whole = (to.0 - from.0).hypot(to.1 - from.1);
        let share = (left / whole).min(1.0);
        pb.line_to(
            from.0 + (to.0 - from.0) * share,
            from.1 + (to.1 - from.1) * share,
        );
        left -= whole;
        if left <= 0.0 {
            break;
        }
    }
    stroke(canvas, pb, LINE, accent(1.0), ts);
}

const RINGS: &[u8] = include_bytes!("../assets/scan.bin");
/// How many of the packed frames belong to a success; the failure's follow.
const SUCCESS_RINGS: usize = 31;

/// The ellipses of one packed frame.
fn ring_frame(index: usize) -> &'static [[u8; 8]] {
    let mut rest = RINGS;
    for i in 0.. {
        let Some((&count, after)) = rest.split_first() else {
            break;
        };
        let Some((frame, after)) = after.split_at_checked(usize::from(count) * 8) else {
            break;
        };
        if i == index {
            return frame.as_chunks().0;
        }
        rest = after;
    }
    &[]
}

fn rings(canvas: &mut PixmapMut, index: usize, ts: Transform) {
    for &[cx, cy, rx, ry, turn, width, soft, alpha] in ring_frame(index) {
        let center = (f32::from(cx) + 100.0, f32::from(cy) + 100.0);
        let (rx, ry) = (f32::from(rx), f32::from(ry));
        let degrees = f32::from(turn) * 180.0 / 256.0;
        let (width, soft) = (f32::from(width) / 8.0, f32::from(soft) / 8.0);
        let alpha = f32::from(alpha) / 255.0;
        let Some(oval) = tiny_skia::Rect::from_xywh(-rx, -ry, 2.0 * rx, 2.0 * ry) else {
            continue;
        };
        let ts = ts
            .pre_translate(center.0, center.1)
            .pre_concat(Transform::from_rotate(degrees));
        let mut line = |width: f32, alpha: f32| {
            let mut pb = PathBuilder::new();
            pb.push_oval(oval);
            stroke(canvas, pb, width, accent(alpha), ts);
        };
        if soft < 1.0 {
            line(width, alpha);
        } else {
            // Three strokes on each other stand in for the motion blur.
            let each = 1.0 - (1.0 - alpha).cbrt();
            for width in [(width - soft).max(1.0), width, width + soft] {
                line(width, each);
            }
        }
    }
}

/// Puts `picture` on the canvas, tipped back about its top edge by `progress`
/// of `TILT` degrees and seen from `distance` pixels. The far end sinks into
/// the black behind it. `at` is the picture's top-left corner in pixels.
pub fn tilt(
    canvas: &mut PixmapMut,
    picture: &Pixmap,
    at: (f32, f32),
    progress: f32,
    distance: f32,
) {
    const TILT: f32 = 60.0;
    const FADE: f32 = 0.75;
    let progress = progress.clamp(0.0, 1.0);
    let (sin, cos) = (TILT * progress).to_radians().sin_cos();
    let (w, h) = (picture.width() as f32, picture.height() as f32);
    let (cw, ch) = (canvas.width() as usize, canvas.height() as usize);
    let source = picture.pixels();
    let get = |x: isize, y: isize| -> [f32; 4] {
        if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
            return [0.0; 4];
        }
        let p = source[y as usize * w as usize + x as usize];
        [p.red(), p.green(), p.blue(), p.alpha()].map(f32::from)
    };
    let out = canvas.pixels_mut();
    let first = at.1.floor().max(0.0) as usize;
    for row in first..ch.min((at.1 + h).ceil() as usize + 1) {
        let screen = row as f32 + 0.5 - at.1;
        // The row of the picture that lands here.
        let below = distance * cos - (screen - h / 2.0) * sin;
        if below <= 0.0 {
            continue;
        }
        let y = distance * screen / below;
        if !(0.0..h).contains(&y) {
            continue;
        }
        let near = distance / (distance + y * sin);
        let shade = 1.0 - FADE * progress * y / h;
        let half = w / 2.0 * near;
        let middle = at.0 + w / 2.0;
        let from = (middle - half).floor().max(0.0) as usize;
        let to = ((middle + half).ceil().max(0.0) as usize).min(cw);
        for column in from..to {
            let x = (column as f32 + 0.5 - middle) / near + w / 2.0;
            let (u, v) = (x - 0.5, y - 0.5);
            let (x0, y0) = (u.floor(), v.floor());
            let (fx, fy) = (u - x0, v - y0);
            let (x0, y0) = (x0 as isize, y0 as isize);
            let mut sum = [0.0; 4];
            for (dx, dy, weight) in [
                (0, 0, (1.0 - fx) * (1.0 - fy)),
                (1, 0, fx * (1.0 - fy)),
                (0, 1, (1.0 - fx) * fy),
                (1, 1, fx * fy),
            ] {
                for (s, c) in sum.iter_mut().zip(get(x0 + dx, y0 + dy)) {
                    *s += c * weight * shade;
                }
            }
            if sum[3] < 0.5 {
                continue;
            }
            let under = &mut out[row * cw + column];
            let keep = 1.0 - sum[3] / 255.0;
            let mix = |new: f32, old: u8| (new + f32::from(old) * keep).round().min(255.0) as u8;
            let alpha = mix(sum[3], under.alpha());
            if let Some(pixel) = PremultipliedColorU8::from_rgba(
                mix(sum[0], under.red()).min(alpha),
                mix(sum[1], under.green()).min(alpha),
                mix(sum[2], under.blue()).min(alpha),
                alpha,
            ) {
                *under = pixel;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(scan: Scan, millis: u64) -> Pixmap {
        let mut pixmap = Pixmap::new(108, 108).expect("pixmap");
        let place = Rect::new(0.0, 0.0, 108.0, 108.0);
        let at = Duration::from_millis(millis);
        draw(&mut pixmap.as_mut(), scan, at, place, Transform::identity());
        pixmap
    }

    #[test]
    fn every_ring_frame_is_packed() {
        for index in 0..SUCCESS_RINGS + 30 {
            assert!(!ring_frame(index).is_empty(), "frame {index}");
        }
        assert!(ring_frame(SUCCESS_RINGS + 30).is_empty());
    }

    #[test]
    fn both_start_from_the_still_and_hold_their_last_frame() {
        let still = picture(Scan::Still, 0);
        for scan in [Scan::Success, Scan::Failure] {
            assert_eq!(picture(scan, 0).data(), still.data());
            let end = scan.length().as_millis() as u64;
            assert_eq!(picture(scan, end).data(), picture(scan, end + 5000).data());
        }
    }

    #[test]
    fn a_tilt_of_nothing_copies_the_picture() {
        let still = picture(Scan::Still, 0);
        let mut canvas = Pixmap::new(108, 108).expect("canvas");
        tilt(&mut canvas.as_mut(), &still, (0.0, 0.0), 0.0, 600.0);
        assert_eq!(canvas.data(), still.data());
    }

    #[test]
    fn a_tilt_pushes_the_bottom_away() {
        let mut picture = Pixmap::new(100, 100).expect("picture");
        picture.fill(Color::WHITE);
        let mut canvas = Pixmap::new(100, 100).expect("canvas");
        tilt(&mut canvas.as_mut(), &picture, (0.0, 0.0), 1.0, 300.0);
        let width = |row: usize| {
            let row = &canvas.pixels()[row * 100..(row + 1) * 100];
            row.iter().filter(|p| p.alpha() > 0).count()
        };
        let last = (0..100)
            .rfind(|&row| width(row) > 0)
            .expect("something drawn");
        assert!(last < 90, "shorter: {last}");
        assert!(width(2) > width(last - 2) + 10);
        assert!(canvas.pixels()[2 * 100 + 50].alpha() > canvas.pixels()[last * 100 - 150].alpha());
    }
}
