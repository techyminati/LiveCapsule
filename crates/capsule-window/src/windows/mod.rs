// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Windows 10 1809 and later: a per-pixel-alpha layered window.
//!
//! Frames follow the compositor while something moves, a waitable timer covers
//! timed waits, and an idle island blocks until a message arrives. The pointer
//! is polled only while it rests on visible pixels outside the hit region.

mod logic;
mod surface;
mod window;

use self::logic::Tracker;
use self::surface::Surface;
use self::window::Window;
use ::windows::core::PCWSTR;
use ::windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, WPARAM};
use ::windows::Win32::Graphics::Dwm::DwmFlush;
use ::windows::Win32::Graphics::Gdi::{
    GetDC, GetDeviceCaps, GetMonitorInfoW, MonitorFromPoint, ReleaseDC, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, VREFRESH,
};
use ::windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE,
    TIMER_ALL_ACCESS,
};
use ::windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use ::windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use ::windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use ::windows::Win32::UI::WindowsAndMessaging::*;
use capsule_core::{BuildIsland, Canvas, Flow, Island, NextFrame, PointerEvent, Waker};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const WM_WAKE: u32 = WM_APP + 1;
/// How often the pointer is checked while the window is transparent to input.
const POINTER_POLL: Duration = Duration::from_millis(40);

/// Set by the foreground hook, which has no user data pointer.
static FOREGROUND_CHANGED: AtomicBool = AtomicBool::new(false);

pub fn run(build: BuildIsland) -> Result<(), String> {
    // SAFETY: called before any window exists. It fails only when awareness was
    // already set, for example by a manifest.
    if let Err(e) =
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
    {
        log::debug!("DPI awareness not changed: {e}");
    }
    let window = Window::new()?;
    let timer = Timer::new();
    let _hook = ForegroundHook::new();
    let target = Arc::new(Target::new(window.hwnd));
    let mut screen = Screen::new()?;
    screen.apply(&window);
    // Declared after `window`, so the island and its tray icon are dropped first.
    let _disarm = Disarm(target.clone());
    let mut island = build(waker(target.clone()));
    event_loop(&window, &mut screen, &timer, &target, island.as_mut())
}

fn event_loop(
    window: &Window,
    screen: &mut Screen,
    timer: &Timer,
    target: &Target,
    island: &mut dyn Island,
) -> Result<(), String> {
    let shared = &*window.shared;
    let mut tracker = Tracker::default();
    let mut redraw = true;
    let mut shown = false;
    // Earliest moment of the next frame, in case the compositor does not block.
    let mut not_before = Instant::now();
    shared.region.set(island.hit_region());

    loop {
        if !pump() || shared.close.get() {
            return Ok(());
        }
        if target.pending.swap(false, Ordering::SeqCst) {
            if island.wake(Instant::now()) == Flow::Exit {
                return Ok(());
            }
            shared.region.set(island.hit_region());
        }
        let inputs = std::mem::take(&mut *shared.inputs.borrow_mut());
        for input in inputs {
            let region = shared.region.get();
            tracker.handle(input, region, &mut |event| {
                deliver(island, event);
                shared.region.set(island.hit_region());
            });
        }
        if shared.relayout.replace(false) {
            match Screen::new() {
                Ok(new) => *screen = new,
                Err(e) => log::warn!("keeping the old layout: {e}"),
            }
            screen.apply(window);
            raise(window.hwnd);
            redraw = true;
        }
        if FOREGROUND_CHANGED.swap(false, Ordering::SeqCst) {
            raise(window.hwnd);
        }

        let now = Instant::now();
        let due = now >= not_before
            && match island.next_frame(now) {
                NextFrame::Now => true,
                NextFrame::At(at) => now >= at,
                NextFrame::Idle => false,
            };
        if due || redraw {
            redraw = false;
            screen.draw(window, island, now);
            if !shown {
                shown = true;
                // SAFETY: shows our own window without activating it.
                let _ = unsafe { ShowWindow(window.hwnd, SW_SHOWNOACTIVATE) };
            }
            shared.region.set(island.hit_region());
            not_before = now;
            if island.next_frame(Instant::now()) == NextFrame::Now {
                // SAFETY: blocks until the compositor's next pass.
                let synced = unsafe { DwmFlush() }.is_ok();
                // A flush can return early (display off, remote session), so
                // keep a floor under the frame interval either way.
                not_before += if synced {
                    screen.frame.mul_f32(0.75)
                } else {
                    screen.frame
                };
            }
        }
        screen.sync_pointer(window, &mut tracker, island);

        if target.pending.load(Ordering::SeqCst)
            || !shared.inputs.borrow().is_empty()
            || shared.relayout.get()
        {
            continue;
        }
        let now = Instant::now();
        let mut deadline = match island.next_frame(now) {
            NextFrame::Now => Some(not_before),
            NextFrame::At(at) => Some(at.max(not_before)),
            NextFrame::Idle => None,
        };
        if shared.passes_through() {
            let poll = now + POINTER_POLL;
            deadline = Some(deadline.map_or(poll, |d| d.min(poll)));
        }
        timer.wait(deadline.map(|d| d.saturating_duration_since(now)));
    }
}

