// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Drawing primitives on top of tiny-skia: continuous corners, shadows, glyphs,
//! text, artwork, and the waveform. Nothing here knows about app state.
//!
//! Coordinates are logical pixels. `ts` maps them to the canvas and already
//! includes the display scale.

pub mod animation;
pub mod artwork;
pub mod glyph;
pub mod picture;
pub mod shape;
pub mod text;
pub mod waveform;

pub use tiny_skia::{Color, Path, Pixmap, PixmapMut, Transform};
