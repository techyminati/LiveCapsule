// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The time and date where the person is, on the clock that they chose.

use capsule_core::Today;
use chrono::{Local, NaiveDateTime};

pub fn today() -> Today {
    read(Local::now().naive_local(), twelve_hours())
}

fn read(at: NaiveDateTime, twelve_hours: bool) -> Today {
    let (time, half) = if twelve_hours {
        ("%-I:%M", "%p")
    } else {
        ("%H:%M", "")
    };
    Today {
        time: at.format(time).to_string(),
        half: at.format(half).to_string(),
        date: at.format("%A, %B %-d").to_string(),
    }
}

/// Whether the system's clock says "PM".
#[cfg(target_os = "macos")]
fn twelve_hours() -> bool {
    use objc2_foundation::{ns_string, NSDateFormatter, NSLocale};
    // "j" stands for the hour as this person writes it, which has an "a" for the
    // half of the day.
    let locale = NSLocale::currentLocale();
    NSDateFormatter::dateFormatFromTemplate_options_locale(ns_string!("j"), 0, Some(&locale))
        .is_some_and(|format| format.to_string().contains('a'))
}

#[cfg(windows)]
fn twelve_hours() -> bool {
    use std::ffi::c_void;
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    let mut format = [0u16; 80];
    let mut size = std::mem::size_of_val(&format) as u32;
    // SAFETY: `size` is what `format` holds in bytes, and both are live locals
    // that outlive the call.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\International"),
            w!("sShortTime"),
            RRF_RT_REG_SZ,
            None,
            Some(format.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    // Such as "h:mm tt" or "HH:mm". Some write a plain "h" after the hour.
    let has = |letter: u8| format.contains(&u16::from(letter));
    read.is_ok() && has(b'h') && !has(b'H')
}

/// GNOME's setting, and otherwise what is usual where the person lives. Asked for
/// once, because it takes another program.
#[cfg(target_os = "linux")]
fn twelve_hours() -> bool {
    static TWELVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TWELVE.get_or_init(|| {
        let setting = std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "clock-format"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| chosen(&output.stdout));
        setting.unwrap_or_else(|| {
            let locale = ["LC_ALL", "LC_TIME", "LANG"]
                .iter()
                .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
            usual(&locale.unwrap_or_default())
        })
    })
}

/// `gsettings` prints `'12h'` or `'24h'`.
#[cfg(any(target_os = "linux", test))]
fn chosen(stdout: &[u8]) -> Option<bool> {
    match String::from_utf8_lossy(stdout).trim() {
        "'12h'" => Some(true),
        "'24h'" => Some(false),
        _ => None,
    }
}

/// Whether a locale such as `en_US.UTF-8` counts to twelve.
#[cfg(any(target_os = "linux", test))]
fn usual(locale: &str) -> bool {
    let country = locale.split(['.', '@']).next().unwrap_or_default();
    let country = country.split_once('_').map_or("", |(_, country)| country);
    ["US", "CA", "AU", "NZ", "IN", "PK", "BD", "PH", "EG", "SA"].contains(&country)
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn twelve_hours() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn both_clocks_read_as_people_write_them() {
        let at = |hour, minute| {
            NaiveDate::from_ymd_opt(2026, 12, 7)
                .and_then(|day| day.and_hms_opt(hour, minute, 59))
                .expect("a time")
        };
        let words = |at, twelve| {
            let Today { time, half, date } = read(at, twelve);
            assert_eq!(date, "Monday, December 7");
            (time, half)
        };
        let is = |time: &str, half: &str| (time.to_string(), half.to_string());
        assert_eq!(words(at(9, 41), true), is("9:41", "AM"));
        assert_eq!(words(at(0, 5), true), is("12:05", "AM"));
        assert_eq!(words(at(21, 41), true), is("9:41", "PM"));
        assert_eq!(words(at(9, 41), false), is("09:41", ""));
        assert_eq!(words(at(21, 41), false), is("21:41", ""));
    }

    #[test]
    fn the_system_says_which_clock() {
        assert_eq!(chosen(b"'12h'\n"), Some(true));
        assert_eq!(chosen(b"'24h'\n"), Some(false));
        assert_eq!(chosen(b"No such key\n"), None);
        assert!(usual("en_US.UTF-8"));
        assert!(usual("hi_IN"));
        assert!(!usual("de_DE.UTF-8@euro"));
        assert!(!usual("C"));
        assert!(!usual(""));
        // Whatever it is here, it can be read.
        assert!(!today().time.is_empty());
    }
}