fn deliver(island: &mut dyn Island, event: PointerEvent) {
    island.pointer(event, Instant::now());
}

/// Dispatches every queued message, including those for other windows on this
/// thread such as the tray icon's. Returns false on `WM_QUIT`.
fn pump() -> bool {
    let mut message = MSG::default();
    // SAFETY: `message` outlives the calls.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            if message.message == WM_QUIT {
                return false;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    true
}

/// Puts the window back above other topmost windows.
fn raise(hwnd: HWND) {
    // SAFETY: a query without arguments.
    let state = unsafe { SHQueryUserNotificationState() };
    if state.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN) {
        return;
    }
    // SAFETY: reorders our own window without moving or activating it.
    if let Err(e) = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    } {
        log::debug!("could not raise the window: {e}");
    }
}

/// Everything that depends on the primary monitor.
struct Screen {
    surface: Surface,
    position: (i32, i32),
    scale: f32,
    /// Duration of one display refresh.
    frame: Duration,
}

impl Screen {
    fn new() -> Result<Self, String> {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dpi, mut dpi_y) = (96, 96);
        // SAFETY: the primary monitor contains the origin, and every pointer
        // refers to a local.
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return Err("GetMonitorInfoW failed".into());
            }
            if let Err(e) = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) {
                log::debug!("assuming 96 DPI: {e}");
            }
        }
        let scale = dpi.max(48) as f32 / 96.0;
        let (width, height) = logic::window_size(scale);
        let area = info.rcMonitor;
        Ok(Self {
            surface: Surface::new(width, height)?,
            position: (logic::centered_left(area.left, area.right, width), area.top),
            scale,
            frame: Duration::from_secs(1) / refresh_rate(),
        })
    }

    fn apply(&self, window: &Window) {
        window.shared.origin.set(self.position);
        window.shared.scale.set(self.scale);
    }

    fn draw(&mut self, window: &Window, island: &mut dyn Island, now: Instant) {
        let (width, height) = self.surface.size();
        let scale = self.scale;
        let pixels = self.surface.pixels_mut();
        island.draw(
            &mut Canvas {
                width: width as u32,
                height: height as u32,
                scale,
                pixels,
            },
            now,
        );
        logic::swap_red_blue(self.surface.pixels_mut());
        if let Err(e) = self.surface.present(window.hwnd, self.position) {
            // Expected while the secure desktop is up.
            log::debug!("UpdateLayeredWindow: {e}");
        }
    }

    /// Catches what mouse messages cannot report: the shape moving under a
    /// still pointer, and the pointer moving while input passes through.
    fn sync_pointer(&self, window: &Window, tracker: &mut Tracker, island: &mut dyn Island) {
        let shared = &*window.shared;
        let mut cursor = POINT::default();
        // SAFETY: `cursor` outlives the call. It fails on the secure desktop.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            shared.set_pass_through(window.hwnd, false);
            return;
        }
        let pixel = (cursor.x - self.position.0, cursor.y - self.position.1);
        let point = logic::to_logical(pixel, self.scale);
        tracker.resync(point, shared.region.get(), &mut |event| {
            deliver(island, event);
            shared.region.set(island.hit_region());
        });
        let alpha = logic::alpha_at(self.surface.pixels(), self.surface.size(), pixel);
        let through =
            !shared.pressed.get() && logic::wants_pass_through(shared.region.get(), point, alpha);
        shared.set_pass_through(window.hwnd, through);
    }
}

