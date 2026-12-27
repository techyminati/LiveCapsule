// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The Windows side's decisions, free of Windows types so that they are tested
//! on every host.

use crate::camera::Access;

/// The widths the contract allows.
pub const NARROWEST: u32 = 640;
pub const WIDEST: u32 = 1280;

/// A picture format a camera offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub rate: f32,
}

/// The largest format within the allowed widths that is not a slide show;
/// failing that the smallest wider one, which is scaled down, and last the
/// largest narrower one.
pub fn choose_mode(modes: &[Mode]) -> Option<usize> {
    let rank = |mode: &Mode| {
        let fluent = mode.rate >= 15.0;
        let area = i64::from(mode.width) * i64::from(mode.height);
        let (class, size) = match mode.width {
            NARROWEST..=WIDEST => (2, area),
            width if width > WIDEST => (1, -area),
            _ => (0, area),
        };
        (fluent, class, size, mode.rate as i64)
    };
    (0..modes.len()).max_by_key(|&i| rank(&modes[i]))
}

/// Copies rows of BGRX into tightly packed RGB. `first` is where the top row
/// starts and `stride` the step to the next one, negative for a bottom-up
/// picture. `None` when the data is too short for that.
pub fn to_rgb(
    data: &[u8],
    width: usize,
    height: usize,
    first: usize,
    stride: isize,
) -> Option<Vec<u8>> {
    let row = width.checked_mul(4)?;
    if stride.unsigned_abs() < row {
        return None;
    }
    let mut rgb = Vec::with_capacity(width.checked_mul(height)?.checked_mul(3)?);
    for y in 0..height {
        let start = first.checked_add_signed(stride.checked_mul(y as isize)?)?;
        for pixel in data.get(start..start.checked_add(row)?)?.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
    }
    Some(rgb)
}

/// Averages `factor` by `factor` blocks, for cameras that only offer pictures
/// wider than allowed.
pub fn shrink(rgb: Vec<u8>, width: u32, height: u32) -> (Vec<u8>, u32, u32) {
    let factor = width.div_ceil(WIDEST) as usize;
    if factor <= 1 {
        return (rgb, width, height);
    }
    let (from, w, h) = (
        width as usize,
        width as usize / factor,
        height as usize / factor,
    );
    let mut out = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0usize; 3];
            for dy in 0..factor {
                let start = ((y * factor + dy) * from + x * factor) * 3;
                for pixel in rgb[start..start + factor * 3].as_chunks::<3>().0 {
                    for (total, &value) in sum.iter_mut().zip(pixel) {
                        *total += usize::from(value);
                    }
                }
            }
            out.extend(sum.map(|total| (total / (factor * factor)) as u8));
        }
    }
    (out, w as u32, h as u32)
}

/// Turns the picture upright. `degrees` is how far Media Foundation says it has
/// to be turned counterclockwise.
pub fn rotate(rgb: Vec<u8>, width: u32, height: u32, degrees: u32) -> (Vec<u8>, u32, u32) {
    let (w, h) = (width as usize, height as usize);
    let (new_w, new_h) = match degrees {
        90 | 270 => (h, w),
        180 => (w, h),
        _ => return (rgb, width, height),
    };
    let mut out = Vec::with_capacity(rgb.len());
    for y in 0..new_h {
        for x in 0..new_w {
            let (from_x, from_y) = match degrees {
                90 => (w - 1 - y, x),
                180 => (w - 1 - x, h - 1 - y),
                _ => (y, h - 1 - x),
            };
            let start = (from_y * w + from_x) * 3;
            out.extend_from_slice(&rgb[start..start + 3]);
        }
    }
    (out, new_w as u32, new_h as u32)
}

/// What the camera switches in Settings amount to. Each is "Allow", "Deny", or
/// not there.
pub fn access_from(switches: &[Option<String>]) -> Access {
    let denied = |value: &Option<String>| {
        value
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case("Deny"))
    };
    if switches.iter().any(denied) {
        Access::Denied
    } else {
        Access::Granted
    }
}

/// The ways to try a password for `name` as typed, as domain and user. A plain
/// address may be a work account or a Microsoft account.
pub fn logon_names(name: &str) -> Vec<(Option<&str>, &str)> {
    match name.split_once('\\') {
        Some((domain, user)) => vec![(Some(domain), user)],
        None if name.contains('@') => vec![(None, name), (Some("MicrosoftAccount"), name)],
        None => vec![(Some("."), name)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u32, height: u32, rate: f32) -> Mode {
        Mode {
            width,
            height,
            rate,
        }
    }

    #[test]
    fn the_mode_fits_the_allowed_widths() {
        let modes = [
            mode(320, 240, 30.0),
            mode(640, 480, 30.0),
            mode(1280, 720, 30.0),
            mode(1920, 1080, 30.0),
            mode(1280, 960, 5.0),
        ];
        assert_eq!(choose_mode(&modes), Some(2));
        let wider = [mode(3840, 2160, 30.0), mode(1920, 1080, 30.0)];
        assert_eq!(choose_mode(&wider), Some(1));
        let narrower = [mode(160, 120, 30.0), mode(320, 240, 30.0)];
        assert_eq!(choose_mode(&narrower), Some(1));
        assert_eq!(choose_mode(&[]), None);
    }

    #[test]
    fn rows_come_out_top_down_without_padding() {
        // Two rows of one pixel, eight bytes apart.
        let data = [1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0];
        assert_eq!(to_rgb(&data, 1, 2, 0, 8), Some(vec![3, 2, 1, 6, 5, 4]));
        assert_eq!(to_rgb(&data, 1, 2, 8, -8), Some(vec![6, 5, 4, 3, 2, 1]));
        assert_eq!(to_rgb(&data, 1, 3, 0, 8), None);
        assert_eq!(to_rgb(&data, 2, 1, 0, 4), None);
    }

    #[test]
    fn wide_pictures_are_averaged_down() {
        let (rgb, width, height) = shrink(vec![10; 2560 * 2 * 3], 2560, 2);
        assert_eq!((width, height, rgb.len()), (1280, 1, 1280 * 3));
        assert!(rgb.iter().all(|&v| v == 10));
    }

    #[test]
    fn pictures_turn_upright() {
        // Two pixels side by side.
        let pair = vec![1, 1, 1, 2, 2, 2];
        let swapped = vec![2, 2, 2, 1, 1, 1];
        assert_eq!(rotate(pair.clone(), 2, 1, 90), (swapped.clone(), 1, 2));
        assert_eq!(rotate(pair.clone(), 2, 1, 180), (swapped, 2, 1));
        assert_eq!(rotate(pair.clone(), 2, 1, 270), (pair.clone(), 1, 2));
        assert_eq!(rotate(pair.clone(), 2, 1, 0), (pair, 2, 1));
    }

    #[test]
    fn one_switch_turned_off_is_enough() {
        let on = Some("Allow".to_string());
        let off = Some("Deny".to_string());
        assert_eq!(access_from(&[on.clone(), None]), Access::Granted);
        assert_eq!(access_from(&[on, off]), Access::Denied);
    }

    #[test]
    fn typed_names_are_taken_apart() {
        assert_eq!(logon_names(r"PC\ann"), vec![(Some("PC"), "ann")]);
        assert_eq!(logon_names("ann"), vec![(Some("."), "ann")]);
        assert_eq!(
            logon_names("ann@example.com")[1],
            (Some("MicrosoftAccount"), "ann@example.com")
        );
    }
}
