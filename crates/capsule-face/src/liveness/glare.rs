// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Light reflected off glass, measured inside the oval of the face only: a lamp
//! behind the head, a white collar or an earbud are bright blobs too.

use super::{
    ramp,
    sample::{bounds, centroid, Pt},
    Reading,
};
use crate::{Face, Frame, Landmarks, Point};

/// A crop is shrunk to this long edge: enough detail, and cheap enough.
const MAX_EDGE: f64 = 448.0;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Glare {
    /// Pixels. Less detail means less trust.
    pub crop_width: f32,
    /// Share of the face that is near white and without color.
    pub specular: f32,
    /// How much of that sits in one spot: glass gives one, skin many.
    pub cluster: f32,
    /// Share of the face that is brighter than around it and not skin colored.
    pub sheen: f32,
    /// The largest connected piece of the sheen. A screen reflected on glass is
    /// a tinted veil that never turns white, but it is one sheet.
    pub sheen_blob: f32,
}

impl Glare {
    pub fn reading(&self) -> Reading {
        let specular = ramp(self.specular, 0.01, 0.08) * (0.3 + 0.7 * ramp(self.cluster, 0.3, 1.0));
        // Skin's own shine stays under the floor; a reflected window is several percent.
        let sheen = ramp(self.sheen_blob, 0.02, 0.08);
        Reading {
            level: specular.max(sheen),
            confidence: ramp(self.crop_width, 50.0, 130.0),
        }
    }
}

/// A piece of the picture, in packed RGB.
pub(super) struct Crop {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// An ellipse with no weight, over an eye or the mouth: eye whites and teeth are
/// bright, colorless and sharp on every live face.
struct Hole {
    center: Pt,
    axes: Pt,
}

impl Hole {
    fn around(outline: &[Pt], width: f64, height: f64, least_height: f64) -> Option<Self> {
        let (lo, hi) = bounds(outline)?;
        let half_width = (hi.0 - lo.0) / 2.0 * width;
        // A floor, so that a nearly shut outline still covers what it should.
        let half_height = ((hi.1 - lo.1) / 2.0 * height).max(half_width * least_height);
        (half_width > 0.0).then_some(Hole {
            center: ((lo.0 + hi.0) / 2.0, (lo.1 + hi.1) / 2.0),
            axes: (half_width, half_height),
        })
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        if self.axes.0 <= 0.0 || self.axes.1 <= 0.0 {
            return false;
        }
        let u = (x - self.center.0) / self.axes.0;
        let v = (y - self.center.1) / self.axes.1;
        u * u + v * v < 1.0
    }
}

/// The oval of the face in crop pixels.
pub(super) struct Mask {
    pub center: Pt,
    /// Half width along the eyes, half height from brow to chin.
    pub axes: Pt,
    cos: f64,
    sin: f64,
    holes: Vec<Hole>,
}

impl Mask {
    /// Full weight up to here, fading to none at the rim, where the pixels are
    /// hair, ears and background.
    const CORE: f64 = 0.7;

    /// From the outlines. `None` when they are too degenerate to trust.
    pub fn fit(
        contour: &[Pt],
        brows: &[Pt],
        eyes: (Pt, Pt),
        eye_outlines: &[Vec<Pt>],
        inner_mouth: &[Pt],
    ) -> Option<Self> {
        if contour.len() < 3 {
            return None;
        }
        let (a, b) = if eyes.0 .0 <= eyes.1 .0 {
            eyes
        } else {
            (eyes.1, eyes.0)
        };
        let angle = (b.1 - a.1).atan2(b.0 - a.0);
        let (sin, cos) = angle.sin_cos();
        let middle = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        // u along the eyes, v down to the chin, from between the eyes.
        let turned = |p: &Pt| {
            let (dx, dy) = (p.0 - middle.0, p.1 - middle.1);
            (dx * cos + dy * sin, -dx * sin + dy * cos)
        };
        let outline: Vec<Pt> = contour.iter().map(turned).collect();
        let (lo, hi) = bounds(&outline)?;
        let chin = hi.1;
        if hi.0 - lo.0 <= 8.0 || chin <= 4.0 {
            return None;
        }
        let brow = brows
            .iter()
            .map(|p| turned(p).1)
            .reduce(f64::min)
            .unwrap_or(-0.2 * chin);
        if chin - brow <= 0.0 {
            return None;
        }
        // No landmark says where the hair starts: keep the forehead short.
        let top = brow - 0.35 * (chin - brow);
        let (u, v) = ((lo.0 + hi.0) / 2.0, (top + chin) / 2.0);
        let mut holes: Vec<Hole> = eye_outlines
            .iter()
            .filter_map(|eye| Hole::around(eye, 1.4, 1.8, 0.7))
            .collect();
        holes.extend(Hole::around(inner_mouth, 1.2, 1.6, 0.25));
        Some(Mask {
            center: (middle.0 + u * cos - v * sin, middle.1 + u * sin + v * cos),
            // Pulled in from the widest points, so that ears fall outside.
            axes: ((hi.0 - lo.0) / 2.0 * 0.95, (chin - top) / 2.0),
            cos,
            sin,
            holes,
        })
    }

