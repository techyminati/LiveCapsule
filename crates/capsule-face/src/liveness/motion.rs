// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The two signs of life read from how a few numbers change: the nose following
//! the head as it turns, and a blink.

use super::{sample::Sample, Reading};

/// The correlation of the nose's offset with the tangent of the yaw: high on a
/// solid head, nothing on a flat picture. Abstains until the head has turned far
/// enough for the offset to rise above landmark noise.
pub(super) fn turn(window: &[Sample]) -> Reading {
    let pairs: Vec<(f64, f64)> = window
        .iter()
        .filter(|s| s.reliable)
        .filter_map(|s| Some((s.nose_offset?, f64::from(s.yaw?).tan())))
        .collect();
    if pairs.len() < 4 {
        return Reading::default();
    }
    let (lo, hi) = pairs.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
        (lo.min(p.1), hi.max(p.1))
    });
    let range = (hi.atan() - lo.atan()).abs();
    let least = 12f64.to_radians();
    if range <= least {
        return Reading::default();
    }
    let Some(r) = correlation(&pairs) else {
        return Reading::default();
    };
    Reading {
        level: ((r + 1.0) / 2.0).clamp(0.0, 1.0) as f32,
        // The more rotation was seen, the more the correlation says.
        confidence: ((range - least) / 15f64.to_radians()).clamp(0.0, 1.0) as f32,
    }
}

fn correlation(pairs: &[(f64, f64)]) -> Option<f64> {
    let n = pairs.len() as f64;
    let mean_x = pairs.iter().map(|p| p.0).sum::<f64>() / n;
    let mean_y = pairs.iter().map(|p| p.1).sum::<f64>() / n;
    let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
    for p in pairs {
        let (dx, dy) = (p.0 - mean_x, p.1 - mean_y);
        xy += dx * dy;
        xx += dx * dx;
        yy += dy * dy;
    }
    (xx > 0.0 && yy > 0.0).then(|| xy / (xx.sqrt() * yy.sqrt()))
}

/// Eyes that close and open again. Most windows hold no blink, which says
/// nothing. The limits are loose because an outline seldom shuts entirely.
pub(super) fn blink(window: &[Sample]) -> Reading {
    const NEAR: usize = 3;
    let eyes: Vec<f64> = window.iter().filter_map(|s| s.eye_openness).collect();
    if eyes.len() < 4 {
        return Reading::default();
    }
    let open = eyes.iter().copied().fold(0.0, f64::max);
    if open <= 0.0 {
        return Reading::default();
    }
    let mut least = 0;
    for (i, &e) in eyes.iter().enumerate() {
        if e < eyes[least] {
            least = i;
        }
    }
    let recovered = |e: &f64| *e / open > 0.7;
    let before = eyes[..least].iter().rev().take(NEAR).any(recovered);
    let after = eyes[least + 1..].iter().take(NEAR).any(recovered);
    if eyes[least] / open < 0.65 && before && after {
        Reading {
            level: 1.0,
            confidence: 1.0,
        }
    } else {
        Reading::default()
    }
}
