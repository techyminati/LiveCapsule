// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Windows 10 1809 and later: a per-pixel-alpha layered window.
//!
//! Frames follow the compositor while something moves, a waitable timer covers
//! timed waits, and an idle island blocks until a message arrives. The pointer
//! is polled only while it rests on visible pixels outside the hit region, or,
//! slowly, while the island has to follow it between monitors.
//!
//! Files are dragged in and out with OLE, see `drag.rs`.

mod drag;
mod fullscreen;
mod logic;
mod screen;
mod surface;
mod window;

use self::fullscreen::{Watcher, WINDOW_CHANGED};
use self::logic::{Input, Tracker};
use self::screen::Screen;
use self::window::{Event, Window};
use ::windows::core::PCWSTR;
use ::windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, WPARAM};
use ::windows::Win32::Graphics::Dwm::DwmFlush;
use ::windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE,
    TIMER_ALL_ACCESS,
};
use ::windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use ::windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use ::windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use ::windows::Win32::UI::WindowsAndMessaging::*;
use capsule_core::{BuildIsland, Display, FileDrag, Flow, Island, NextFrame, PointerEvent, Waker};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const WM_WAKE: u32 = WM_APP + 1;
/// How often the pointer is checked while the window is transparent to input.
const POINTER_POLL: Duration = Duration::from_millis(40);
/// How often to look for what no event reports: the pointer reaching another
/// monitor, and a fullscreen window in the background going away.
const SLOW_POLL: Duration = Duration::from_millis(500);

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
    // Declared before `window`, so OLE is left after the window is destroyed.
    let _ole = drag::Ole::new();
    let window = Window::new()?;
    // Declared after `window`, so it is revoked while the window still exists.
    let _drop_target = drag::DropTarget::register(window.hwnd);
    let timer = Timer::new();
    // Reports when another application comes to the front, which is when
    // another topmost window can cover the island.
    let _hook = Hook::new(
        EVENT_SYSTEM_FOREGROUND,
        on_foreground,
        (0, 0),
        WINEVENT_SKIPOWNPROCESS,
    );
    let target = Arc::new(Target::new(window.hwnd));
    let mut screen = Screen::new(Display::Main, None, false)?;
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
    let mut placement = island.placement();
    let mut watcher = Watcher::default();

    loop {
        if !pump() || shared.close.get() {
            return Ok(());
        }
        if target.pending.swap(false, Ordering::SeqCst) {
            if island.wake(Instant::now()) == Flow::Exit {
                return Ok(());
            }
            shared.region.set(island.hit_region());
            placement = island.placement();
        }
        let inputs = std::mem::take(&mut *shared.inputs.borrow_mut());
        // Set once a drag out has taken the press over, with whatever else
        // was recorded of it.
        let mut lifted = false;
        for input in inputs {
            match input {
                Event::Files(event) => {
                    island.files(event, Instant::now());
                    shared.region.set(island.hit_region());
                }
                Event::Mouse(_) if lifted => {}
                Event::Mouse(input) => {
                    let held = tracker.is_down() && matches!(input, Input::Move { .. });
                    let region = shared.region.get();
                    let mut files = None;
                    tracker.handle(input, region, &mut |event| {
                        deliver(island, event);
                        shared.region.set(island.hit_region());
                        if held {
                            files = island.take_drag();
                        }
                    });
                    if let Some(files) = files {
                        tracker.lift();
                        drag_out(window, screen, island, &files);
                        lifted = true;
                    }
                }
            }
        }
        if shared.relayout.replace(false) || screen.misplaced(window, placement.display) {
            screen.rebuild(window, placement.display);
            raise(window.hwnd);
            watcher.invalidate();
            redraw = true;
        }
        if FOREGROUND_CHANGED.swap(false, Ordering::SeqCst) {
            raise(window.hwnd);
            watcher.invalidate();
        }
        if WINDOW_CHANGED.swap(false, Ordering::SeqCst) {
            watcher.invalidate();
        }
        let watch = placement.watch_fullscreen;
        if let Some(covered) = watcher.update(watch, screen.monitor, screen.area) {
            island.set_covered(covered, Instant::now());
            shared.region.set(island.hit_region());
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
            // A floor under the frame interval, so a moment already in the past
            // cannot turn into a busy loop.
            not_before = now + screen.frame.mul_f32(0.75);
            if island.next_frame(Instant::now()) == NextFrame::Now {
                // SAFETY: blocks until the compositor's next pass.
                if unsafe { DwmFlush() }.is_err() {
                    not_before = now + screen.frame;
                }
            }
        }
        sync_pointer(screen, window, &mut tracker, island);

        if target.pending.load(Ordering::SeqCst)
            || !shared.inputs.borrow().is_empty()
            || shared.relayout.get()
            || FOREGROUND_CHANGED.load(Ordering::SeqCst)
            || WINDOW_CHANGED.load(Ordering::SeqCst)
        {
            continue;
        }
        let now = Instant::now();
        let mut deadline = match island.next_frame(now) {
            NextFrame::Now => Some(not_before),
            NextFrame::At(at) => Some(at.max(not_before)),
            NextFrame::Idle => None,
        };
        let following = placement.display == Display::Pointer && screen::has_several_monitors();
        let poll = if shared.passes_through() {
            Some(POINTER_POLL)
        } else {
            (following || watcher.needs_poll()).then_some(SLOW_POLL)
        };
        if let Some(poll) = poll {
            let poll = now + poll;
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
    if fullscreen::exclusive_fullscreen() {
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

/// Catches what mouse messages cannot report: the shape moving under a still
/// pointer, and the pointer moving while input passes through.
fn sync_pointer(screen: &Screen, window: &Window, tracker: &mut Tracker, island: &mut dyn Island) {
    let shared = &*window.shared;
    let Some(cursor) = screen::cursor() else {
        shared.set_pass_through(window.hwnd, false);
        return;
    };
    let (pixel, point) = locate(screen, cursor);
    tracker.resync(point, shared.region.get(), &mut |event| {
        deliver(island, event);
        shared.region.set(island.hit_region());
    });
    pass_through(screen, window, pixel, point);
}

/// The pointer in the window's physical and logical pixels.
fn locate(screen: &Screen, cursor: POINT) -> ((i32, i32), (f32, f32)) {
    let pixel = (cursor.x - screen.position.0, cursor.y - screen.position.1);
    (pixel, logic::to_logical(pixel, screen.scale))
}

fn pass_through(screen: &Screen, window: &Window, pixel: (i32, i32), point: (f32, f32)) {
    let shared = &*window.shared;
    let alpha = logic::alpha_at(screen.surface.pixels(), screen.surface.size(), pixel);
    let through =
        !shared.pressed.get() && logic::wants_pass_through(shared.region.get(), point, alpha);
    shared.set_pass_through(window.hwnd, through);
}

/// Hands the press over to the system's drag loop, which returns once the files
/// are dropped or the drag is given up.
fn drag_out(window: &Window, screen: &mut Screen, island: &mut dyn Island, files: &[PathBuf]) {
    let shared = &*window.shared;
    // Cleared first: releasing sends WM_CAPTURECHANGED synchronously. When the
    // button is up already there is nothing to drag, and starting a loop would
    // drop the files wherever the pointer happens to be.
    let taken = shared.pressed.replace(false) && {
        // SAFETY: releases the capture taken on button down.
        let _ = unsafe { ReleaseCapture() };
        shared.dragging_out.set(true);
        let frame = screen.frame;
        // Keeps the island moving. It also keeps input passing through the
        // right places, so that our own files cannot fall through the island.
        let mut tick = || {
            let now = Instant::now();
            let due = match island.next_frame(now) {
                NextFrame::Now => true,
                NextFrame::At(at) => now >= at,
                NextFrame::Idle => false,
            };
            if due {
                screen.draw(window, island, now);
                shared.region.set(island.hit_region());
            }
            if let Some(cursor) = screen::cursor() {
                let (pixel, point) = locate(screen, cursor);
                pass_through(screen, window, pixel, point);
            }
        };
        let taken = shared.while_ticking(window.hwnd, frame, &mut tick, || {
            drag::offer(window.hwnd, files)
        });
        shared.dragging_out.set(false);
        taken
    };
    island.files(FileDrag::Ended { taken }, Instant::now());
    shared.region.set(island.hit_region());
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

/// An event hook for one kind of event, removed on drop.
struct Hook(HWINEVENTHOOK);

impl Hook {
    /// A zero `process` or `thread` means all of them.
    fn new(
        event: u32,
        callback: unsafe extern "system" fn(HWINEVENTHOOK, u32, HWND, i32, i32, u32, u32),
        (process, thread): (u32, u32),
        flags: u32,
    ) -> Self {
        // SAFETY: an out-of-context hook calls back on this thread while it
        // retrieves messages, and the callback is 'static.
        Self(unsafe {
            SetWinEventHook(
                event,
                event,
                None,
                Some(callback),
                process,
                thread,
                WINEVENT_OUTOFCONTEXT | flags,
            )
        })
    }
}

impl Drop for Hook {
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