    /// Without outlines: an oval well inside the face's box.
    pub fn in_box(x: f64, y: f64, width: f64, height: f64) -> Self {
        Mask {
            center: (x + width / 2.0, y + height / 2.0),
            axes: (width * 0.34, height * 0.44),
            cos: 1.0,
            sin: 0.0,
            holes: Vec::new(),
        }
    }

    pub fn weight(&self, x: f64, y: f64) -> f32 {
        if self.axes.0 <= 0.0 || self.axes.1 <= 0.0 {
            return 0.0;
        }
        let (dx, dy) = (x - self.center.0, y - self.center.1);
        let u = (dx * self.cos + dy * self.sin) / self.axes.0;
        let v = (-dx * self.sin + dy * self.cos) / self.axes.1;
        let r2 = u * u + v * v;
        if r2 >= 1.0 || self.holes.iter().any(|h| h.contains(x, y)) {
            return 0.0;
        }
        let r = r2.sqrt();
        if r <= Self::CORE {
            return 1.0;
        }
        let t = (1.0 - r) / (1.0 - Self::CORE);
        (t * t * (3.0 - 2.0 * t)) as f32
    }

    /// Half the size of the upright rectangle around the oval.
    fn extent(&self) -> Pt {
        let (a, b) = self.axes;
        (
            (a * self.cos).hypot(b * self.sin),
            (a * self.sin).hypot(b * self.cos),
        )
    }
}

pub(super) fn measure(frame: &Frame, face: &Face) -> Option<Glare> {
    let b = face.bounds;
    let (fw, fh) = (frame.width as usize, frame.height as usize);
    if fw == 0 || fh == 0 || frame.rgb.len() < fw * fh * 3 {
        return None;
    }
    // A margin so that jaw and forehead are not cut off; the mask trims it again.
    let (bx, by, bw, bh) = (
        f64::from(b.x),
        f64::from(b.y),
        f64::from(b.width),
        f64::from(b.height),
    );
    let x0 = (bx - 0.15 * bw).floor().clamp(0.0, fw as f64) as usize;
    let y0 = (by - 0.15 * bh).floor().clamp(0.0, fh as f64) as usize;
    let x1 = (bx + 1.15 * bw).ceil().clamp(0.0, fw as f64) as usize;
    let y1 = (by + 1.15 * bh).ceil().clamp(0.0, fh as f64) as usize;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let scale = (MAX_EDGE / (x1 - x0).max(y1 - y0) as f64).min(1.0);
    let crop = cut(frame, (x0, y0), (x1 - x0, y1 - y0), scale);
    let into = |x: f64, y: f64| ((x - x0 as f64) * scale, (y - y0 as f64) * scale);
    let mask = face
        .landmarks
        .as_ref()
        .and_then(|l| mask_from(l, |p: &Point| into(f64::from(p.0), f64::from(p.1))))
        .unwrap_or_else(|| {
            let (x, y) = into(bx, by);
            Mask::in_box(x, y, bw * scale, bh * scale)
        });
    Some(analyze(&crop, &mask))
}

fn mask_from(l: &Landmarks, into: impl Fn(&Point) -> Pt) -> Option<Mask> {
    let all = |points: &[Point]| points.iter().map(&into).collect::<Vec<Pt>>();
    let left = all(&l.left_eye);
    let right = all(&l.right_eye);
    let eyes = (centroid(&left)?, centroid(&right)?);
    let mut brows = all(&l.left_brow);
    brows.extend(all(&l.right_brow));
    Mask::fit(
        &all(&l.contour),
        &brows,
        eyes,
        &[left, right],
        &all(&l.inner_lips),
    )
}

fn cut(frame: &Frame, (x0, y0): (usize, usize), (w, h): (usize, usize), scale: f64) -> Crop {
    let width = ((w as f64 * scale).round() as usize).max(1);
    let height = ((h as f64 * scale).round() as usize).max(1);
    let stride = frame.width as usize * 3;
    let mut rgb = Vec::with_capacity(width * height * 3);
    // Nearest pixel: averaging would dim the small highlights being looked for.
    for y in 0..height {
        let row = (y0 + (y * h + h / 2) / height) * stride;
        for x in 0..width {
            let at = row + (x0 + (x * w + w / 2) / width) * 3;
            rgb.extend_from_slice(&frame.rgb[at..at + 3]);
        }
    }
    Crop { width, height, rgb }
}

/// Luma, and the two color differences.
fn split(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    (
        0.299 * r + 0.587 * g + 0.114 * b,
        -0.168736 * r - 0.331264 * g + 0.5 * b,
        0.5 * r - 0.418688 * g - 0.081312 * b,
    )
}

#[derive(Clone, Copy, Default)]
struct Pixel {
    luma: f32,
    cb: f32,
    cr: f32,
    weight: f32,
    specular: bool,
}

pub(super) fn analyze(crop: &Crop, mask: &Mask) -> Glare {
    /// Near white and near gray: a direct highlight, not a bright colored thing.
    const LUMA_FLOOR: f32 = 235.0;
    const CHROMA: f32 = 10.0;
    const GRID: usize = 8;
    let mut glare = Glare {
        crop_width: crop.width as f32,
        ..Glare::default()
    };

    // Outside the oval everything weighs nothing, so only its box is read.
    let extent = mask.extent();
    let edge = |v: f64, most: usize| v.clamp(0.0, most as f64) as usize;
    let x0 = edge(mask.center.0 - extent.0, crop.width);
    let y0 = edge(mask.center.1 - extent.1, crop.height);
    let width = edge((mask.center.0 + extent.0).ceil(), crop.width).saturating_sub(x0);
    let height = edge((mask.center.1 + extent.1).ceil(), crop.height).saturating_sub(y0);
    if width == 0 || height == 0 {
        return glare;
    }
    let cell = (
        (extent.0 * 2.0 / GRID as f64).max(1.0),
        (extent.1 * 2.0 / GRID as f64).max(1.0),
    );
    let mut grid = [0.0f32; GRID * GRID];
    let (mut specular, mut total) = (0.0f32, 0.0f32);
    // Of the skin: full weight, not specular. Histograms give medians unsorted.
    let mut histograms = [[0u32; 256]; 3];
    let mut skin = 0u32;

    let mut pixels = vec![Pixel::default(); width * height];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = (x0 + i % width, y0 + i / width);
        let at = (y * crop.width + x) * 3;
        let p = &crop.rgb[at..at + 3];
        let (luma, cb, cr) = split(p[0].into(), p[1].into(), p[2].into());
        let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
        let weight = mask.weight(cx, cy);
        total += weight;
        let white = luma >= LUMA_FLOOR && cb.abs() <= CHROMA && cr.abs() <= CHROMA;
        *pixel = Pixel {
            luma,
            cb,
            cr,
            weight,
            specular: white,
        };
        if white {
            if weight > 0.0 {
                specular += weight;
                let gx = ((cx - (mask.center.0 - extent.0)) / cell.0).max(0.0) as usize;
                let gy = ((cy - (mask.center.1 - extent.1)) / cell.1).max(0.0) as usize;
                grid[gy.min(GRID - 1) * GRID + gx.min(GRID - 1)] += weight;
            }
        } else if weight >= 1.0 {
            for (histogram, value) in histograms.iter_mut().zip([luma, cb + 128.0, cr + 128.0]) {
                histogram[(value as usize).min(255)] += 1;
            }
            skin += 1;
        }
    }
    if total <= 0.0 {
        return glare;
    }
    glare.specular = specular / total;
    if specular > 0.0 {
        glare.cluster = grid.iter().copied().fold(0.0, f32::max) / specular;
    }
    sheen(
        &mut glare,
        &pixels,
        (width, height),
        mask,
        &histograms,
        skin,
        total,
    );
    glare
}

