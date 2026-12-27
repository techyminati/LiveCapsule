// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! How well a picture of a face suits recognition.

use super::align::SIDE;

/// From 0 to 1. `face` is the aligned RGB picture, `width` how wide the face is
/// in the frame, and `turn` how far from the camera it looks, in radians.
pub(super) fn quality(face: &[u8], width: f32, turn: f32) -> f32 {
    if face.len() != SIDE * SIDE * 3 {
        return 0.0;
    }
    let gray: Vec<f32> = face
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| 0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2]))
        .collect();
    let product = sharpness(&gray) * exposure(&gray) * size(width) * frontal(turn);
    product.clamp(0.0, 1.0).powf(0.25)
}

/// The middle of the picture, where the face is and the background is not.
fn middle() -> impl Iterator<Item = usize> {
    (20..SIDE - 8).flat_map(|y| (20..SIDE - 20).map(move |x| y * SIDE + x))
}

/// The spread of the second derivative: blur flattens it.
fn sharpness(gray: &[f32]) -> f32 {
    let (mut sum, mut squares, mut n) = (0.0, 0.0, 0.0);
    for i in middle() {
        let v = gray[i - 1] + gray[i + 1] + gray[i - SIDE] + gray[i + SIDE] - 4.0 * gray[i];
        sum += v;
        squares += v * v;
        n += 1.0;
    }
    let mean = sum / n;
    ((squares / n - mean * mean) / 120.0).clamp(0.0, 1.0)
}

/// Too dark, too bright, and burnt out all lose detail.
fn exposure(gray: &[f32]) -> f32 {
    let (mut sum, mut burnt, mut n) = (0.0, 0.0, 0.0);
    for i in middle() {
        sum += gray[i];
        burnt += f32::from(u8::from(gray[i] > 250.0));
        n += 1.0;
    }
    let mean = sum / n;
    let dark = ((mean - 20.0) / 70.0).clamp(0.0, 1.0);
    let bright = ((245.0 - mean) / 55.0).clamp(0.0, 1.0);
    dark * bright * (1.0 - burnt / n * 2.0).clamp(0.0, 1.0)
}

/// The model sees 112 pixels; a face much narrower than that is mostly guessed.
fn size(width: f32) -> f32 {
    ((width - 30.0) / 100.0).clamp(0.0, 1.0)
}

fn frontal(turn: f32) -> f32 {
    (1.0 - (turn / 0.9).powi(2)).clamp(0.05, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(value: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        (0..SIDE * SIDE)
            .flat_map(|i| [value(i % SIDE, i / SIDE); 3])
            .collect()
    }

    #[test]
    fn sharp_lit_large_and_frontal_is_best() {
        let sharp = picture(|x, y| if (x / 3 + y / 3) % 2 == 0 { 90 } else { 170 });
        let flat = picture(|_, _| 130);
        let dark = picture(|x, y| if (x / 3 + y / 3) % 2 == 0 { 2 } else { 20 });
        let best = quality(&sharp, 200.0, 0.0);
        assert!(best > 0.95, "{best}");
        assert!(quality(&flat, 200.0, 0.0) < 0.1);
        assert!(quality(&dark, 200.0, 0.0) < 0.1);
        assert!(quality(&sharp, 50.0, 0.0) < best);
        assert!(quality(&sharp, 200.0, 0.6) < best);
    }
}
