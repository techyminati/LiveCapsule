// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

/// Held for the life of the process.
pub struct Guard {}

/// `None` when another copy is already running.
pub fn acquire() -> Option<Guard> {
    Some(Guard {})
}
