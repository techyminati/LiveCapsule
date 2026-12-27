// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Turns the camera's BGRA buffers into the pictures the models read.

const NARROWEST: u32 = 640;
const WIDEST: u32 = 1280;

/// The size a picture of this size is handed on at.
pub fn target_size(width: u32, height: u32) -> (u32, u32) {
    let wanted = width.clamp(NARROWEST, WIDEST);
    if wanted == width || width == 0 {
        return (width, height);
    }
    let height = (u64::from(height) * u64::from(wanted) + u64::from(width) / 2) / u64::from(width);
    (wanted, (height as u32).max(1))
}

/// Packed RGB8 at [`target_size`] from BGRA rows that are `stride` bytes
/// apart. `None` when the buffer is too short for what it claims to hold.
pub fn to_rgb(bgra: &[u8], width: u32, height: u32, stride: usize) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h) = (width as usize, height as usize);
    let row = w.checked_mul(4)?;
    if w == 0 || h == 0 || stride < row {
        return None;
    }
    // The last row need not be padded.
    if bgra.len() < stride.checked_mul(h - 1)?.checked_add(row)? {
        return None;
    }
    let (out_width, out_height) = target_size(width, height);
    let (ow, oh) = (out_width as usize, out_height as usize);
    let mut rgb = Vec::with_capacity(ow * oh * 3);
    if (ow, oh) == (w, h) {
        for line in bgra.chunks(stride).take(h) {
            for pixel in line[..row].as_chunks::<4>().0 {
                rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
        }
        return Some((out_width, out_height, rgb));
    }
    // Each output pixel is the average of the source pixels it covers.
    let span = |i: usize, from: usize, to: usize| {
        let start = i * from / to;
        start..((i + 1) * from / to).max(start + 1)
    };
    for y in 0..oh {
        let rows = span(y, h, oh);
        for x in 0..ow {
            let columns = span(x, w, ow);
            let mut sum = [0u32; 3];
            for source in rows.clone() {
                let line = &bgra[source * stride..][..row];
                for pixel in line[columns.start * 4..columns.end * 4].as_chunks::<4>().0 {
                    sum[0] += u32::from(pixel[2]);
                    sum[1] += u32::from(pixel[1]);
                    sum[2] += u32::from(pixel[0]);
                }
            }
            let count = (rows.len() * columns.len()) as u32;
            rgb.extend(sum.map(|channel| ((channel + count / 2) / count) as u8));
        }
    }
    Some((out_width, out_height, rgb))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn padded(width: u32, height: u32, padding: usize) -> (Vec<u8>, usize) {
        let stride = width as usize * 4 + padding;
        let mut bytes = vec![0xee; stride * height as usize];
        for y in 0..height as usize {
            for x in 0..width as usize {
                bytes[y * stride + x * 4..][..4].copy_from_slice(&[10, 20, 30, 255]);
            }
        }
        (bytes, stride)
    }

    #[test]
    fn row_padding_is_left_out_and_blue_and_red_swap() {
        let (bytes, stride) = padded(640, 3, 64);
        let (w, h, rgb) = to_rgb(&bytes, 640, 3, stride).unwrap();
        assert_eq!((w, h, rgb.len()), (640, 3, 640 * 3 * 3));
        assert!(rgb.as_chunks::<3>().0.iter().all(|p| p == &[30, 20, 10]));
    }

    #[test]
    fn resizing_keeps_colors_and_shape() {
        for (width, height, expected) in [
            (1920, 1080, (1280, 720)),
            (3840, 2160, (1280, 720)),
            (320, 240, (640, 480)),
            (1280, 960, (1280, 960)),
        ] {
            let (bytes, stride) = padded(width, height, 32);
            let (w, h, rgb) = to_rgb(&bytes, width, height, stride).unwrap();
            assert_eq!((w, h), expected);
            assert!(rgb.as_chunks::<3>().0.iter().all(|p| p == &[30, 20, 10]));
        }
    }

    #[test]
    fn an_unpadded_last_row_is_enough_but_less_is_not() {
        let (bytes, stride) = padded(640, 2, 16);
        assert!(to_rgb(&bytes[..stride + 2560], 640, 2, stride).is_some());
        assert!(to_rgb(&bytes[..stride + 2559], 640, 2, stride).is_none());
        assert!(to_rgb(&bytes, 640, 2, 100).is_none());
        assert!(to_rgb(&bytes, 0, 2, stride).is_none());
    }
}
