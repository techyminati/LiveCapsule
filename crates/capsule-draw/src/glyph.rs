// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{Color, PixmapMut, Transform};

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
}

/// Draws a glyph centered on `center` at its natural size times `scale`.
pub fn draw(
    _canvas: &mut PixmapMut,
    _glyph: Glyph,
    _center: (f32, f32),
    _scale: f32,
    _color: Color,
    _ts: Transform,
) {
}
