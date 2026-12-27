// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Flat or solid. A picture, however it is moved or tilted, can only move as one
//! plane: a homography fitted to the eyes, brows and lips also predicts where the
//! nose goes. A real nose stands off that plane and misses the prediction.

use super::{
    sample::{Pt, Sample, LEFT_EYE, NOSE, RIGHT_EYE},
    Reading,
};

/// Error of the nose over error of the eyes: about 1 on a plane.
const EXCESS: (f64, f64) = (1.15, 2.0);
/// Errors of the nose that do not point one way are noise, not depth.
const COHERENCE_FLOOR: f64 = 0.35;
/// Movement, in eye distances, below which two pictures are not compared.
const MOTION_GATE: f64 = 0.008;
/// Degrees of yaw without which flat and solid look the same, however much the
/// picture moves around.
const MIN_YAW_RANGE: f64 = 12.0;

struct Pair {
    excess: f64,
    coherence: f64,
}

pub(super) fn depth(window: &[Sample]) -> Reading {
    if window.len() < 3 || yaw_range(window).unwrap_or(0.0) < MIN_YAW_RANGE {
        return Reading::default();
    }
    let mut excesses = Vec::new();
    let mut coherences = Vec::new();
    for (i, j, weight) in pairs(window.len()) {
        if let Some(pair) = compare(&window[i], &window[j]) {
            excesses.push((pair.excess, weight));
            coherences.push((pair.coherence, weight));
        }
    }
    if excesses.len() < 2 {
        return Reading::default();
    }
    let count = excesses.len() as f64;
    let coherence = weighted_median(&mut coherences);
    let coherent = ((coherence - COHERENCE_FLOOR) / (1.0 - COHERENCE_FLOOR)).clamp(0.0, 1.0);
    let beyond =
        ((weighted_median(&mut excesses) - EXCESS.0) / (EXCESS.1 - EXCESS.0)).clamp(0.0, 1.0);
    Reading {
        level: (beyond * (0.35 + 0.65 * coherent)) as f32,
        confidence: ((count / 6.0).clamp(0.0, 1.0) * (0.5 + 0.5 * coherent)) as f32,
    }
}

/// Degrees.
pub(super) fn yaw_range(window: &[Sample]) -> Option<f64> {
    let yaws: Vec<f64> = window
        .iter()
        .filter_map(|s| s.yaw)
        .map(|y| f64::from(y).to_degrees())
        .collect();
    if yaws.len() < 3 {
        return None;
    }
    let lo = yaws.iter().copied().fold(f64::MAX, f64::min);
    let hi = yaws.iter().copied().fold(f64::MIN, f64::max);
    Some(hi - lo)
}

/// Which pictures to compare: neighbors, half a window apart, and the two ends,
/// the longer spans weighing more.
fn pairs(count: usize) -> Vec<(usize, usize, f64)> {
    if count < 2 {
        return Vec::new();
    }
    let mut pairs: Vec<_> = (0..count - 1).map(|i| (i, i + 1, 1.0)).collect();
    let half = (count / 2).max(2);
    if count > 4 {
        pairs.extend((0..count - half).map(|i| (i, i + half, 2.0)));
    }
    if count > 2 {
        pairs.push((0, count - 1, 3.0));
    }
    pairs
}

fn compare(a: &Sample, b: &Sample) -> Option<Pair> {
    if !a.reliable || !b.reliable {
        return None;
    }
    let scale = b.eye_distance?;
    // Only outlines with the same number of points in both, so that a point is
    // never paired with another one.
    let matched = |part: usize| {
        (!a.parts[part].is_empty() && a.parts[part].len() == b.parts[part].len()).then(|| {
            a.parts[part]
                .iter()
                .copied()
                .zip(b.parts[part].iter().copied())
        })
    };
    let fit: Vec<(Pt, Pt)> = (0..NOSE).filter_map(matched).flatten().collect();
    let probe: Vec<(Pt, Pt)> = matched(NOSE)?.collect();
    if fit.len() < 6 || probe.len() < 2 {
        return None;
    }
    let motion =
        fit.iter().map(|(a, b)| distance(*a, *b)).sum::<f64>() / (fit.len() as f64 * scale);
    if motion < MOTION_GATE {
        return None;
    }
    let plane = robust_homography(&fit)?;
    let miss = |&(from, to): &(Pt, Pt)| {
        let at = plane.apply(from);
        ((to.0 - at.0) / scale, (to.1 - at.1) / scale)
    };
    // The eyes keep their shape, so an expression does not set the noise level.
    let mut noise: Vec<f64> = [LEFT_EYE, RIGHT_EYE]
        .into_iter()
        .filter_map(matched)
        .flatten()
        .map(|p| length(miss(&p)))
        .collect();
    if noise.len() < 2 {
        noise = fit.iter().map(|p| length(miss(p))).collect();
    }
    let misses: Vec<Pt> = probe.iter().map(miss).collect();
    let mut sizes: Vec<f64> = misses.iter().map(|&v| length(v)).collect();
    let n = misses.len() as f64;
    let mean_size = sizes.iter().sum::<f64>() / n;
    let mean = (
        misses.iter().map(|v| v.0).sum::<f64>() / n,
        misses.iter().map(|v| v.1).sum::<f64>() / n,
    );
    Some(Pair {
        excess: median(&mut sizes) / median(&mut noise).max(0.002),
        coherence: if mean_size > 1e-8 {
            length(mean) / mean_size
        } else {
            0.0
        },
    })
}

fn distance(a: Pt, b: Pt) -> f64 {
    length((b.0 - a.0, b.1 - a.1))
}

