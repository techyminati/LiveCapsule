// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Cutting a turned and scaled square out of a frame.

use super::align::Similarity;
use crate::Frame;

/// Fills a picture of `width` by `height` RGB pixels. `to_source` says where in
/// the frame each of them comes from. Outside the frame is black.
pub(super) fn warp(frame: &Frame, to_source: Similarity, width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0; width * height * 3];
    if frame.rgb.len() < frame.width as usize * frame.height as usize * 3 {
        return out;
    }
    // Several samples a pixel when shrinking, so that fine detail averages out
    // instead of flickering. With several, the nearest pixel is good enough.
    let n = (to_source.scale() - 0.05).ceil().clamp(1.0, 4.0) as usize;
    let offsets: Vec<f32> = (0..n).map(|i| (i as f32 + 0.5) / n as f32 - 0.5).collect();
    for (row, line) in out.chunks_exact_mut(width * 3).enumerate() {
        for (column, pixel) in line.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let mut sum = [0.0f32; 3];
            for dy in &offsets {
                for dx in &offsets {
                    let at = to_source.apply((column as f32 + dx, row as f32 + dy));
                    let sample = if n == 1 {
                        bilinear(frame, at)
                    } else {
                        nearest(frame, at)
                    };
                    for (sum, value) in sum.iter_mut().zip(sample) {
                        *sum += value;
                    }
                }
            }
            for (value, sum) in pixel.iter_mut().zip(sum) {
                *value = (sum / (n * n) as f32 + 0.5) as u8;
            }
        }
    }
    out
}

fn texel(frame: &Frame, x: i64, y: i64) -> [f32; 3] {
    if x < 0 || y < 0 || x >= i64::from(frame.width) || y >= i64::from(frame.height) {
        return [0.0; 3];
    }
    let at = (y as usize * frame.width as usize + x as usize) * 3;
    match frame.rgb.get(at..at + 3) {
        Some(p) => [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])],
        None => [0.0; 3],
    }
}

/// Whole coordinates are pixel centers.
fn nearest(frame: &Frame, (x, y): (f32, f32)) -> [f32; 3] {
    texel(frame, x.round() as i64, y.round() as i64)
}

fn bilinear(frame: &Frame, (x, y): (f32, f32)) -> [f32; 3] {
    let (left, top) = (x.floor(), y.floor());
    let (fx, fy) = (x - left, y - top);
    let (left, top) = (left as i64, top as i64);
    let a = texel(frame, left, top);
    let b = texel(frame, left.saturating_add(1), top);
    let c = texel(frame, left, top.saturating_add(1));
    let d = texel(frame, left.saturating_add(1), top.saturating_add(1));
    std::array::from_fn(|i| {
        let upper = a[i] + (b[i] - a[i]) * fx;
        let lower = c[i] + (d[i] - c[i]) * fx;
        upper + (lower - upper) * fy
    })
}
