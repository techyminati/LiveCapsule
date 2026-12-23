// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A transparent, always-on-top, click-through window at the top center of the
//! primary display. One backend per window system, all with the same `run`.

use capsule_core::BuildIsland;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
use self::windows as os;
#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;

/// Opens the window and runs its event loop on the calling thread, which must
/// be the main thread. Returns when the island asks to exit.
pub fn run(build: BuildIsland) -> Result<(), String> {
    os::run(build)
}