/// Not `hypot`: this runs some hundred thousand times a picture.
fn length((x, y): Pt) -> f64 {
    (x * x + y * y).sqrt()
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    match values.len() {
        0 => 0.0,
        n if n % 2 == 0 => (values[mid - 1] + values[mid]) / 2.0,
        _ => values[mid],
    }
}

/// Of (value, weight).
fn weighted_median(values: &mut [(f64, f64)]) -> f64 {
    values.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = values.iter().map(|v| v.1).sum::<f64>() / 2.0;
    let mut seen = 0.0;
    for &(value, weight) in values.iter() {
        seen += weight;
        if seen >= half {
            return value;
        }
    }
    values.last().map_or(0.0, |v| v.0)
}

/// Rows of a 3 by 3 matrix.
struct Homography([f64; 9]);

impl Homography {
    fn apply(&self, (x, y): Pt) -> Pt {
        let h = &self.0;
        let w = h[6] * x + h[7] * y + h[8];
        if w.abs() <= 1e-12 {
            return (x, y);
        }
        (
            (h[0] * x + h[1] * y + h[2]) / w,
            (h[3] * x + h[4] * y + h[5]) / w,
        )
    }
}

/// Fits, then twice again with the points that miss most weighted down (Tukey),
/// so that one stray landmark cannot pull the plane around.
fn robust_homography(points: &[(Pt, Pt)]) -> Option<Homography> {
    let mut plane = homography(points, None)?;
    for _ in 0..2 {
        let misses: Vec<f64> = points
            .iter()
            .map(|&(a, b)| distance(plane.apply(a), b))
            .collect();
        let cutoff = 4.685 * 1.4826 * median(&mut misses.clone()).max(1e-4);
        let mut weights: Vec<f64> = misses
            .iter()
            .map(|r| {
                let u = r / cutoff;
                if u >= 1.0 {
                    0.0
                } else {
                    (1.0 - u * u).powi(2)
                }
            })
            .collect();
        if weights.iter().filter(|&&w| w > 0.0).count() < 6 {
            weights.iter_mut().for_each(|w| *w = 1.0);
        }
        if let Some(better) = homography(points, Some(&weights)) {
            plane = better;
        }
    }
    Some(plane)
}

/// Center and scale that put points around the origin, at a mean distance of √2.
fn normalizer(points: impl Iterator<Item = Pt> + Clone) -> Option<(Pt, f64)> {
    let n = points.clone().count() as f64;
    let sum = points
        .clone()
        .fold((0.0, 0.0), |s, p| (s.0 + p.0, s.1 + p.1));
    let center = (sum.0 / n, sum.1 / n);
    let spread = points.map(|p| distance(center, p)).sum::<f64>() / n;
    (spread > 1e-8).then_some((center, std::f64::consts::SQRT_2 / spread))
}

/// Least squares over the normalized linear equations, with the last entry 1.
fn homography(points: &[(Pt, Pt)], weights: Option<&[f64]>) -> Option<Homography> {
    if points.len() < 4 {
        return None;
    }
    let (from_center, from_scale) = normalizer(points.iter().map(|p| p.0))?;
    let (to_center, to_scale) = normalizer(points.iter().map(|p| p.1))?;
    // Eight unknowns, and the right side in the ninth column.
    let mut m = [[0.0; 9]; 8];
    for (i, &(from, to)) in points.iter().enumerate() {
        let w = weights.map_or(1.0, |w| w[i]).sqrt();
        if w <= 0.0 {
            continue;
        }
        let x = from_scale * (from.0 - from_center.0);
        let y = from_scale * (from.1 - from_center.1);
        let u = to_scale * (to.0 - to_center.0);
        let v = to_scale * (to.1 - to_center.1);
        for row in [
            [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u],
            [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v],
        ] {
            let row = row.map(|c| c * w);
            for (sum, a) in m.iter_mut().zip(row) {
                for (cell, b) in sum.iter_mut().zip(row) {
                    *cell += a * b;
                }
            }
        }
    }
    let h = solve(m)?;
    // Back to pixels: the inverse of the target's normalization, times the
    // fit, times the source's.
    let n = [h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0];
    let source = [
        from_scale,
        0.0,
        -from_scale * from_center.0,
        0.0,
        from_scale,
        -from_scale * from_center.1,
        0.0,
        0.0,
        1.0,
    ];
    let target = [
        1.0 / to_scale,
        0.0,
        to_center.0,
        0.0,
        1.0 / to_scale,
        to_center.1,
        0.0,
        0.0,
        1.0,
    ];
    Some(Homography(multiply(&target, &multiply(&n, &source))))
}

fn multiply(a: &[f64; 9], b: &[f64; 9]) -> [f64; 9] {
    std::array::from_fn(|i| (0..3).map(|k| a[i / 3 * 3 + k] * b[k * 3 + i % 3]).sum())
}

/// Gaussian elimination with partial pivoting. `None` if singular.
fn solve(mut m: [[f64; 9]; 8]) -> Option<[f64; 8]> {
    for k in 0..8 {
        let pivot = (k..8).max_by(|&a, &b| m[a][k].abs().total_cmp(&m[b][k].abs()))?;
        if m[pivot][k].abs() < 1e-12 {
            return None;
        }
        m.swap(k, pivot);
        let top = m[k];
        for row in m.iter_mut().skip(k + 1) {
            let factor = row[k] / top[k];
            for (cell, above) in row.iter_mut().zip(top).skip(k) {
                *cell -= factor * above;
            }
        }
    }
    let mut x = [0.0; 8];
    for i in (0..8).rev() {
        let known: f64 = (i + 1..8).map(|j| m[i][j] * x[j]).sum();
        x[i] = (m[i][8] - known) / m[i][i];
    }
    Some(x)
}
