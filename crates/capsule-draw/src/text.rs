// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{Color, PixmapMut, Transform};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    pub size: f32,
    /// 400, 500, 600, or 700
    pub weight: u16,
    pub color: Color,
    /// Fraction of the font size, such as -0.01.
    pub tracking: f32,
    /// Fixed-width digits, so times do not jitter.
    pub tabular: bool,
}

/// Limits text horizontally. Glyphs fade out over `fade_left` and `fade_right`
/// inside the edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clip {
    pub left: f32,
    pub right: f32,
    pub fade_left: f32,
    pub fade_right: f32,
}

/// Loads fonts once and caches shaped lines and rasterized glyphs.
pub struct TextEngine {}

impl TextEngine {
    pub fn new() -> Self {
        Self {}
    }

    /// Width of a single line.
    pub fn measure(&mut self, _text: &str, _style: &Style) -> f32 {
        0.0
    }

    /// Draws one line starting at `x`, its cap height centered on `center_y`.
    pub fn draw(
        &mut self,
        _canvas: &mut PixmapMut,
        _text: &str,
        _style: &Style,
        _x: f32,
        _center_y: f32,
        _clip: Option<Clip>,
        _ts: Transform,
    ) {
    }
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}
