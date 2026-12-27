// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Which camera format to ask for, and turning its pictures into RGB.

pub const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*code)
}

pub const YUYV: u32 = fourcc(b"YUYV");
pub const NV12: u32 = fourcc(b"NV12");
pub const MJPG: u32 = fourcc(b"MJPG");
pub const JPEG: u32 = fourcc(b"JPEG");

/// The colour formats that can be read. Infrared cameras offer only grey ones.
pub fn supported(format: u32) -> bool {
    [YUYV, NV12, MJPG, JPEG].contains(&format)
}

/// Some infrared cameras claim a colour format, but say what they are.
pub fn infrared(name: &str) -> bool {
    name.split(|c: char| !c.is_alphanumeric())
        .any(|word| word.eq_ignore_ascii_case("ir") || word.eq_ignore_ascii_case("infrared"))
}

/// One format, size, and frame rate a camera offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// The mode to stream: fast enough first, then 1280x720, then 640x480, then
/// anything between those widths. Uncompressed wins a tie.
pub fn best_mode(modes: &[Mode]) -> Option<Mode> {
    modes
        .iter()
        .copied()
        .filter(|m| supported(m.format) && m.width > 0 && m.height > 0)
        .max_by_key(|m| {
            let size = match (m.width, m.height) {
                (1280, 720) => 3,
                (640, 480) => 2,
                (640..=1280, _) => 1,
                _ => 0,
            };
            // Too small to recognize anyone is worse than too large.
            let wide_enough = m.width >= 640;
            let raw = m.format == YUYV || m.format == NV12;
            let area = u64::from(m.width) * u64::from(m.height);
            // Of the other sizes, the one closest to 1280x720.
            let near = u64::MAX - area.abs_diff(1280 * 720);
            (
                m.fps >= 24,
                m.fps >= 15,
                wide_enough,
                size,
                near,
                raw,
                m.fps,
            )
        })
}

#[derive(Debug, PartialEq, Eq)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// BT.601 with limited range, which is what webcams send.
fn rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let c = 298 * (i32::from(y) - 16) + 128;
    let (d, e) = (i32::from(u) - 128, i32::from(v) - 128);
    let clamp = |x: i32| (x >> 8).clamp(0, 255) as u8;
    [
        clamp(c + 409 * e),
        clamp(c - 100 * d - 208 * e),
        clamp(c + 516 * d),
    ]
}

/// The bytes a picture takes up, if its last row is complete but not padded.
fn needed(rows: usize, stride: usize, row: usize) -> Option<usize> {
    rows.checked_sub(1)?.checked_mul(stride)?.checked_add(row)
}

/// `stride` is the length of a row in bytes, padding included. `None` when the
/// data is too short for the size.
pub fn yuyv_to_rgb(data: &[u8], width: u32, height: u32, stride: u32) -> Option<Rgb> {
    let (w, h) = (width as usize, height as usize);
    let row = w.checked_mul(2)?;
    let stride = (stride as usize).max(row);
    if w == 0 || w % 2 != 0 || data.len() < needed(h, stride, row)? {
        return None;
    }
    let mut pixels = Vec::with_capacity(w * h * 3);
    for line in data.chunks(stride).take(h) {
        for p in line[..row].as_chunks::<4>().0 {
            pixels.extend_from_slice(&rgb(p[0], p[1], p[3]));
            pixels.extend_from_slice(&rgb(p[2], p[1], p[3]));
        }
    }
    Some(Rgb {
        width,
        height,
        pixels,
    })
}

