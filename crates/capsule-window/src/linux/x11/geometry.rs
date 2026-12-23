// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Pure arithmetic for the X11 backend: scale, shapes, pixels, and uploads.

use capsule_core::Rect;

/// `GDK_SCALE` wins over `Xft.dpi`; both are clamped to what the UI supports.
pub fn scale_from(gdk_scale: Option<&str>, xft_dpi: Option<f64>) -> f32 {
    let usable = |v: &f64| v.is_finite() && *v > 0.0;
    gdk_scale
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(usable)
        .or_else(|| xft_dpi.filter(usable).map(|dpi| dpi / 96.0))
        .unwrap_or(1.0)
        .clamp(1.0, 4.0) as f32
}

/// A rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

/// The smallest pixel rectangle covering `rect`, clipped to the window.
/// `None` when nothing of it is left.
pub fn physical(rect: Rect, scale: f32, width: u16, height: u16) -> Option<Area> {
    if !(rect.width > 0.0 && rect.height > 0.0) {
        return None;
    }
    let clip = |v: f32, max: u16| v.clamp(0.0, f32::from(max)) as u16;
    let x = clip((rect.x * scale).floor(), width);
    let y = clip((rect.y * scale).floor(), height);
    let right = clip(((rect.x + rect.width) * scale).ceil(), width);
    let bottom = clip(((rect.y + rect.height) * scale).ceil(), height);
    (right > x && bottom > y).then(|| Area {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

/// Premultiplied RGBA to the 32-bit ZPixmap layout of the server's byte order.
pub fn to_server_pixels(rgba: &[u8], out: &mut [u8], msb_first: bool) {
    let pixels = rgba.as_chunks::<4>().0.iter();
    for (&[r, g, b, a], dst) in pixels.zip(out.as_chunks_mut::<4>().0) {
        *dst = if msb_first {
            [a, r, g, b]
        } else {
            [b, g, r, a]
        };
    }
}

/// The bounding box of the pixels that differ between two frames of `width`.
pub fn changed_area(old: &[u8], new: &[u8], width: u16) -> Option<Area> {
    let stride = usize::from(width) * 4;
    if stride == 0 {
        return None;
    }
    let (mut left, mut right) = (usize::from(width), 0);
    let (mut top, mut bottom) = (None, 0);
    for (y, (a, b)) in old
        .chunks_exact(stride)
        .zip(new.chunks_exact(stride))
        .enumerate()
    {
        if a == b {
            continue;
        }
        let differs = |(p, q): (&[u8; 4], &[u8; 4])| p != q;
        let pairs = || a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
        let first = pairs().position(differs).unwrap_or(0);
        let last = pairs().rposition(differs).unwrap_or(0);
        left = left.min(first);
        right = right.max(last + 1);
        top.get_or_insert(y);
        bottom = y + 1;
    }
    top.map(|top| Area {
        x: left as u16,
        y: top as u16,
        width: (right - left) as u16,
        height: (bottom - top) as u16,
    })
}

/// Splits `area` into horizontal bands whose pixels fit in `max_bytes`.
pub fn bands(area: Area, max_bytes: usize) -> impl Iterator<Item = Area> {
    let rows = (max_bytes / (usize::from(area.width) * 4).max(1)).clamp(1, usize::from(u16::MAX));
    (0..area.height).step_by(rows).map(move |offset| Area {
        y: area.y + offset,
        height: (area.height - offset).min(rows as u16),
        ..area
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: u16, y: u16, width: u16, height: u16) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn scale_prefers_gdk_and_is_clamped() {
        assert_eq!(scale_from(None, None), 1.0);
        assert_eq!(scale_from(None, Some(144.0)), 1.5);
        assert_eq!(scale_from(Some("2"), Some(144.0)), 2.0);
        assert_eq!(scale_from(Some("junk"), Some(192.0)), 2.0);
        assert_eq!(scale_from(Some("9"), None), 4.0);
        assert_eq!(scale_from(None, Some(48.0)), 1.0);
        assert_eq!(scale_from(Some("NaN"), Some(f64::NAN)), 1.0);
    }

    #[test]
    fn regions_cover_partial_pixels_and_stay_inside() {
        let rect = Rect::new(10.5, 0.0, 20.0, 10.2);
        assert_eq!(physical(rect, 1.0, 420, 240), Some(area(10, 0, 21, 11)));
        assert_eq!(physical(rect, 2.0, 30, 240), Some(area(21, 0, 9, 21)));
        assert_eq!(physical(Rect::default(), 1.0, 420, 240), None);
        assert_eq!(
            physical(Rect::new(500.0, 0.0, 5.0, 5.0), 1.0, 420, 240),
            None
        );
    }

    #[test]
    fn pixels_follow_the_byte_order() {
        let mut out = [0; 4];
        to_server_pixels(&[1, 2, 3, 4], &mut out, false);
        assert_eq!(out, [3, 2, 1, 4]);
        to_server_pixels(&[1, 2, 3, 4], &mut out, true);
        assert_eq!(out, [4, 1, 2, 3]);
    }

    #[test]
    fn only_the_changed_box_is_found() {
        let old = [0; 4 * 4 * 3];
        let mut new = old;
        assert_eq!(changed_area(&old, &new, 4), None);
        new[(4 + 1) * 4] = 1;
        new[(2 * 4 + 2) * 4 + 3] = 1;
        assert_eq!(changed_area(&old, &new, 4), Some(area(1, 1, 2, 2)));
    }

    #[test]
    fn uploads_are_split_into_whole_rows() {
        let parts: Vec<_> = bands(area(2, 3, 10, 7), 130).collect();
        assert_eq!(
            parts,
            [area(2, 3, 10, 3), area(2, 6, 10, 3), area(2, 9, 10, 1)]
        );
        assert_eq!(bands(area(0, 0, 100, 2), 1).count(), 2);
    }
}
