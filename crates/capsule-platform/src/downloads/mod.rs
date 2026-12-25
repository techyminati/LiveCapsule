// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Follows the downloads of the person's browsers. macOS browsers publish their
//! progress for Finder, which is subscribed to. Nothing does that on Windows and
//! Linux, so there the browsers' partial files are watched.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

mod names;
// Pure, so their tests run on every host.
#[cfg(any(windows, target_os = "linux", test))]
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
mod folder;
#[cfg(any(windows, target_os = "linux", test))]
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
mod notify;
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod published;
mod report;
#[cfg(any(windows, target_os = "linux", test))]
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
mod watch;

use crate::Switch;
use capsule_core::PlatformEvent;
use std::sync::mpsc::Sender;

/// Looks at nothing until it is switched on.
pub fn spawn(events: Sender<PlatformEvent>) -> Switch {
    let (switch, switched) = Switch::new();
    #[cfg(target_os = "macos")]
    macos::spawn(events, switched);
    #[cfg(target_os = "linux")]
    linux::spawn(events, switched);
    #[cfg(windows)]
    windows::spawn(events, switched);
    switch
}

fn start(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new().name(name.into()).spawn(work) {
        log::warn!("could not start the {name} thread: {error}");
    }
}
