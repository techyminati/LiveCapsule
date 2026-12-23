// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{Color, PixmapMut, Transform};
use capsule_core::Rect;

/// Bar heights as fractions of the frame: a diamond.
pub const RESTING: [f32; 6] = [0.33, 0.67, 1.0, 1.0, 0.67, 0.33];

/// Six round-capped bars spread across `frame`, vertically centered.
pub fn draw(
    _canvas: &mut PixmapMut,
    _frame: Rect,
    _heights: [f32; 6],
    _color: Color,
    _ts: Transform,
) {
}
