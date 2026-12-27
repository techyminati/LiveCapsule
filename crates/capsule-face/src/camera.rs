// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Pictures from a webcam.

use crate::{os, Frame};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraInfo {
    /// Stays the same when the camera is plugged in again.
    pub id: String,
    pub name: String,
    pub built_in: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Granted,
    /// Nobody has been asked yet.
    Unknown,
    Denied,
}

/// A camera that is on. Dropping it turns it off, and with it its light.
pub trait Camera: Send {
    /// The newest picture. `None` until the first one, at 640 to 1280 pixels
    /// wide. The same one again until there is a newer one.
    fn latest(&self) -> Option<Arc<Frame>>;
}

pub fn list() -> Vec<CameraInfo> {
    os::camera::list()
}

/// Turns a camera on, the system's default one for `None`. Blocks for as long
/// as that takes. Never asks for permission.
pub fn open(id: Option<&str>) -> Result<Box<dyn Camera>, String> {
    os::camera::open(id)
}

pub fn access() -> Access {
    os::camera::access()
}

/// Blocks until the person has answered, if the system asks at all.
pub fn ask_for_access() -> Access {
    os::camera::ask_for_access()
}
