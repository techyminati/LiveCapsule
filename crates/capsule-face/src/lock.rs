// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The system's lock screen.

use crate::{os, vault::Secret};
use std::sync::{mpsc::Sender, Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockEvent {
    Locked,
    Unlocked,
    Sleeping,
    /// The computer or its display is back on, or the screen saver stopped.
    Woke,
    /// Someone pressed the space bar on the lock screen.
    Space,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// The person has to allow it in the system's settings.
    NeedsPermission,
    /// A part has to be installed first, with [`Lock::set_up`].
    NeedsSetup,
    /// Not on this system or desktop.
    Unsupported,
}

pub trait Lock: Send + Sync {
    /// Reports from now on. Any program may be able to fake these: they start a
    /// scan, and never decide that something may be unlocked.
    fn watch(&self, events: Sender<LockEvent>);
    /// Whether to report [`LockEvent::Space`]. Off until it is asked for: where
    /// a key can only be had by listening for all of them, nobody listens then.
    fn watch_space(&self, on: bool);
    /// Straight from the system. False when it cannot tell.
    fn is_locked(&self) -> bool;
    /// Whether [`Lock::unlock`] works only with the person's password.
    fn needs_password(&self) -> bool;
    fn readiness(&self) -> Readiness;
    /// Installs or asks for whatever is missing. Blocks.
    fn set_up(&self) -> Result<(), String>;
    /// Undoes what `set_up` installed.
    fn tear_down(&self) -> Result<(), String>;
    /// Does nothing, and fails, unless the screen is locked. The password must
    /// never be able to reach anything but the lock screen. Blocks.
    fn unlock(&self, password: Option<&Secret>) -> Result<(), String>;
}

pub fn system() -> Arc<dyn Lock> {
    os::lock::system()
}
