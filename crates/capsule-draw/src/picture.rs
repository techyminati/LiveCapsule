// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Illustrations of things, as opposed to the one-color symbols in `glyph`.

use crate::{artwork::Artwork, PixmapMut, Transform};
use capsule_core::Rect;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    Headphones,
    Earbuds,
    Speaker,
    Folder,
    /// Blank, with room for a word in the lower half.
    Page,
    Tray,
    /// Blank below its red band, for the day.
    Calendar,
    /// Fills its square, in place of an album cover.
    Cover,
}

const COUNT: usize = 8;

impl Picture {
    fn bytes(self) -> &'static [u8] {
        match self {
            Picture::Headphones => include_bytes!("../assets/pictures/headphones.webp"),
            Picture::Earbuds => include_bytes!("../assets/pictures/earbuds.webp"),
            Picture::Speaker => include_bytes!("../assets/pictures/speaker.webp"),
            Picture::Folder => include_bytes!("../assets/pictures/folder.webp"),
            Picture::Page => include_bytes!("../assets/pictures/page.webp"),
            Picture::Tray => include_bytes!("../assets/pictures/tray.webp"),
            Picture::Calendar => include_bytes!("../assets/pictures/calendar.webp"),
            Picture::Cover => include_bytes!("../assets/pictures/cover.webp"),
        }
    }

    /// Decoded when it is first needed, and kept.
    fn artwork(self) -> Option<&'static Artwork> {
        static DECODED: [OnceLock<Option<Artwork>>; COUNT] = [const { OnceLock::new() }; COUNT];
        DECODED[self as usize]
            .get_or_init(|| Artwork::decode(self.bytes()))
            .as_ref()
    }
}

/// Draws a picture into `rect`, a square. The longer side of what it shows is
/// 88% of that, except for [`Picture::Cover`].
pub fn draw(
    canvas: &mut PixmapMut,
    picture: Picture,
    rect: Rect,
    radius: f32,
    opacity: f32,
    ts: Transform,
) {
    if let Some(artwork) = picture.artwork() {
        artwork.draw(canvas, rect, radius, opacity, ts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_picture_decodes() {
        for picture in [
            Picture::Headphones,
            Picture::Earbuds,
            Picture::Speaker,
            Picture::Folder,
            Picture::Page,
            Picture::Tray,
            Picture::Calendar,
            Picture::Cover,
        ] {
            assert!(picture.artwork().is_some(), "{picture:?}");
        }
        assert_eq!(Picture::Cover as usize, COUNT - 1);
    }
}
