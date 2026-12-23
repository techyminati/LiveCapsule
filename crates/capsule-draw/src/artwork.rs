// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{Color, PixmapMut, Transform};
use capsule_core::Rect;

/// Decoded album art, cropped square and kept small.
pub struct Artwork {}

impl Artwork {
    /// `None` when the bytes are not a readable image.
    pub fn decode(_bytes: &[u8]) -> Option<Self> {
        None
    }

    /// The artwork's most characteristic color, lightened until it reaches at
    /// least 4.5:1 on black.
    pub fn accent(&self) -> Color {
        Color::WHITE
    }

    /// Draws the image in a `continuous_rect`. Must be cheap to call every frame.
    pub fn draw(
        &self,
        _canvas: &mut PixmapMut,
        _rect: Rect,
        _radius: f32,
        _opacity: f32,
        _ts: Transform,
    ) {
    }
}
