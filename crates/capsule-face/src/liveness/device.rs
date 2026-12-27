// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Looks for a phone or tablet held up: a four-sided outline with the face
//! inside it. It only ever speaks against a face, so it keeps quiet when in
//! doubt: every side has to be there, without a long break.
//!
//! On a small gray copy of the picture: edges, then the straight lines they make
//! on each of the four sides of the face, then every way of closing four of them.

use crate::Frame;
use capsule_core::Rect;
use std::f32::consts::{FRAC_PI_2, PI};

/// Width of the gray copy.
const WIDTH: usize = 320;
/// Step in gray levels that makes an edge.
const EDGE: f32 = 12.0;

/// The limits on the outline: its short side over the picture's short side,
/// short side over long side, and how far a corner may be from square.
const MIN_SIZE: f32 = 0.15;
const MIN_ASPECT: f32 = 0.35;
const CORNER_TOLERANCE: f32 = 30.0 * PI / 180.0;
/// The face has to be mostly inside, and not tiny in it: a face on a screen
/// fills a good part of the screen, unlike a head before a door or a window.
const MIN_INSIDE: f32 = 0.8;
const MIN_FACE_WIDTH: f32 = 0.28;
/// Every side: the share that lies on an edge, and the longest break. A head in
/// front of a picture frame breaks its lower side where the neck crosses it.
const MIN_SUPPORT: f32 = 0.72;
const MIN_MEAN_SUPPORT: f32 = 0.82;
const MAX_GAP: f32 = 0.17;
/// And no break as wide as a neck, however long the side.
const MAX_GAP_TO_FACE: f32 = 0.35;
/// Lines that run on past the corners are a grid of panes or shelves, not the
/// outline of a thing.
const MAX_OVERRUNS: usize = 3;

/// Lines in both directions lean up to this far.
const MAX_LEAN: f32 = 36.0 * PI / 180.0;
const ANGLE_STEP: f32 = 1.5 * PI / 180.0;
const ANGLES: usize = (2.0 * MAX_LEAN / ANGLE_STEP) as usize + 1;
const RHO_STEP: f32 = 1.5;
/// Strongest lines kept on each side of the face.
const LINES: usize = 10;

/// The share of the face inside the largest outline around it, if any.
pub(super) fn overlap(frame: &Frame, face: Rect) -> Option<f32> {
    let edges = Edges::new(frame)?;
    let scale = edges.width as f32 / frame.width as f32;
    let face = Rect::new(
        face.x * scale,
        face.y * scale,
        face.width * scale,
        face.height * scale,
    );
    if !(face.width >= 8.0 && face.height >= 8.0) {
        return None;
    }
    edges.outline(face)
}

/// Where the edges are, and which way each one faces.
struct Edges {
    width: usize,
    height: usize,
    /// The angle of the gradient in 0 to π, or `NAN` where there is no edge.
    angle: Vec<f32>,
}

/// A straight line: the points p with (p - center) · (cos a, sin a) = rho.
struct Line {
    cos: f32,
    sin: f32,
    rho: f32,
    center: (f32, f32),
    /// Where along the line there is an edge, a pixel apart. Looked up once
    /// per line: the outlines that share it ask thousands of times.
    edge: Vec<bool>,
}

impl Line {
    /// Is there an edge at this point of the line?
    fn on(&self, (x, y): (f32, f32)) -> bool {
        let along = (y - self.center.1) * self.cos - (x - self.center.0) * self.sin;
        let i = (along + (self.edge.len() / 2) as f32).round();
        i >= 0.0 && self.edge.get(i as usize) == Some(&true)
    }
}