fn refresh_rate() -> u32 {
    // SAFETY: borrows the screen DC and returns it.
    let hz = unsafe {
        let dc = GetDC(None);
        let hz = GetDeviceCaps(Some(dc), VREFRESH);
        ReleaseDC(None, dc);
        hz
    };
    // 0 and 1 mean "hardware default".
    u32::try_from(hz).ok().filter(|&hz| hz > 1).unwrap_or(60)
}

/// What the waker shares with the window thread.
struct Target {
    /// Zero once the window is going away. A lock, so that no thread can post
    /// to a handle that has been destroyed and reused.
    hwnd: Mutex<isize>,
    pending: AtomicBool,
}

impl Target {
    fn new(hwnd: HWND) -> Self {
        Self {
            hwnd: Mutex::new(hwnd.0 as isize),
            pending: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, isize> {
        self.hwnd.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn waker(target: Arc<Target>) -> Waker {
    Arc::new(move || {
        // The loop reads the flag itself, so a message swallowed by a modal
        // loop (the tray menu) loses nothing.
        if target.pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let hwnd = target.lock();
        if *hwnd == 0 {
            return;
        }
        let hwnd = HWND(*hwnd as *mut core::ffi::c_void);
        // SAFETY: posting is thread safe and the lock keeps the window alive.
        if unsafe { PostMessageW(Some(hwnd), WM_WAKE, WPARAM(0), LPARAM(0)) }.is_err() {
            target.pending.store(false, Ordering::SeqCst);
        }
    })
}

struct Disarm(Arc<Target>);

impl Drop for Disarm {
    fn drop(&mut self) {
        *self.0.lock() = 0;
    }
}

/// A high-resolution waitable timer, so frame waits are not rounded to the
/// 15.6 ms system tick.
struct Timer(Option<HANDLE>);

impl Timer {
    fn new() -> Self {
        // SAFETY: an unnamed timer with default security.
        let handle = unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        };
        if let Err(e) = &handle {
            log::warn!("no high-resolution timer: {e}");
        }
        Self(handle.ok())
    }

    /// Blocks until a message arrives or `timeout` passes. `None` waits for a
    /// message only.
    fn wait(&self, timeout: Option<Duration>) {
        if timeout.is_some_and(|t| t.is_zero()) {
            return;
        }
        let armed = self.0.zip(timeout).filter(|&(timer, timeout)| {
            let due = logic::timer_due(timeout);
            // SAFETY: `timer` is live and `due` outlives the call.
            unsafe { SetWaitableTimer(timer, &due, 0, None, None, false) }.is_ok()
        });
        let handles = armed.map(|(timer, _)| [timer]);
        let millis = match (armed, timeout) {
            (None, Some(t)) => u32::try_from(t.as_millis())
                .unwrap_or(INFINITE - 1)
                .clamp(1, INFINITE - 1),
            _ => INFINITE,
        };
        // SAFETY: the handle array outlives the call.
        unsafe {
            MsgWaitForMultipleObjectsEx(
                handles.as_ref().map(|h| h.as_slice()),
                millis,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        if let Some(handle) = self.0 {
            // SAFETY: the handle came from `CreateWaitableTimerExW`.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

/// Reports when another application comes to the front, which is when another
/// topmost window can cover the island.
struct ForegroundHook(HWINEVENTHOOK);

impl ForegroundHook {
    fn new() -> Self {
        // SAFETY: an out-of-context hook calls back on this thread while it
        // retrieves messages.
        Self(unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        })
    }
}

impl Drop for ForegroundHook {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: unhooks what `new` installed, on the same thread.
            let _ = unsafe { UnhookWinEvent(self.0) };
        }
    }
}

unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    FOREGROUND_CHANGED.store(true, Ordering::SeqCst);
}
