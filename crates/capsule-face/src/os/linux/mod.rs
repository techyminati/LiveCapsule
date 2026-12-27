// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

pub mod camera;
pub mod lock;
pub mod places;
mod secrets;
mod space;
pub mod vault;

use std::time::Duration;
use zbus::blocking::{connection::Builder, Connection};

/// Connects with a reply timeout, so one frozen service cannot hang a caller.
fn connect(builder: zbus::Result<Builder<'_>>) -> zbus::Result<Connection> {
    builder?.method_timeout(Duration::from_secs(3)).build()
}