/// A plane of brightness, then one of colour at half the size in each
/// direction, both with rows `stride` bytes long.
pub fn nv12_to_rgb(data: &[u8], width: u32, height: u32, stride: u32) -> Option<Rgb> {
    let (w, h) = (width as usize, height as usize);
    let stride = (stride as usize).max(w);
    if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 {
        return None;
    }
    let chroma_at = stride.checked_mul(h)?;
    if data.len() < chroma_at.checked_add(needed(h / 2, stride, w)?)? {
        return None;
    }
    let (luma, chroma) = data.split_at(chroma_at);
    let mut pixels = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        let line = &luma[y * stride..][..w];
        let colour = &chroma[y / 2 * stride..][..w];
        for x in 0..w {
            pixels.extend_from_slice(&rgb(line[x], colour[x & !1], colour[x | 1]));
        }
    }
    Some(Rgb {
        width,
        height,
        pixels,
    })
}

/// Keeps every nth pixel of a picture wider than 1280, for cameras that offer
/// nothing smaller.
pub fn shrink(picture: Rgb) -> Rgb {
    let step = picture.width.div_ceil(1280) as usize;
    if step <= 1 {
        return picture;
    }
    let row = picture.width as usize * 3;
    let width = picture.width as usize / step;
    let height = picture.height as usize / step;
    let mut pixels = Vec::with_capacity(width * height * 3);
    for line in picture.pixels.chunks_exact(row).step_by(step).take(height) {
        for pixel in line.as_chunks::<3>().0.iter().step_by(step).take(width) {
            pixels.extend_from_slice(pixel);
        }
    }
    Rgb {
        width: width as u32,
        height: height as u32,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(format: u32, width: u32, height: u32, fps: u32) -> Mode {
        Mode {
            format,
            width,
            height,
            fps,
        }
    }

    #[test]
    fn prefers_720p_at_30_over_a_slow_uncompressed_one() {
        let modes = [
            mode(YUYV, 640, 480, 30),
            mode(YUYV, 1280, 720, 10),
            mode(MJPG, 1280, 720, 30),
            mode(MJPG, 1920, 1080, 30),
        ];
        assert_eq!(best_mode(&modes), Some(mode(MJPG, 1280, 720, 30)));
        assert_eq!(best_mode(&modes[..2]), Some(mode(YUYV, 640, 480, 30)));
    }

    #[test]
    fn falls_back_to_what_there_is() {
        let grey = mode(fourcc(b"GREY"), 640, 360, 30);
        assert_eq!(best_mode(&[grey]), None);
        let modes = [mode(YUYV, 320, 240, 30), mode(YUYV, 1920, 1080, 30)];
        assert_eq!(best_mode(&modes), Some(modes[1]));
    }

    #[test]
    fn infrared_is_a_word_not_a_substring() {
        assert!(infrared("HD Webcam: IR Camera"));
        assert!(infrared("Infrared sensor"));
        assert!(!infrared("Iris Webcam"));
        assert!(!infrared("AIR Cam"));
    }

    #[test]
    fn yuyv_skips_row_padding_and_uses_limited_range() {
        // Black and white, then red, each row followed by two bytes of padding.
        let data = [16, 128, 235, 128, 9, 9, 81, 90, 81, 240];
        let picture = yuyv_to_rgb(&data, 2, 2, 6).unwrap();
        assert_eq!(picture.pixels[..6], [0, 0, 0, 255, 255, 255]);
        assert_eq!(picture.pixels[6..9], [255, 0, 0]);
        assert_eq!(yuyv_to_rgb(&data[..9], 2, 2, 6), None);
    }

    #[test]
    fn nv12_reads_colour_after_the_padded_brightness() {
        let data = [81, 81, 0, 0, 81, 81, 0, 0, 90, 240];
        let picture = nv12_to_rgb(&data, 2, 2, 4).unwrap();
        assert_eq!(picture.pixels, [255, 0, 0].repeat(4));
        assert_eq!(nv12_to_rgb(&data[..9], 2, 2, 4), None);
    }

    #[test]
    fn shrinks_only_wide_pictures() {
        let wide = Rgb {
            width: 1920,
            height: 2,
            pixels: vec![7; 1920 * 2 * 3],
        };
        let small = shrink(wide);
        assert_eq!((small.width, small.height), (960, 1));
        assert_eq!(small.pixels.len(), 960 * 3);
    }
}
