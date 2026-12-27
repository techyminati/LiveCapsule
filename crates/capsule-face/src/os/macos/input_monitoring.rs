// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The permission to see keys, which the space bar needs on the lock screen.
//! macOS counts the Accessibility permission for it too.

const LISTEN_EVENT: u32 = 1;
const GRANTED: u32 = 0;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDCheckAccess(request: u32) -> u32;
    fn IOHIDRequestAccess(request: u32) -> bool;
}

/// Never prompts.
pub fn allowed() -> bool {
    // SAFETY: takes a plain number.
    unsafe { IOHIDCheckAccess(LISTEN_EVENT) == GRANTED }
}

/// Shows the system's prompt if the person was never asked. After a refusal
/// only System Settings can change the answer.
pub fn ask() -> bool {
    // SAFETY: takes a plain number.
    unsafe { IOHIDRequestAccess(LISTEN_EVENT) }
}
