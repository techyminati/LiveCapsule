// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Whether an app is using the microphone or the camera, from the consent store
//! that drives Windows' own tray indicator. The worker sleeps until the
//! registry reports a change.

use capsule_core::{PlatformEvent, Privacy};
use std::sync::mpsc::Sender;
use std::thread;
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME,
    RRF_RT_REG_QWORD,
};
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
use windows::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects, INFINITE};

const WINDOWS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion";
const DEVICES: [&str; 2] = ["microphone", "webcam"];

pub fn spawn(events: Sender<PlatformEvent>) {
    let fallback = events.clone();
    let worker = thread::Builder::new()
        .name("capsule-privacy".into())
        .spawn(move || run(&events));
    if let Err(error) = worker {
        log::warn!("cannot watch microphone and camera use: {error}");
        let _ = fallback.send(PlatformEvent::Privacy(Privacy::default()));
    }
}

fn run(events: &Sender<PlatformEvent>) {
    // Each watch is armed before the first read, so no change falls between.
    let mut watches = DEVICES.map(Watch::open);
    let mut sent = None;
    loop {
        let [microphone, camera] = DEVICES.map(in_use_now);
        let state = Privacy { microphone, camera };
        if sent != Some(state) {
            if events.send(PlatformEvent::Privacy(state)).is_err() {
                return;
            }
            sent = Some(state);
        }

        let handles: Vec<HANDLE> = watches.iter().flatten().map(|w| w.event.0).collect();
        if handles.is_empty() {
            log::warn!("cannot watch microphone and camera use");
            return;
        }
        // SAFETY: every handle is an event owned by a live entry of `watches`.
        let woke = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        let signalled = woke.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        let Some(&handle) = handles.get(signalled) else {
            log::warn!("stopped watching microphone and camera use: {woke:?}");
            return;
        };
        for (device, watch) in DEVICES.into_iter().zip(&mut watches) {
            let Some(current) = watch.as_ref().filter(|w| w.event.0 == handle) else {
                continue;
            };
            // Re-arm before the next read. A stand-in for a missing key, or a
            // deleted key, is opened afresh.
            if !(current.exact && current.arm()) {
                *watch = Watch::open(device);
            }
        }
    }
}

fn consent_path(device: &str) -> String {
    format!(r"{WINDOWS_KEY}\CapabilityAccessManager\ConsentStore\{device}")
}

struct Key(HKEY);

impl Key {
    fn open(parent: HKEY, path: PCWSTR) -> Option<Self> {
        let mut key = HKEY::default();
        // SAFETY: `path` is null terminated and `key` is writable for the call.
        let status = unsafe { RegOpenKeyExW(parent, path, None, KEY_READ, &mut key) };
        (status == ERROR_SUCCESS).then_some(Self(key))
    }

    fn current_user(path: &str) -> Option<Self> {
        Self::open(HKEY_CURRENT_USER, PCWSTR(HSTRING::from(path).as_ptr()))
    }

    /// Null-terminated names of the direct subkeys.
    fn subkeys(&self) -> Vec<Vec<u16>> {
        let mut names = Vec::new();
        // Key names are limited to 255 characters.
        let mut buffer = [0u16; 256];
        for index in 0.. {
            let mut length = buffer.len() as u32;
            // SAFETY: `length` states the capacity of `buffer`.
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    Some(PWSTR(buffer.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            let mut name = buffer[..(length as usize).min(buffer.len())].to_vec();
            name.push(0);
            names.push(name);
        }
        names
    }

    fn qword(&self, subkey: &[u16], value: PCWSTR) -> Option<u64> {
        let mut data = 0u64;
        let mut size = size_of::<u64>() as u32;
        // SAFETY: `subkey` came from `subkeys` and is null terminated; `size`
        // states the capacity of `data`.
        let status = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR(subkey.as_ptr()),
                value,
                RRF_RT_REG_QWORD,
                None,
                Some((&raw mut data).cast()),
                Some(&mut size),
            )
        };
        (status == ERROR_SUCCESS).then_some(data)
    }

