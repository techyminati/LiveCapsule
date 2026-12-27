// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Media-session and battery backends, one module per operating system.
//!
//! Each `spawn` starts its own background thread,
//! sends an initial event promptly, then sends only on change. Backends never
//! panic on missing services: they log and report `None`.

use capsule_core::{MediaController, PlatformEvent};
use std::sync::{mpsc::Sender, Arc};

mod battery;
mod curl;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[path = "linux/parse.rs"]
mod linux_parse;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[path = "linux/sound_parse.rs"]
mod linux_sound;

// Also at the root for its tests.
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[path = "macos/profiler.rs"]
mod macos_profiler;

#[cfg(target_os = "linux")]
#[path = "linux/mod.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "macos/mod.rs"]
mod os;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod os;
// Kept at the root so its tests also run on the machines that build the other backends.
#[cfg(any(windows, test))]
#[path = "windows/convert.rs"]
mod windows_convert;

pub mod alarm;
pub mod calendar;
pub mod chime;
pub mod downloads;
pub mod microphone;
mod switch;
pub mod updates;
pub use switch::Switch;

/// Starts every backend for this platform that needs no permission.
pub fn spawn(events: Sender<PlatformEvent>) -> Arc<dyn MediaController> {
    #[cfg(target_os = "linux")]
    alarm::spawn(events.clone());
    os::power::spawn(events.clone());
    os::audio::spawn(events.clone());
    os::privacy::spawn(events.clone());
    os::media::spawn(events)
}
