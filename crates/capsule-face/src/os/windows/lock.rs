// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The session's lock state and power events, and the unlock itself.

use super::{pcwstr, pipe, setup, wide};
use crate::lock::{Lock, LockEvent, Readiness};
use crate::vault::Secret;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    RegisterPowerSettingNotification, RegisterSuspendResumeNotification, POWERBROADCAST_SETTING,
};
use windows::Win32::System::RemoteDesktop::{
    WTSFreeMemory, WTSQuerySessionInformationW, WTSRegisterSessionNotification, WTSSessionInfoEx,
    NOTIFY_FOR_THIS_SESSION, WTSINFOEXW, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK,
};
use windows::Win32::System::SystemServices::GUID_SESSION_DISPLAY_STATUS;
use windows::Win32::UI::WindowsAndMessaging::*;

/// How long Windows may take to sign in with what it was given.
const SIGN_IN: Duration = Duration::from_secs(10);

/// Set after a password that did not unlock: there is no second try until the
/// screen is locked anew, so that a stale password cannot lock the account.
static REFUSED: AtomicBool = AtomicBool::new(false);

struct System;

pub fn system() -> Arc<dyn Lock> {
    Arc::new(System)
}

struct Watcher {
    events: Sender<LockEvent>,
    display_off: Cell<bool>,
    saver: Cell<bool>,
}

impl Watcher {
    fn send(&self, event: LockEvent) {
        if self.events.send(event).is_err() {
            // SAFETY: ends this thread's message loop; nobody listens any more.
            unsafe { PostQuitMessage(0) };
        }
    }

    fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) {
        match message {
            WM_WTSSESSION_CHANGE => match wparam.0 as u32 {
                WTS_SESSION_LOCK => {
                    REFUSED.store(false, Ordering::SeqCst);
                    self.send(LockEvent::Locked);
                }
                WTS_SESSION_UNLOCK => {
                    REFUSED.store(false, Ordering::SeqCst);
                    self.send(LockEvent::Unlocked);
                }
                _ => {}
            },
            WM_POWERBROADCAST => match wparam.0 as u32 {
                PBT_APMSUSPEND => self.send(LockEvent::Sleeping),
                PBT_APMRESUMEAUTOMATIC => self.send(LockEvent::Woke),
                PBT_POWERSETTINGCHANGE => {
                    // SAFETY: for this event `lparam` points to the setting,
                    // whose data for the display is one 32-bit state.
                    let state = unsafe {
                        let setting = &*(lparam.0 as *const POWERBROADCAST_SETTING);
                        (setting.PowerSetting == GUID_SESSION_DISPLAY_STATUS
                            && setting.DataLength >= 4)
                            .then(|| setting.Data.as_ptr().cast::<u32>().read_unaligned())
                    };
                    // Registering reports the current state, which is no wake.
                    match state {
                        Some(0) => self.display_off.set(true),
                        Some(1) if self.display_off.replace(false) => self.send(LockEvent::Woke),
                        _ => {}
                    }
                }
                _ => {}
            },
            // Nothing announces the end of a screen saver.
            WM_TIMER => {
                let mut running = BOOL(0);
                // SAFETY: the call writes one BOOL.
                let asked = unsafe {
                    SystemParametersInfoW(
                        SPI_GETSCREENSAVERRUNNING,
                        0,
                        Some((&raw mut running).cast()),
                        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                    )
                };
                if asked.is_ok() && self.saver.replace(running.as_bool()) && !running.as_bool() {
                    self.send(LockEvent::Woke);
                }
            }
            _ => {}
        }
    }
}

extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the value is zero or the watcher that `watch` keeps alive for as
    // long as the window exists. Nothing below can panic.
    unsafe {
        let watcher = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Watcher;
        if let Some(watcher) = watcher.as_ref() {
            watcher.handle(message, wparam, lparam);
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

/// Runs until nobody listens. The window is never shown, and is not a
/// message-only one, which would miss the power broadcasts.
fn watch_on_this_thread(watcher: &Watcher) -> windows::core::Result<()> {
    let class_name = wide("LiveCapsule.FaceLock");
    // SAFETY: the class, the window, and the registrations all live on this
    // thread, and the watcher outlives the message loop.
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: pcwstr(&class_name),
            ..Default::default()
        };
        // Fails when an earlier watch registered it, which is as good.
        RegisterClassExW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            pcwstr(&class_name),
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, std::ptr::from_ref(watcher) as isize);
        // The service behind this may not be up yet right after sign-in.
        let mut tries = 0;
        while let Err(error) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
            tries += 1;
            if tries == 30 {
                return Err(error);
            }
            thread::sleep(Duration::from_secs(1));
        }
        let window = HANDLE(hwnd.0);
        RegisterSuspendResumeNotification(window, DEVICE_NOTIFY_WINDOW_HANDLE)?;
        RegisterPowerSettingNotification(
            window,
            &GUID_SESSION_DISPLAY_STATUS,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )?;
        SetTimer(Some(hwnd), 1, 1000, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        DestroyWindow(hwnd)?;
    }
    Ok(())
}

/// Straight from Terminal Services. Windows 7 had the two values the other way
/// round, which is below what is supported.
fn session_is_locked() -> bool {
    let mut buffer = PWSTR::null();
    let mut length = 0;
    // SAFETY: the buffer is allocated for us, checked for size before it is
    // read, and freed here.
    unsafe {
        if WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut length,
        )
        .is_err()
        {
            return false;
        }
        let mut locked = false;
        if !buffer.is_null() && length as usize >= size_of::<WTSINFOEXW>() {
            let info = &*buffer.0.cast::<WTSINFOEXW>();
            locked = info.Level == 1
                && info.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32;
        }
        WTSFreeMemory(buffer.0.cast());
        locked
    }
}

impl Lock for System {
    fn watch(&self, events: Sender<LockEvent>) {
        let spawned = thread::Builder::new()
            .name("capsule-lock".into())
            .spawn(move || {
                let watcher = Watcher {
                    events,
                    display_off: Cell::new(false),
                    saver: Cell::new(false),
                };
                if let Err(error) = watch_on_this_thread(&watcher) {
                    log::warn!("cannot watch the lock screen: {error}");
                }
            });
        if let Err(error) = spawned {
            log::warn!("cannot watch the lock screen: {error}");
        }
    }

    /// No program sees keys on the secure desktop.
    fn watch_space(&self, _on: bool) {}

    fn is_locked(&self) -> bool {
        session_is_locked()
    }

    fn needs_password(&self) -> bool {
        true
    }

    fn readiness(&self) -> Readiness {
        setup::readiness()
    }

    fn set_up(&self) -> Result<(), String> {
        setup::set_up()
    }

    fn tear_down(&self) -> Result<(), String> {
        setup::tear_down()
    }

    fn unlock(&self, password: Option<&Secret>) -> Result<(), String> {
        let password = password.ok_or("Windows needs the password")?;
        if !session_is_locked() {
            return Err("the screen is not locked".into());
        }
        if setup::readiness() != Readiness::Ready {
            return Err("the lock screen part is not set up".into());
        }
        if REFUSED.load(Ordering::SeqCst) {
            return Err("Windows did not accept the password; unlock by hand".into());
        }
        pipe::send(password, &session_is_locked)?;
        let deadline = Instant::now() + SIGN_IN;
        while session_is_locked() {
            if Instant::now() >= deadline {
                REFUSED.store(true, Ordering::SeqCst);
                return Err("Windows did not accept the password".into());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
}
