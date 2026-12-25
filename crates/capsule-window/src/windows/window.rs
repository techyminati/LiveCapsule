// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The native window. Its procedure only records what happened; the event loop
//! talks to the island, so nothing re-enters it and no panic can cross Win32.
//! The one exception is a drag out, which blocks the event loop: see
//! [`Shared::while_ticking`].

use super::logic::{self, Input};
use ::windows::core::{w, PCWSTR};
use ::windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use ::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use ::windows::Win32::UI::Controls::WM_MOUSELEAVE;
use ::windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use ::windows::Win32::UI::WindowsAndMessaging::*;
use capsule_core::{FileDrag, Rect};
use std::cell::{Cell, RefCell};
use std::time::Duration;

const CLASS: PCWSTR = w!("LiveCapsule.Island");
const DRAG_TIMER: usize = 1;

/// Something for the event loop to tell the island, in the order it happened.
pub enum Event {
    Mouse(Input),
    Files(FileDrag),
}

/// State shared between the window procedure and the event loop, which run on
/// the same thread.
#[derive(Default)]
pub struct Shared {
    /// Window position in virtual screen pixels.
    pub origin: Cell<(i32, i32)>,
    pub scale: Cell<f32>,
    pub region: Cell<Rect>,
    pub inputs: RefCell<Vec<Event>>,
    pub pressed: Cell<bool>,
    /// Where accepted files from another app were last reported.
    pub file_over: Cell<Option<(f32, f32)>>,
    /// The system's drag loop is offering our own files.
    pub dragging_out: Cell<bool>,
    /// The display, DPI, or settings changed, or the machine resumed.
    pub relayout: Cell<bool>,
    pub close: Cell<bool>,
    tracking: Cell<bool>,
    pass_through: Cell<bool>,
    tick: Cell<Option<*mut (dyn FnMut() + 'static)>>,
}

impl Shared {
    pub fn push(&self, event: Event) {
        if let Ok(mut inputs) = self.inputs.try_borrow_mut() {
            inputs.push(event);
        }
    }

    /// Whether a press or a drag ties the window to its monitor.
    pub fn holding(&self) -> bool {
        self.pressed.get() || self.file_over.get().is_some() || self.dragging_out.get()
    }

