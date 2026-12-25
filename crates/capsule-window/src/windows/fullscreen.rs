// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Watches for another application's fullscreen window on the island's monitor.

use super::logic::{self, Candidate, Edges, Verdict};
use super::Hook;
use ::windows::Win32::Foundation::{HWND, RECT};
use ::windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWINDOWATTRIBUTE,
};
use ::windows::Win32::Graphics::Gdi::{MonitorFromWindow, HMONITOR, MONITOR_DEFAULTTONULL};
use ::windows::Win32::System::Threading::GetCurrentProcessId;
use ::windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use ::windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use ::windows::Win32::UI::WindowsAndMessaging::*;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

/// Set by the hooks below, which have no user data pointer.
pub static WINDOW_CHANGED: AtomicBool = AtomicBool::new(false);
/// The window whose moves matter: the foreground one.
static FOLLOWED: AtomicIsize = AtomicIsize::new(0);

#[derive(Default)]
pub struct Watcher {
    /// Present while watching.
    restore: Option<Hook>,
    /// Limited to the foreground window's thread, because location changes
    /// across the whole system arrive with every pointer movement.
    location: Option<((u32, u32), Hook)>,
    covering: Option<isize>,
    /// The covering window is not in front, so its events are not seen.
    background: bool,
    stale: bool,
    told: bool,
}

impl Watcher {
    /// Something happened that can change the answer.
    pub fn invalidate(&mut self) {
        self.stale = true;
    }

    /// Whether to look again shortly without waiting for an event.
    pub fn needs_poll(&self) -> bool {
        self.background
    }

    /// Starts or stops watching and looks if needed. Returns the new answer
    /// when it differs from the last one.
    pub fn update(&mut self, watch: bool, monitor: HMONITOR, area: Edges) -> Option<bool> {
        if !watch {
            self.stop();
        } else {
            if self.restore.is_none() {
                self.restore = Some(Hook::new(EVENT_SYSTEM_MINIMIZEEND, on_change, (0, 0), 0));
                self.stale = true;
            }
            if std::mem::take(&mut self.stale) || self.background {
                self.look(monitor, area);
            }
        }
        let covered = self.covering.is_some();
        (std::mem::replace(&mut self.told, covered) != covered).then_some(covered)
    }

    fn stop(&mut self) {
        self.restore = None;
        self.location = None;
        self.covering = None;
        self.background = false;
        FOLLOWED.store(0, Ordering::SeqCst);
    }

    fn look(&mut self, monitor: HMONITOR, area: Edges) {
        // SAFETY: a query without arguments.
        let foreground = unsafe { GetForegroundWindow() };
        let foreground = (!foreground.is_invalid()).then_some(foreground);
        self.follow(foreground);
        let foreground = foreground.map(|window| {
            let mut candidate = inspect(window, monitor);
            candidate.exclusive = exclusive_fullscreen();
            (window.0 as isize, logic::judge(&candidate, area))
        });
        self.covering = logic::covering_window(foreground, self.covering, |window| {
            recheck(window, monitor, area)
        });
        self.background = self
            .covering
            .is_some_and(|covering| foreground.is_none_or(|(front, _)| front != covering));
    }

    fn follow(&mut self, window: Option<HWND>) {
        FOLLOWED.store(window.map_or(0, |w| w.0 as isize), Ordering::SeqCst);
        let owner = window.map(owner).filter(|&(_, thread)| thread != 0);
        if self.location.as_ref().map(|(owner, _)| *owner) == owner {
            return;
        }
        self.location = owner.map(|owner| {
            let hook = Hook::new(EVENT_OBJECT_LOCATIONCHANGE, on_change, owner, 0);
            (owner, hook)
        });
    }
}

fn recheck(window: isize, monitor: HMONITOR, area: Edges) -> Verdict {
    let window = HWND(window as *mut core::ffi::c_void);
    // A destroyed window reports itself as invisible.
    logic::judge(&inspect(window, monitor), area)
}

/// The process and thread that own a window, zero if it is gone.
fn owner(window: HWND) -> (u32, u32) {
    let mut process = 0;
    // SAFETY: `process` outlives the call, which accepts any handle value.
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    (process, thread)
}

/// Reads what [`logic::judge`] needs. Every call accepts a stale handle.
fn inspect(window: HWND, monitor: HMONITOR) -> Candidate {
    let mut class = [0_u16; 64];
    let cloaked: Option<u32> = attribute(window, DWMWA_CLOAKED);
    let bounds = attribute::<RECT>(window, DWMWA_EXTENDED_FRAME_BOUNDS).or_else(|| {
        let mut rect = RECT::default();
        // SAFETY: `rect` outlives the call.
        unsafe { GetWindowRect(window, &mut rect) }.ok()?;
        Some(rect)
    });
    let bounds = bounds.map_or_else(Edges::default, |r| Edges {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    });
    // SAFETY: queries about a window, with a buffer that outlives the call.
    unsafe {
        let length = GetClassNameW(window, &mut class).clamp(0, class.len() as i32) as usize;
        Candidate {
            class: String::from_utf16_lossy(&class[..length]),
            own_process: owner(window).0 == GetCurrentProcessId(),
            visible: IsWindowVisible(window).as_bool(),
            cloaked: cloaked.is_some_and(|c| c != 0),
            minimized: IsIconic(window).as_bool(),
            maximized: IsZoomed(window).as_bool(),
            style: GetWindowLongPtrW(window, GWL_STYLE) as u32,
            bounds,
            on_monitor: MonitorFromWindow(window, MONITOR_DEFAULTTONULL) == monitor,
            exclusive: false,
        }
    }
}

/// `T` must be the plain data type that the attribute is documented to return.
fn attribute<T: Default>(window: HWND, attribute: DWMWINDOWATTRIBUTE) -> Option<T> {
    let mut value = T::default();
    // SAFETY: the size passed is that of `value`, which outlives the call.
    unsafe {
        DwmGetWindowAttribute(
            window,
            attribute,
            (&raw mut value).cast(),
            size_of::<T>() as u32,
        )
    }
    .ok()?;
    Some(value)
}

pub fn exclusive_fullscreen() -> bool {
    // SAFETY: a query without arguments.
    let state = unsafe { SHQueryUserNotificationState() };
    state.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

unsafe extern "system" fn on_change(
    _hook: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    // Carets, cursors, and child controls move far more often than windows.
    if event == EVENT_OBJECT_LOCATIONCHANGE
        && (object != OBJID_WINDOW.0
            || child != CHILDID_SELF as i32
            || window.0 as isize != FOLLOWED.load(Ordering::SeqCst))
    {
        return;
    }
    WINDOW_CHANGED.store(true, Ordering::SeqCst);
}
