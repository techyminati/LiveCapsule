// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{Color, Path, Pixmap, PixmapMut, Transform};
use capsule_core::Rect;

/// A rectangle with continuous (superellipse-like) corners. It becomes a true
/// capsule as `radius` reaches half the shorter side, with no visible jump.
pub fn continuous_rect(_rect: Rect, _radius: f32) -> Option<Path> {
    None
}

pub fn fill(_canvas: &mut PixmapMut, _path: &Path, _color: Color, _ts: Transform) {}

/// A soft shadow of `continuous_rect(rect, radius)`.
pub fn shadow(
    _canvas: &mut PixmapMut,
    _rect: Rect,
    _radius: f32,
    _offset_y: f32,
    _blur: f32,
    _color: Color,
    _ts: Transform,
) {
}

/// Draws `layer`, a pixmap of the canvas's size, with an opacity, a blur in
/// physical pixels, and an optional clip path in logical coordinates.
pub fn composite(
    _canvas: &mut PixmapMut,
    _layer: &mut Pixmap,
    _opacity: f32,
    _blur: f32,
    _clip: Option<&Path>,
    _ts: Transform,
) {
}
