// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{shape, Color, PixmapMut, Transform};
use capsule_core::Rect;

/// Bar heights as fractions of the frame: a diamond.
pub const RESTING: [f32; 6] = [0.33, 0.67, 1.0, 1.0, 0.67, 0.33];

/// Gap between bars as a fraction of the bar width: 1.0 to 1.6.
const GAP: f32 = 0.625;

/// Six round-capped bars spread across `frame`, vertically centered.
pub fn draw(canvas: &mut PixmapMut, frame: Rect, heights: [f32; 6], color: Color, ts: Transform) {
    let width = frame.width / (6.0 + 5.0 * GAP);
    let (_, middle) = frame.center();
    for (i, fraction) in heights.into_iter().enumerate() {
        // Never shorter than a dot.
        let height = (fraction.clamp(0.0, 1.0) * frame.height).max(width);
        let x = frame.x + i as f32 * width * (1.0 + GAP);
        let bar = Rect::new(x, middle - height / 2.0, width, height);
        if let Some(path) = shape::continuous_rect(bar, width / 2.0) {
            shape::fill(canvas, &path, color, ts);
        }
    }
}
