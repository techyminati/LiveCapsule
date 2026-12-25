// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

mod dnd;
mod wayland;
mod x11;

use capsule_core::BuildIsland;

/// Layer-shell where the compositor has it. GNOME does not, so it gets an X11
/// window through XWayland.
pub fn run(build: BuildIsland) -> Result<(), String> {
    if wayland::supported() {
        wayland::run(build)
    } else {
        x11::run(build)
    }
}