impl Edges {
    fn new(frame: &Frame) -> Option<Self> {
        let (fw, fh) = (frame.width as usize, frame.height as usize);
        if fw < 32 || fh < 32 || frame.rgb.len() < fw * fh * 3 {
            return None;
        }
        let width = fw.min(WIDTH);
        let height = (fh * width / fw).max(3);
        let gray = shrink(&frame.rgb, (fw, fh), (width, height));

        let mut gradient = vec![(0.0f32, 0.0f32, 0.0f32); width * height];
        for y in 1..height - 1 {
            for x in 1..width - 1 {
                let g = |dx: usize, dy: usize| gray[(y + dy - 1) * width + x + dx - 1];
                let gx =
                    (g(2, 0) + 2.0 * g(2, 1) + g(2, 2) - g(0, 0) - 2.0 * g(0, 1) - g(0, 2)) / 4.0;
                let gy =
                    (g(0, 2) + 2.0 * g(1, 2) + g(2, 2) - g(0, 0) - 2.0 * g(1, 0) - g(2, 0)) / 4.0;
                // Not `hypot`, which is several times slower and no better here.
                gradient[y * width + x] = (gx, gy, (gx * gx + gy * gy).sqrt());
            }
        }
        // Only the crest of each edge.
        let mut angle = vec![f32::NAN; width * height];
        for y in 1..height - 1 {
            for x in 1..width - 1 {
                let i = y * width + x;
                let (gx, gy, size) = gradient[i];
                if size < EDGE {
                    continue;
                }
                let step = if gx.abs() > 2.4 * gy.abs() {
                    1
                } else if gy.abs() > 2.4 * gx.abs() {
                    width
                } else if (gx > 0.0) == (gy > 0.0) {
                    width + 1
                } else {
                    width - 1
                };
                if size >= gradient[i - step].2 && size > gradient[i + step].2 {
                    angle[i] = gy.atan2(gx).rem_euclid(PI);
                }
            }
        }
        Some(Self {
            width,
            height,
            angle,
        })
    }

    /// Is there an edge within a pixel or two of the point, facing along the
    /// line's normal, whose angle this is?
    fn near(&self, x: f32, y: f32, (cos, sin): (f32, f32), normal: f32) -> bool {
        [0.0, 1.0, -1.0, 1.8, -1.8].iter().any(|off| {
            let (px, py) = ((x + off * cos).round(), (y + off * sin).round());
            if px < 0.0 || py < 0.0 || px >= self.width as f32 || py >= self.height as f32 {
                return false;
            }
            let apart = (self.angle[py as usize * self.width + px as usize] - normal).abs();
            apart.min(PI - apart) < 20.0 * PI / 180.0
        })
    }

    fn line(&self, center: (f32, f32), (cos, sin): (f32, f32), rho: f32) -> Line {
        let normal = sin.atan2(cos).rem_euclid(PI);
        let reach = (self.width as f32).hypot(self.height as f32) as i32 * 2;
        let edge = (-reach..=reach)
            .map(|along| {
                let along = along as f32;
                let x = center.0 + rho * cos - along * sin;
                let y = center.1 + rho * sin + along * cos;
                self.near(x, y, (cos, sin), normal)
            })
            .collect();
        Line {
            cos,
            sin,
            rho,
            center,
            edge,
        }
    }

    /// The strongest lines left, right, above and below the face.
    fn lines(&self, face: Rect) -> [Vec<Line>; 4] {
        let center = (face.x + face.width / 2.0, face.y + face.height / 2.0);
        let reach = (self.width as f32).hypot(self.height as f32);
        let bins = (2.0 * reach / RHO_STEP) as usize + 1;
        // Upright lines first, whose normal is near the x axis, then level ones.
        let normals: Vec<(f32, f32)> = [0.0, FRAC_PI_2]
            .iter()
            .flat_map(|base| (0..ANGLES).map(move |k| base - MAX_LEAN + k as f32 * ANGLE_STEP))
            .map(|a: f32| (a.cos(), a.sin()))
            .collect();
        let mut votes = vec![0u16; normals.len() * bins];
        for (i, &a) in self.angle.iter().enumerate() {
            if a.is_nan() {
                continue;
            }
            let x = (i % self.width) as f32 - center.0;
            let y = (i / self.width) as f32 - center.1;
            for (family, base) in [0.0, FRAC_PI_2].into_iter().enumerate() {
                // How far the edge leans from this family's middle.
                let lean = (a - base + FRAC_PI_2).rem_euclid(PI) - FRAC_PI_2;
                let at = ((lean + MAX_LEAN) / ANGLE_STEP).round() as isize;
                // An edge votes for the lines within 4.5° of its own angle.
                for k in (at - 3).max(0)..=(at + 3).min(ANGLES as isize - 1) {
                    let row = family * ANGLES + k as usize;
                    let (cos, sin) = normals[row];
                    let bin = ((x * cos + y * sin + reach) / RHO_STEP) as usize;
                    let cell = &mut votes[row * bins + bin.min(bins - 1)];
                    *cell = cell.saturating_add(1);
                }
            }
        }

        let shortest = MIN_SIZE * self.width.min(self.height) as f32;
        let fewest = (shortest * 0.6) as u16;
        // Left, right, above, below: (family, sign of rho, least distance).
        [
            (0, -1.0, 0.35 * face.width),
            (0, 1.0, 0.35 * face.width),
            (1, -1.0, 0.3 * face.height),
            (1, 1.0, 0.3 * face.height),
        ]
        .map(|(family, sign, least): (usize, f32, f32)| {
            let mut found: Vec<(u16, usize, usize)> = Vec::new();
            for k in 0..ANGLES {
                for bin in 0..bins {
                    let n = votes[(family * ANGLES + k) * bins + bin];
                    let rho = (bin as f32 + 0.5) * RHO_STEP - reach;
                    if n >= fewest && rho * sign >= least {
                        found.push((n, k, bin));
                    }
                }
            }
            found.sort_unstable_by(|a, b| b.cmp(a));
            let mut kept: Vec<(usize, usize)> = Vec::new();
            for (_, k, bin) in found {
                if kept.len() == LINES {
                    break;
                }
                if kept
                    .iter()
                    .all(|&(k2, b2)| k.abs_diff(k2) > 4 || bin.abs_diff(b2) > 3)
                {
                    kept.push((k, bin));
                }
            }
            kept.into_iter()
                .map(|(k, bin)| {
                    let rho = (bin as f32 + 0.5) * RHO_STEP - reach;
                    self.line(center, normals[family * ANGLES + k], rho)
                })
                .collect()
        })
    }