    /// Runs `body`, which blocks in a modal loop of the system's, and calls
    /// `tick` from the window procedure every `interval` until it returns.
    pub fn while_ticking<R>(
        &self,
        hwnd: HWND,
        interval: Duration,
        tick: &mut dyn FnMut(),
        body: impl FnOnce() -> R,
    ) -> R {
        let tick: *mut (dyn FnMut() + '_) = tick;
        // SAFETY: only the lifetime changes. The pointer is cleared below,
        // before the borrow it came from ends.
        let tick: *mut (dyn FnMut() + 'static) = unsafe { std::mem::transmute(tick) };
        self.tick.set(Some(tick));
        let millis = u32::try_from(interval.as_millis()).unwrap_or(16).max(1);
        // SAFETY: a timer on our own live window.
        if unsafe { SetTimer(Some(hwnd), DRAG_TIMER, millis, None) } == 0 {
            log::debug!("the island stands still during this drag");
        }
        let result = body();
        // SAFETY: as above.
        let _ = unsafe { KillTimer(Some(hwnd), DRAG_TIMER) };
        self.tick.set(None);
        result
    }

    pub fn passes_through(&self) -> bool {
        self.pass_through.get()
    }

    /// Makes the whole window invisible to input, or undoes that.
    pub fn set_pass_through(&self, hwnd: HWND, on: bool) {
        if self.pass_through.replace(on) == on {
            return;
        }
        // SAFETY: `hwnd` is the live window that owns this state.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let bit = WS_EX_TRANSPARENT.0 as isize;
            let style = if on { style | bit } else { style & !bit };
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
        }
    }
}

/// The window and its class, destroyed on drop.
pub struct Window {
    pub hwnd: HWND,
    pub shared: Box<Shared>,
    instance: HINSTANCE,
}

impl Window {
    pub fn new() -> Result<Self, String> {
        // SAFETY: asks for the handle of this executable.
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("GetModuleHandleW: {e}"))?
            .into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            // SAFETY: loads a system cursor, which needs no module.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        // SAFETY: `class` is fully initialized and its procedure is 'static.
        if unsafe { RegisterClassExW(&class) } == 0 {
            return Err("RegisterClassExW failed".into());
        }
        // SAFETY: the class was registered above.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS,
                w!("LiveCapsule"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW: {e}"))?;
        let shared = Box::<Shared>::default();
        shared.scale.set(1.0);
        // SAFETY: the box has a stable address and `drop` clears the pointer
        // before freeing it.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, &*shared as *const Shared as isize) };
        Ok(Self {
            hwnd,
            shared,
            instance,
        })
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window and class belong to this value and this thread.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            let _ = UnregisterClassW(CLASS, Some(self.instance));
        }
    }
}

/// The state of `hwnd`, if it is our window and still alive.
///
/// # Safety
///
/// `hwnd` must belong to this module's class, and the reference must not be
/// kept beyond the current message or callback.
pub unsafe fn shared_of<'a>(hwnd: HWND) -> Option<&'a Shared> {
    // SAFETY: the pointer is null or points at the `Shared` that outlives it.
    unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared).as_ref() }
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: this is the procedure of our class, and the reference ends with it.
    let shared = unsafe { shared_of(hwnd) };
    if let Some(shared) = shared {
        if let Some(result) = handle(shared, hwnd, message, wparam, lparam) {
            return result;
        }
    }
    // SAFETY: forwards the arguments Windows gave us.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn handle(
    shared: &Shared,
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    let client = || logic::to_logical(logic::point_from_lparam(lparam.0), shared.scale.get());
    match message {
        WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
        WM_NCHITTEST => {
            // Unlike the other mouse messages, this one is in screen pixels.
            let (x, y) = logic::point_from_lparam(lparam.0);
            let (left, top) = shared.origin.get();
            let (x, y) = logic::to_logical((x - left, y - top), shared.scale.get());
            if shared.pressed.get() || shared.region.get().contains(x, y) {
                return Some(LRESULT(HTCLIENT as isize));
            }
            // HTTRANSPARENT alone only reaches windows of this thread.
            shared.set_pass_through(hwnd, true);
            return Some(LRESULT(HTTRANSPARENT as isize));
        }
        WM_MOUSEMOVE => {
            if !shared.tracking.get() {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `track` is initialized and outlives the call.
                shared
                    .tracking
                    .set(unsafe { TrackMouseEvent(&mut track) }.is_ok());
            }
            let (x, y) = client();
            shared.push(Event::Mouse(Input::Move { x, y }));
        }
        WM_MOUSELEAVE => {
            shared.tracking.set(false);
            shared.push(Event::Mouse(Input::Leave));
        }
        WM_LBUTTONDOWN => {
            let (x, y) = client();
            if shared.region.get().contains(x, y) {
                // SAFETY: captures the mouse for our own window.
                unsafe { SetCapture(hwnd) };
                // Set afterwards: taking capture can send WM_CAPTURECHANGED.
                shared.pressed.set(true);
                shared.push(Event::Mouse(Input::Down { x, y }));
            }
        }
        WM_LBUTTONUP => {
            // Cleared first: releasing sends WM_CAPTURECHANGED synchronously.
            if shared.pressed.replace(false) {
                let (x, y) = client();
                shared.push(Event::Mouse(Input::Up { x, y }));
                // SAFETY: releases the capture taken on button down.
                let _ = unsafe { ReleaseCapture() };
            }
        }
        WM_CAPTURECHANGED => {
            if shared.pressed.replace(false) {
                shared.push(Event::Mouse(Input::CaptureLost));
            }
        }
        WM_TIMER if wparam.0 == DRAG_TIMER => {
            // Taken while it runs, so it cannot be entered twice.
            if let Some(tick) = shared.tick.take() {
                // SAFETY: `while_ticking` is still on the stack, so the closure
                // is alive, and nothing else is using it.
                unsafe { (*tick)() };
                shared.tick.set(Some(tick));
            }
            return Some(LRESULT(0));
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => shared.relayout.set(true),
        WM_DPICHANGED => {
            // Size and position follow the chosen monitor, not the suggested
            // rectangle.
            shared.relayout.set(true);
            return Some(LRESULT(0));
        }
        WM_POWERBROADCAST => {
            let event = wparam.0 as u32;
            if event == PBT_APMRESUMEAUTOMATIC || event == PBT_APMRESUMESUSPEND {
                shared.relayout.set(true);
            }
        }
        WM_CLOSE => {
            shared.close.set(true);
            return Some(LRESULT(0));
        }
        _ => {}
    }
    None
}
