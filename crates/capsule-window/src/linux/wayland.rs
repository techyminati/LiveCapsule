// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use capsule_core::BuildIsland;

/// True when a Wayland compositor is reachable and offers layer-shell.
pub fn supported() -> bool {
    false
}

pub fn run(_build: BuildIsland) -> Result<(), String> {
    Err("not implemented".into())
}
