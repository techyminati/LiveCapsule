// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

pub mod camera;
pub mod lock;
mod logic;
mod pipe;
pub mod places;
pub mod setup;
pub mod vault;
/// Shared with the sign-in provider, which compiles the same file and uses the
/// other half.
#[allow(dead_code)]
#[path = "../../../../capsule-signin/src/wire.rs"]
mod wire;

use windows::core::PCWSTR;

/// A string for the calls that want one null terminated.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Valid for as long as `text` is.
fn pcwstr(text: &[u16]) -> PCWSTR {
    PCWSTR(text.as_ptr())
}
