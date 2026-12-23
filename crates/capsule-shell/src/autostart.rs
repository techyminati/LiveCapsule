// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

pub fn is_enabled() -> bool {
    false
}

pub fn set_enabled(_enabled: bool) -> Result<(), String> {
    Err("not implemented".into())
}
