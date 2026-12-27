// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The space bar on the lock screen, where secure input hides the keyboard
//! from every event tap. Listens only while it is wanted, the screen is
//! locked, and the permission is already given. All of it runs on the main
//! thread.
//!
//! Newer systems deliver no HID values while locked. What still moves there
//! is the time since the last key press, which does not say which key, so a
//! press after a quiet keyboard stands in for the space bar. Which key it was
//! is neither learned nor kept: HID's values are only compared with the space
//! bar's, and the counter has no key at all.

use super::{input_monitoring, lock};
use crate::lock::LockEvent;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
use objc2_foundation::{
    ns_string, NSMutableDictionary, NSNumber, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer,
};
use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const POLL: f64 = 0.05;
/// Only a press after this much quiet counts, so that typing the password by
/// hand does not start a scan with every key.
const QUIET: f64 = 1.0;
/// How long HID has to report the same press.
const CONFIRM: Duration = Duration::from_millis(150);
const HID_RECENT: Duration = Duration::from_millis(500);

const KEYBOARD_PAGE: u32 = 0x07;
const SPACE: u32 = 0x2C;

type Callback = unsafe extern "C" fn(*mut c_void, i32, *mut c_void, *mut c_void);

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDManagerCreate(allocator: *const c_void, options: u32) -> *mut c_void;
    fn IOHIDManagerSetDeviceMatching(manager: *mut c_void, matching: *const c_void);
    fn IOHIDManagerSetInputValueMatching(manager: *mut c_void, matching: *const c_void);
    fn IOHIDManagerRegisterInputValueCallback(
        manager: *mut c_void,
        callback: Option<Callback>,
        context: *mut c_void,
    );
    fn IOHIDManagerScheduleWithRunLoop(
        manager: *mut c_void,
        run_loop: *const c_void,
        mode: *const NSString,
    );
    fn IOHIDManagerUnscheduleFromRunLoop(
        manager: *mut c_void,
        run_loop: *const c_void,
        mode: *const NSString,
    );
    fn IOHIDManagerOpen(manager: *mut c_void, options: u32) -> i32;
    fn IOHIDManagerClose(manager: *mut c_void, options: u32) -> i32;
    fn IOHIDValueGetElement(value: *mut c_void) -> *mut c_void;
    fn IOHIDValueGetIntegerValue(value: *mut c_void) -> isize;
    fn IOHIDElementGetUsagePage(element: *mut c_void) -> u32;
    fn IOHIDElementGetUsage(element: *mut c_void) -> u32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRunLoopGetMain() -> *const c_void;
    fn CFRelease(object: *const c_void);
}

struct Listening {
    /// `None` when HID cannot be opened.
    manager: Option<NonNull<c_void>>,
    timer: Retained<NSTimer>,
    key_age: f64,
    /// When a press the counter saw happened, while HID may still report it.
    unconfirmed: Option<Instant>,
}

thread_local! {
    static LISTENING: RefCell<Option<Listening>> = const { RefCell::new(None) };
    static HID_HEARD: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Off until the person turns the option on.
static WANTED: AtomicBool = AtomicBool::new(false);

/// From any thread. Takes effect with the next [`sync`].
pub(super) fn want(on: bool) {
    WANTED.store(on, Ordering::SeqCst);
}

fn should_listen(wanted: bool, allowed: bool, locked: bool) -> bool {
    wanted && allowed && locked
}

/// Listens or stops listening, as things are now.
pub(super) fn sync() {
    if should_listen(
        WANTED.load(Ordering::SeqCst),
        input_monitoring::allowed(),
        lock::is_locked(),
    ) {
        start();
    } else {
        stop();
    }
}

/// [`sync`] after a lock or wake, and again a moment later: the system says
/// "locked" a little after announcing it.
pub(super) fn follow_lock() {
    sync();
    for delay in [0.3, 1.0, 3.0] {
        let block = RcBlock::new(|_: NonNull<NSTimer>| sync());
        // SAFETY: the block captures nothing, and the timer runs on this
        // thread.
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(delay, false, &block);
            NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
    }
}

fn key_age() -> f64 {
    CGEventSource::seconds_since_last_event_type(
        CGEventSourceStateID::HIDSystemState,
        CGEventType::KeyDown,
    )
}

/// `at` is when the key went down.
fn pressed(at: Instant) {
    let wanted = WANTED.load(Ordering::SeqCst);
    if wanted && !lock::TYPING.echoing(at) && lock::is_locked() {
        lock::emit(LockEvent::Space);
    }
}

fn start() {
    LISTENING.with(|listening| {
        let mut listening = listening.borrow_mut();
        if listening.is_some() {
            return;
        }
        let block = RcBlock::new(|_: NonNull<NSTimer>| poll());
        // SAFETY: the block captures nothing, and the timer runs on this
        // thread until `stop` invalidates it.
        let timer = unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(POLL, true, &block);
            NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        };
        *listening = Some(Listening {
            manager: open(),
            timer,
            key_age: key_age(),
            unconfirmed: None,
        });
    });
}

pub(super) fn stop() {
    HID_HEARD.set(None);
    let Some(old) = LISTENING.with(|listening| listening.borrow_mut().take()) else {
        return;
    };
    old.timer.invalidate();
    if let Some(manager) = old.manager {
        // SAFETY: the manager was opened and scheduled by `open` on this
        // thread, and is released once.
        unsafe {
            unschedule(manager.as_ptr());
            IOHIDManagerClose(manager.as_ptr(), 0);
            CFRelease(manager.as_ptr());
        }
    }
}

