// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The app's end of the pipe to the sign-in provider.

use super::wire;
use crate::vault::Secret;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows::Win32::Security::{
    IsWellKnownSid, WinLocalSystemSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
};
use windows::Win32::Storage::FileSystem::{
    FILE_GENERIC_READ, FILE_WRITE_DATA, SECURITY_IDENTIFICATION,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;

/// How long to wait for the provider to serve the pipe.
const PATIENCE: Duration = Duration::from_secs(5);
const PIPE_BUSY: i32 = 231;

fn connect(locked: &dyn Fn() -> bool) -> Result<File, String> {
    let mut session = 0;
    // SAFETY: our own process id and a writable out value.
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session) }
        .map_err(|e| format!("cannot find the session: {e}"))?;
    let name = wire::pipe_name(session);
    let deadline = Instant::now() + PATIENCE;
    loop {
        if !locked() {
            return Err("the screen is not locked".into());
        }
        let opened = OpenOptions::new()
            // Not GENERIC_WRITE, which the provider does not grant.
            .access_mode(FILE_GENERIC_READ.0 | FILE_WRITE_DATA.0)
            // Whoever serves the pipe may learn who we are, not act as us.
            .security_qos_flags(SECURITY_IDENTIFICATION.0)
            .open(&name);
        match opened {
            Ok(pipe) => return Ok(pipe),
            Err(error)
                if Instant::now() < deadline
                    && (error.kind() == std::io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(PIPE_BUSY)) =>
            {
                thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(format!("the lock screen is not listening: {error}")),
        }
    }
}

/// Whether SYSTEM owns the pipe. Only a process running as SYSTEM can create one
/// that says so, and an unprivileged program may not look into such a process
/// to ask it directly.
fn served_by_system(pipe: &File) -> bool {
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: a live handle; `owner` points into `descriptor`, which is freed
    // after its last use.
    unsafe {
        let status = GetSecurityInfo(
            HANDLE(pipe.as_raw_handle()),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        );
        if status.is_err() {
            return false;
        }
        let system = IsWellKnownSid(owner, WinLocalSystemSid).as_bool();
        LocalFree(Some(HLOCAL(descriptor.0)));
        system
    }
}

/// Hands the password to the lock screen, if that is who is listening.
pub fn send(password: &Secret, locked: &dyn Fn() -> bool) -> Result<(), String> {
    let message = wire::encode(password.bytes()).ok_or("this password cannot be typed in")?;
    let mut pipe = connect(locked)?;
    if !served_by_system(&pipe) {
        return Err("another program is posing as the lock screen".into());
    }
    if !locked() {
        return Err("the screen is not locked".into());
    }
    let fail = |e: std::io::Error| format!("cannot reach the lock screen: {e}");
    pipe.write_all(&message).map_err(fail)?;
    let mut reply = [wire::REFUSED];
    pipe.read_exact(&mut reply).map_err(fail)?;
    if reply[0] != wire::ACCEPTED {
        return Err("the lock screen did not take the password".into());
    }
    Ok(())
}