    fn outline(&self, face: Rect) -> Option<f32> {
        let center = (face.x + face.width / 2.0, face.y + face.height / 2.0);
        let [left, right, top, bottom] = self.lines(face);
        let cross = |a: &Line, b: &Line| {
            let det = a.cos * b.sin - a.sin * b.cos;
            (det.abs() > 0.2).then_some({
                (
                    center.0 + (a.rho * b.sin - a.sin * b.rho) / det,
                    center.1 + (a.cos * b.rho - a.rho * b.cos) / det,
                )
            })
        };
        let mut best: Option<(f32, f32)> = None;
        for l in &left {
            for t in &top {
                let Some(top_left) = cross(l, t) else {
                    continue;
                };
                if !self.holds(top_left) {
                    continue;
                }
                for r in &right {
                    let Some(top_right) = cross(r, t) else {
                        continue;
                    };
                    if !self.holds(top_right) {
                        continue;
                    }
                    for b in &bottom {
                        let (Some(bottom_right), Some(bottom_left)) = (cross(r, b), cross(l, b))
                        else {
                            continue;
                        };
                        // Clockwise from the top left.
                        let corners = [top_left, top_right, bottom_right, bottom_left];
                        if !self.holds(bottom_right) || !self.holds(bottom_left) {
                            continue;
                        }
                        // The largest one is the device, not a detail on it.
                        let larger_than = best.map_or(0.0, |(area, _)| area);
                        let Some((area, inside)) = self.shape(&corners, face, larger_than) else {
                            continue;
                        };
                        if Self::supported(&corners, &[t, r, b, l], face.width) {
                            best = Some((area, inside));
                        }
                    }
                }
            }
        }
        best.map(|(_, inside)| inside)
    }

    fn holds(&self, (x, y): (f32, f32)) -> bool {
        x >= 1.0 && y >= 1.0 && x <= self.width as f32 - 2.0 && y <= self.height as f32 - 2.0
    }

    /// Area and share of the face inside, if the four corners make a plausible
    /// device around the face.
    fn shape(&self, c: &[(f32, f32); 4], face: Rect, larger_than: f32) -> Option<(f32, f32)> {
        let side = |i: usize| (c[(i + 1) % 4].0 - c[i].0, c[(i + 1) % 4].1 - c[i].1);
        let mut lengths = [0.0; 4];
        for (i, length) in lengths.iter_mut().enumerate() {
            let (a, b) = (side(i), side((i + 1) % 4));
            *length = a.0.hypot(a.1);
            // Going clockwise every turn is to the right, by 90° give or take.
            let (cross, dot) = (a.0 * b.1 - a.1 * b.0, a.0 * b.0 + a.1 * b.1);
            if cross <= 0.0 || dot.abs() > cross * CORNER_TOLERANCE.tan() {
                return None;
            }
        }
        let width = (lengths[0] + lengths[2]) / 2.0;
        let height = (lengths[1] + lengths[3]) / 2.0;
        let (short, long) = (width.min(height), width.max(height));
        if width * height <= larger_than
            || short < MIN_SIZE * self.width.min(self.height) as f32
            || short < MIN_ASPECT * long
            || face.width < MIN_FACE_WIDTH * short
        {
            return None;
        }
        let within = |x: f32, y: f32| {
            (0..4).all(|i| {
                let a = side(i);
                a.0 * (y - c[i].1) - a.1 * (x - c[i].0) >= 0.0
            })
        };
        if !within(face.x + face.width / 2.0, face.y + face.height / 2.0) {
            return None;
        }
        let inside = (0..64)
            .filter(|i| {
                within(
                    face.x + face.width * ((i % 8) as f32 + 0.5) / 8.0,
                    face.y + face.height * ((i / 8) as f32 + 0.5) / 8.0,
                )
            })
            .count() as f32
            / 64.0;
        (inside >= MIN_INSIDE).then_some((width * height, inside))
    }

