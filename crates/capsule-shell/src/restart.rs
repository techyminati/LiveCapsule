// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Starts the app again after an update.

use std::path::Path;
use std::process::Command;

/// Tells the new copy that it follows an older one, which may take a moment to
/// leave.
pub const UPDATED: &str = "--updated";

/// Starts `app`, a bundle on macOS and an executable elsewhere. This copy has
/// to end afterwards.
pub fn restart(app: &Path) -> Result<(), String> {
    start(app).map_err(|error| format!("could not start {}: {error}", app.display()))
}

/// In place of this process. A child would be stopped with it when systemd
/// started the app at login.
#[cfg(target_os = "linux")]
fn start(app: &Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    // Returns only when it fails.
    Err(Command::new(app).arg(UPDATED).exec())
}

/// Through the system, so that the new copy is an app of its own and not a
/// part of this one. That matters for its permissions.
#[cfg(target_os = "macos")]
fn start(app: &Path) -> std::io::Result<()> {
    let status = Command::new("/usr/bin/open")
        .arg("-n")
        .arg(app)
        .args(["--args", UPDATED])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(status.to_string()))
    }
}

#[cfg(windows)]
fn start(app: &Path) -> std::io::Result<()> {
    Command::new(app).arg(UPDATED).spawn().map(drop)
}