/// A reflection is light added on top of the face: it pulls the color away from
/// the skin's, toward screens' blue or gray, and brightens it against the skin
/// beside it. The skin's color is this face's own median, whatever it is.
#[allow(clippy::too_many_arguments)]
fn sheen(
    glare: &mut Glare,
    pixels: &[Pixel],
    (width, height): (usize, usize),
    mask: &Mask,
    histograms: &[[u32; 256]; 3],
    skin: u32,
    total: f32,
) {
    /// Color along the skin's, as a share of it: 1 is skin, 0 gray, negative the
    /// opposite hue.
    const WARMTH: f32 = 0.4;
    /// Above the mean around it, so an evenly cool-lit side does not count.
    const LOCAL_EXCESS: f32 = 8.0;
    /// Of the skin's luma, so that shadow, also colorless, never counts.
    const LUMA_RATIO: f32 = 0.7;
    /// Below this the skin has no hue to compare with (gray or infrared picture).
    const MIN_CHROMA: f32 = 6.0;
    const MIN_SKIN: u32 = 200;
    /// Share of a cell's face pixels that makes it part of a sheet.
    const CELL_FILL: f32 = 0.35;

    if skin < MIN_SKIN {
        return;
    }
    let median = |histogram: &[u32; 256]| {
        let mut seen = 0;
        let bin = histogram.iter().position(|&n| {
            seen += n;
            seen * 2 >= skin
        });
        bin.map_or(255.0, |b| b as f32 + 0.5)
    };
    let luma = median(&histograms[0]);
    let cb = median(&histograms[1]) - 128.0;
    let cr = median(&histograms[2]) - 128.0;
    let chroma = cb * cb + cr * cr;
    if chroma < MIN_CHROMA * MIN_CHROMA {
        return;
    }

    let radius = ((mask.axes.0.min(mask.axes.1) / 4.0) as usize).max(3);
    let mean = box_mean(pixels, width, height, radius);
    // About 20 cells across: fine enough for a thin reflected bar, coarse
    // enough that shiny pores do not link up.
    let size = ((mask.axes.0 / 10.0) as usize).max(2);
    let (across, down) = (width.div_ceil(size), height.div_ceil(size));
    // Face pixels, sheen pixels, sheen weight.
    let mut cells = vec![(0u32, 0u32, 0.0f32); across * down];
    let mut sheen = 0.0;
    for (i, p) in pixels.iter().enumerate() {
        if p.weight <= 0.0 {
            continue;
        }
        let cell = &mut cells[(i / width / size) * across + (i % width) / size];
        cell.0 += 1;
        if p.specular
            || p.luma < luma * LUMA_RATIO
            || p.luma - mean[i] < LOCAL_EXCESS
            || (p.cb * cb + p.cr * cr) / chroma > WARMTH
        {
            continue;
        }
        sheen += p.weight;
        cell.1 += 1;
        cell.2 += p.weight;
    }
    glare.sheen = sheen / total;

    // The heaviest group of filled cells that touch.
    let filled: Vec<bool> = cells
        .iter()
        .map(|c| c.0 > 0 && c.1 as f32 >= CELL_FILL * c.0 as f32)
        .collect();
    let mut seen = vec![false; cells.len()];
    let mut stack = Vec::new();
    let mut largest = 0.0f32;
    for start in 0..cells.len() {
        if seen[start] || !filled[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let mut blob = 0.0;
        while let Some(cell) = stack.pop() {
            blob += cells[cell].2;
            let (x, y) = (cell % across, cell / across);
            for next in [
                (x > 0).then(|| cell - 1),
                (x + 1 < across).then(|| cell + 1),
                (y > 0).then(|| cell - across),
                (y + 1 < down).then(|| cell + across),
            ]
            .into_iter()
            .flatten()
            {
                if !seen[next] && filled[next] {
                    seen[next] = true;
                    stack.push(next);
                }
            }
        }
        largest = largest.max(blob);
    }
    glare.sheen_blob = largest / total;
}

/// The mean luma of a square around every pixel, by a summed area table.
fn box_mean(pixels: &[Pixel], width: usize, height: usize, radius: usize) -> Vec<f32> {
    let stride = width + 1;
    let mut sums = vec![0.0f64; stride * (height + 1)];
    for y in 0..height {
        let mut row = 0.0;
        for x in 0..width {
            row += f64::from(pixels[y * width + x].luma);
            sums[(y + 1) * stride + x + 1] = sums[y * stride + x + 1] + row;
        }
    }
    let mut means = Vec::with_capacity(width * height);
    for y in 0..height {
        let (top, bottom) = (y.saturating_sub(radius), (y + radius + 1).min(height));
        for x in 0..width {
            let (left, right) = (x.saturating_sub(radius), (x + radius + 1).min(width));
            let sum = sums[bottom * stride + right]
                - sums[top * stride + right]
                - sums[bottom * stride + left]
                + sums[top * stride + left];
            means.push((sum / ((bottom - top) * (right - left)) as f64) as f32);
        }
    }
    means
}
