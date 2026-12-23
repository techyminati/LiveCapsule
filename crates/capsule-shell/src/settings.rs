// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use capsule_core::Settings;

/// Defaults when the file is missing or unreadable.
pub fn load() -> Settings {
    Settings::default()
}

pub fn save(_settings: &Settings) -> Result<(), String> {
    Ok(())
}
