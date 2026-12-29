// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Unlocks the computer when its owner looks at it.
//!
//! A webcam sees a flat picture, so this is a convenience and not a stronger
//! lock. It is off until someone turns it on. Frames stay in memory; only
//! embeddings are kept, sealed by the [`vault`].

pub mod camera;
pub mod engine;
pub mod enroll;
pub mod light;
pub mod liveness;
pub mod lock;
pub mod places;
pub mod store;
mod types;
pub mod vault;
pub mod vision;
pub use types::*;

// What needs no Linux is also tested on the machines that build the other backends.
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[path = "os/linux/pure/mod.rs"]
mod linux_pure;

#[cfg(target_os = "linux")]
#[path = "os/linux/mod.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "os/macos/mod.rs"]
mod os;
#[cfg(windows)]
#[path = "os/windows/mod.rs"]
mod os;
#[cfg(windows)]
pub use os::setup::setup_command;

// The Windows side's plain functions are tested on every host.
#[cfg(all(test, not(windows)))]
#[path = "os/windows/logic.rs"]
mod windows_logic;

/// Only the Mac has these: a tap on the trackpad, the permission that the space
/// bar needs, and face unlock for `sudo`.
#[cfg(target_os = "macos")]
pub use os::{haptic, input_monitoring, sudo};