/// # Safety
/// `manager` must be a live manager on the main thread.
unsafe fn unschedule(manager: *mut c_void) {
    // SAFETY: the caller's promise; the mode is a system constant.
    unsafe { IOHIDManagerUnscheduleFromRunLoop(manager, CFRunLoopGetMain(), NSRunLoopCommonModes) };
}

fn matching(entries: &[(&NSString, u32)]) -> Retained<NSMutableDictionary<NSString, NSNumber>> {
    let matching = NSMutableDictionary::<NSString, NSNumber>::new();
    for &(key, value) in entries {
        matching.insert(key, &NSNumber::new_u32(value));
    }
    matching
}

fn open() -> Option<NonNull<c_void>> {
    // Keyboards only, and of their values the keys alone. All keys, since any
    // of them shows that HID still delivers here.
    let keyboards = matching(&[
        (ns_string!("DeviceUsagePage"), 1),
        (ns_string!("DeviceUsage"), 6),
    ]);
    let keys = matching(&[(ns_string!("UsagePage"), KEYBOARD_PAGE)]);
    // SAFETY: the default allocator, dictionaries that are valid for the calls
    // and toll-free bridged, a callback of the documented shape that needs no
    // context, and the main run loop, where this thread is.
    unsafe {
        let manager = NonNull::new(IOHIDManagerCreate(std::ptr::null(), 0))?;
        let raw = manager.as_ptr();
        IOHIDManagerSetDeviceMatching(raw, Retained::as_ptr(&keyboards).cast());
        IOHIDManagerSetInputValueMatching(raw, Retained::as_ptr(&keys).cast());
        IOHIDManagerRegisterInputValueCallback(raw, Some(value), std::ptr::null_mut());
        IOHIDManagerScheduleWithRunLoop(raw, CFRunLoopGetMain(), NSRunLoopCommonModes);
        let result = IOHIDManagerOpen(raw, 0);
        if result != 0 {
            log::warn!("the keyboard cannot be opened ({result:#x}), watching for any key");
            unschedule(raw);
            CFRelease(raw);
            return None;
        }
        Some(manager)
    }
}

fn is_space_press(page: u32, usage: u32, state: isize) -> bool {
    page == KEYBOARD_PAGE && usage == SPACE && state == 1
}

/// The counter's age only drops when a key goes down, and `before` is how
/// long the keyboard had been quiet until then.
fn is_fresh_press(before: f64, age: f64) -> bool {
    age < before && before >= QUIET
}

unsafe extern "C" fn value(_: *mut c_void, _: i32, _: *mut c_void, value: *mut c_void) {
    // SAFETY: IOKit passes a live value, whose element is live with it.
    let (page, usage, state) = unsafe {
        let element = IOHIDValueGetElement(value);
        (
            IOHIDElementGetUsagePage(element),
            IOHIDElementGetUsage(element),
            IOHIDValueGetIntegerValue(value),
        )
    };
    if page != KEYBOARD_PAGE {
        return;
    }
    HID_HEARD.set(Some(Instant::now()));
    // Nothing is kept about any other key.
    if is_space_press(page, usage, state) {
        pressed(Instant::now());
    }
}

fn poll() {
    let press = LISTENING.with(|listening| {
        let mut listening = listening.borrow_mut();
        let listening = listening.as_mut()?;
        let age = key_age();
        let before = std::mem::replace(&mut listening.key_age, age);
        // Our own typing moves the counter too.
        if lock::TYPING.echoing(Instant::now()) {
            listening.unconfirmed = None;
            return None;
        }
        if is_fresh_press(before, age) {
            listening.unconfirmed = Instant::now().checked_sub(Duration::from_secs_f64(age));
        }
        let at = listening
            .unconfirmed
            .take_if(|at| at.elapsed() >= CONFIRM)?;
        // HID heard it, and knew whether it was the space bar.
        let heard = HID_HEARD.get().is_some_and(|at| at.elapsed() < HID_RECENT);
        (!heard).then_some(at)
    });
    if let Some(at) = press {
        pressed(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_but_a_press_of_the_space_bar_counts() {
        assert!(is_space_press(0x07, 0x2C, 1));
        // Released, another key, and another kind of device.
        assert!(!is_space_press(0x07, 0x2C, 0));
        assert!(!is_space_press(0x07, 0x04, 1));
        assert!(!is_space_press(0x01, 0x2C, 1));
    }

    #[test]
    fn only_a_press_after_a_quiet_keyboard_stands_in() {
        assert!(is_fresh_press(5.0, 0.02));
        assert!(is_fresh_press(QUIET, 0.0));
        // Typing, and a keyboard at rest.
        assert!(!is_fresh_press(0.3, 0.01));
        assert!(!is_fresh_press(5.0, 5.05));
    }

    #[test]
    fn listens_only_when_wanted_allowed_and_locked() {
        for wanted in [false, true] {
            for allowed in [false, true] {
                for locked in [false, true] {
                    let all = wanted && allowed && locked;
                    assert_eq!(should_listen(wanted, allowed, locked), all);
                }
            }
        }
        assert!(!WANTED.load(Ordering::SeqCst), "off until asked for");
    }
}
