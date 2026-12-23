// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The system's "reduce motion" setting, read once when the island starts.

/// True when the person asked the system for less motion.
#[cfg(target_os = "macos")]
pub fn reduced() -> bool {
    use objc2_app_kit::NSWorkspace;
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(windows)]
pub fn reduced() -> bool {
    use std::ffi::c_void;
    use windows::core::BOOL;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    let mut animations = BOOL(1);
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL, and the pointer
    // refers to a live local that outlives the call.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut animations as *mut BOOL as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && !animations.as_bool()
}

/// GNOME's switch. Other desktops and missing tools count as "not reduced".
#[cfg(target_os = "linux")]
pub fn reduced() -> bool {
    std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .output()
        .is_ok_and(|output| output.status.success() && reduces(&output.stdout))
}

/// `gsettings` prints `false` when animations are off.
#[cfg(any(target_os = "linux", test))]
fn reduces(stdout: &[u8]) -> bool {
    String::from_utf8_lossy(stdout).trim() == "false"
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn reduced() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::reduces;

    #[test]
    fn gsettings_false_means_reduced() {
        assert!(reduces(b"false\n"));
        assert!(!reduces(b"true\n"));
        assert!(!reduces(b""));
        assert!(!reduces(b"@b false"));
    }
}