    /// `sides[i]` runs from corner `i` to the next.
    fn supported(c: &[(f32, f32); 4], sides: &[&Line; 4], face: f32) -> bool {
        let mut total = 0.0;
        for (i, line) in sides.iter().enumerate() {
            let (a, b) = (c[i], c[(i + 1) % 4]);
            let length = (b.0 - a.0).hypot(b.1 - a.1);
            // Not the ends: the corners of a phone are round.
            let steps = (length * 0.8).max(8.0) as usize;
            let (mut on, mut gap, mut longest) = (0, 0, 0);
            for k in 0..=steps {
                let t = 0.1 + 0.8 * k as f32 / steps as f32;
                if line.on((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)) {
                    on += 1;
                    gap = 0;
                } else {
                    gap += 1;
                    longest = longest.max(gap);
                }
            }
            let count = (steps + 1) as f32;
            let support = on as f32 / count;
            let widest = longest as f32 * 0.8 * length / steps as f32;
            if support < MIN_SUPPORT
                || longest as f32 / count > MAX_GAP
                || widest > MAX_GAP_TO_FACE * face
            {
                return false;
            }
            total += support;
        }
        total / 4.0 >= MIN_MEAN_SUPPORT && Self::overruns(c, sides) <= MAX_OVERRUNS
    }

    /// How many of the eight ways past a corner carry on as an edge.
    fn overruns(c: &[(f32, f32); 4], sides: &[&Line; 4]) -> usize {
        let mut count = 0;
        for (i, line) in sides.iter().enumerate() {
            let (a, b) = (c[i], c[(i + 1) % 4]);
            let length = (b.0 - a.0).hypot(b.1 - a.1).max(1.0);
            let dir = ((b.0 - a.0) / length, (b.1 - a.1) / length);
            let reach = (length * 0.15).max(10.0);
            for (end, way) in [(a, -1.0), (b, 1.0)] {
                let on = (0..10)
                    .filter(|&k| {
                        let d = way * (5.0 + (reach - 5.0) * k as f32 / 9.0);
                        line.on((end.0 + dir.0 * d, end.1 + dir.1 * d))
                    })
                    .count();
                count += usize::from(on >= 7);
            }
        }
        count
    }
}

/// Gray, by averaging the block of pixels behind each small one.
fn shrink(rgb: &[u8], (fw, fh): (usize, usize), (width, height): (usize, usize)) -> Vec<f32> {
    let columns: Vec<(usize, usize)> = (0..width)
        .map(|x| {
            let from = x * fw / width;
            (from, ((x + 1) * fw / width).max(from + 1))
        })
        .collect();
    let mut gray = Vec::with_capacity(width * height);
    let mut sums = vec![[0u32; 3]; width];
    for y in 0..height {
        let from = y * fh / height;
        let to = ((y + 1) * fh / height).max(from + 1);
        sums.fill([0; 3]);
        // Every other row says enough of a tall block, at half the cost.
        let skip = if to - from >= 4 { 2 } else { 1 };
        let rows = rgb[from * fw * 3..to * fw * 3].chunks_exact(fw * 3);
        let taken = rows.len().div_ceil(skip);
        for row in rows.step_by(skip) {
            for (sum, &(a, b)) in sums.iter_mut().zip(&columns) {
                for p in row[a * 3..b * 3].as_chunks::<3>().0 {
                    sum[0] += u32::from(p[0]);
                    sum[1] += u32::from(p[1]);
                    sum[2] += u32::from(p[2]);
                }
            }
        }
        for (sum, &(a, b)) in sums.iter().zip(&columns) {
            let luma = 77 * sum[0] + 150 * sum[1] + 29 * sum[2];
            gray.push(luma as f32 / (256 * (b - a) * taken) as f32);
        }
    }
    gray
}