    fn any_app_active(&self, boot: u64) -> bool {
        self.subkeys().iter().any(|app| {
            let start = self.qword(app, w!("LastUsedTimeStart"));
            let stop = self.qword(app, w!("LastUsedTimeStop"));
            matches!((start, stop), (Some(start), Some(stop)) if in_use(start, stop, boot))
        })
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key was opened by `Key::open` and is closed only here.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle was created by `Watch::on` and is closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// A pending change notification on one key.
struct Watch {
    // Dropped first: closing a watched key signals its event.
    key: Key,
    event: Event,
    /// False while an ancestor stands in for a key that does not exist yet.
    exact: bool,
}

impl Watch {
    fn open(device: &str) -> Option<Self> {
        let path = consent_path(device);
        if let Some(watch) = Key::current_user(&path).and_then(|key| Self::on(key, true)) {
            return Some(watch);
        }
        let mut ancestor = path.as_str();
        while ancestor.len() > WINDOWS_KEY.len() {
            ancestor = ancestor.rsplit_once('\\')?.0;
            let Some(watch) = Key::current_user(ancestor).and_then(|key| Self::on(key, false))
            else {
                continue;
            };
            // The key may have appeared before the stand-in was armed.
            return match Key::current_user(&path).and_then(|key| Self::on(key, true)) {
                Some(exact) => Some(exact),
                None => Some(watch),
            };
        }
        None
    }

    fn on(key: Key, exact: bool) -> Option<Self> {
        // SAFETY: an unnamed auto-reset event with default security.
        let event = unsafe { CreateEventW(None, false, false, None) }
            .map_err(|error| log::warn!("cannot create an event: {error}"))
            .ok()?;
        let watch = Self {
            key,
            event: Event(event),
            exact,
        };
        watch.arm().then_some(watch)
    }

    /// Asks for one notification. False when the key is gone.
    fn arm(&self) -> bool {
        // A stand-in only needs to hear of new keys.
        let filter = if self.exact {
            REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET
        } else {
            REG_NOTIFY_CHANGE_NAME
        };
        // SAFETY: the key and event are live, and the registering thread
        // outlives the notification.
        let status =
            unsafe { RegNotifyChangeKeyValue(self.key.0, true, filter, Some(self.event.0), true) };
        status == ERROR_SUCCESS
    }
}

/// Packaged apps are direct subkeys; desktop programs sit under `NonPackaged`.
fn in_use_now(device: &str) -> bool {
    let Some(key) = Key::current_user(&consent_path(device)) else {
        return false;
    };
    // SAFETY: no arguments; both only read the clock.
    let (now, uptime_ms) = unsafe { (GetSystemTimeAsFileTime(), GetTickCount64()) };
    let now = (u64::from(now.dwHighDateTime) << 32) | u64::from(now.dwLowDateTime);
    let boot = boot_time(now, uptime_ms);
    key.any_app_active(boot)
        || Key::open(key.0, w!("NonPackaged")).is_some_and(|apps| apps.any_app_active(boot))
}

// Everything below is free of Windows types.

/// The last boot as a `FILETIME`, which counts 100 ns ticks.
fn boot_time(now: u64, uptime_ms: u64) -> u64 {
    now.saturating_sub(uptime_ms.saturating_mul(10_000))
}

/// A crashed app or a power cut leaves the stop time at zero for good, so a use
/// that began before the last boot is over.
fn in_use(start: u64, stop: u64, boot: u64) -> bool {
    start != 0 && stop == 0 && start >= boot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_use_only_while_started_and_not_stopped() {
        assert!(in_use(200, 0, 100));
        assert!(!in_use(200, 300, 100));
        assert!(!in_use(0, 0, 0));
    }

    #[test]
    fn entries_from_before_the_last_boot_are_stale() {
        assert!(!in_use(99, 0, 100));
        assert!(in_use(100, 0, 100));
    }

    #[test]
    fn boot_time_subtracts_the_uptime() {
        assert_eq!(boot_time(1_000_000, 50), 500_000);
        assert_eq!(boot_time(10, u64::MAX), 0);
    }
}
