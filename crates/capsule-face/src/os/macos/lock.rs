// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! loginwindow's lock screen: what the system announces about it, and typing
//! the password into it.

use super::typing::{self, Gate, Guard, Key, Keyboard, Stopped};
use super::{on_main, spacebar};
use crate::lock::{Lock, LockEvent, Readiness};
use crate::vault::Secret;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSRunningApplication, NSWorkspace, NSWorkspaceDidWakeNotification,
    NSWorkspaceScreensDidWakeNotification, NSWorkspaceWillSleepNotification,
};
use objc2_core_foundation::{CFDictionary, CFRetained};
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGSessionCopyCurrentDictionary,
};
use objc2_foundation::{
    ns_string, NSBundle, NSDictionary, NSDistributedNotificationCenter, NSNotification,
    NSNotificationSuspensionBehavior, NSNumber, NSObject, NSString,
};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc::Sender, Arc, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

static UNLOCKS: AtomicU64 = AtomicU64::new(0);
static SLEEPS: AtomicU64 = AtomicU64::new(0);
static WAKES: AtomicU64 = AtomicU64::new(0);
static OBSERVING: AtomicBool = AtomicBool::new(false);
static WATCHERS: Mutex<Vec<Sender<LockEvent>>> = Mutex::new(Vec::new());
pub(super) static TYPING: Gate = Gate::new();

/// How often the computer has gone to sleep and woken since [`install`].
pub(super) fn sleeps_and_wakes() -> (u64, u64) {
    (SLEEPS.load(Ordering::SeqCst), WAKES.load(Ordering::SeqCst))
}

pub(super) fn emit(event: LockEvent) {
    let mut watchers = WATCHERS.lock().unwrap_or_else(PoisonError::into_inner);
    watchers.retain(|watcher| watcher.send(event).is_ok());
}

/// Starts listening, once. The main run loop has to run for anything to come.
pub(super) fn install() {
    static ASKED: Once = Once::new();
    ASKED.call_once(|| on_main(observe));
}

define_class!(
    // SAFETY: NSObject allows subclassing and this type has no Drop impl.
    #[unsafe(super(NSObject))]
    #[name = "LiveCapsuleLockObserver"]
    struct Observer;

    impl Observer {
        #[unsafe(method(screenLocked:))]
        fn locked(&self, _note: &NSNotification) {
            spacebar::follow_lock();
            emit(LockEvent::Locked);
        }

        #[unsafe(method(screenUnlocked:))]
        fn unlocked(&self, _note: &NSNotification) {
            // First: typing on another thread stops on this.
            UNLOCKS.fetch_add(1, Ordering::SeqCst);
            spacebar::stop();
            emit(LockEvent::Unlocked);
        }

        // Announced a few milliseconds before the unlock itself.
        #[unsafe(method(screenLockGoing:))]
        fn going(&self, _note: &NSNotification) {
            UNLOCKS.fetch_add(1, Ordering::SeqCst);
        }

        // The key that ends the screen saver cannot be seen on the lock
        // screen, so this stands in for it.
        #[unsafe(method(screenSaverStopped:))]
        fn saver_stopped(&self, _note: &NSNotification) {
            emit(LockEvent::Woke);
        }

        #[unsafe(method(willSleep:))]
        fn will_sleep(&self, _note: &NSNotification) {
            SLEEPS.fetch_add(1, Ordering::SeqCst);
            emit(LockEvent::Sleeping);
        }

        #[unsafe(method(didWake:))]
        fn did_wake(&self, _note: &NSNotification) {
            WAKES.fetch_add(1, Ordering::SeqCst);
            spacebar::follow_lock();
            emit(LockEvent::Woke);
        }

        // Only the display: the camera never slept, and is left alone.
        #[unsafe(method(screensDidWake:))]
        fn screens_woke(&self, _note: &NSNotification) {
            spacebar::follow_lock();
            emit(LockEvent::Woke);
        }
    }
);

/// On the main thread.
fn observe() {
    // SAFETY: plain NSObject initializer on a fresh allocation.
    let observer: Retained<Observer> = unsafe { msg_send![Observer::alloc(), init] };
    let object: &AnyObject = &observer;
    let distributed = NSDistributedNotificationCenter::defaultCenter();
    for (selector, name) in [
        (sel!(screenLocked:), "com.apple.screenIsLocked"),
        (sel!(screenUnlocked:), "com.apple.screenIsUnlocked"),
        (sel!(screenLockGoing:), "com.apple.screenLockUIIsHidden"),
        (sel!(screenLockGoing:), "com.apple.shieldWindowLowered"),
        (sel!(screenSaverStopped:), "com.apple.screensaver.didstop"),
    ] {
        // SAFETY: the observer implements the selector with one notification
        // argument, and is never released. Delivered at once, since AppKit
        // otherwise holds these back from an app that is not active.
        unsafe {
            distributed.addObserver_selector_name_object_suspensionBehavior(
                object,
                selector,
                Some(&NSString::from_str(name)),
                None,
                NSNotificationSuspensionBehavior::DeliverImmediately,
            );
        }
    }
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: AppKit's notification names are always initialized.
    let names = unsafe {
        [
            (sel!(willSleep:), NSWorkspaceWillSleepNotification),
            (sel!(didWake:), NSWorkspaceDidWakeNotification),
            (sel!(screensDidWake:), NSWorkspaceScreensDidWakeNotification),
        ]
    };
    for (selector, name) in names {
        // SAFETY: as above.
        unsafe { workspace.addObserver_selector_name_object(object, selector, Some(name), None) };
    }
    // Listens for as long as the process runs.
    std::mem::forget(observer);
    OBSERVING.store(true, Ordering::SeqCst);
    spacebar::sync();
}

/// Straight from the window server. False when it cannot tell.
pub(super) fn is_locked() -> bool {
    autoreleasepool(|_| {
        let Some(session) = CGSessionCopyCurrentDictionary() else {
            return false;
        };
        let session: *const CFDictionary = CFRetained::as_ptr(&session).as_ptr();
        // SAFETY: CFDictionary is toll-free bridged to NSDictionary, the
        // session's keys are strings, and `session` outlives the borrow.
        let session: &NSDictionary<NSString, AnyObject> = unsafe { &*session.cast() };
        session
            .objectForKey(ns_string!("CGSSessionScreenIsLocked"))
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .is_some_and(|value| value.boolValue())
    })
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    static kAXTrustedCheckOptionPrompt: &'static NSString;
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const NSDictionary<NSString, NSNumber>) -> u8;
}

fn trusted() -> bool {
    // SAFETY: takes nothing and returns a Boolean.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Takes copies of the app off the list that macOS no longer takes for this
/// one, such as those from before it had a certificate. Their switch would look
/// on and do nothing. Only for an app that is not trusted itself.
fn forget_others() {
    let own = NSBundle::mainBundle().bundleIdentifier();
    let own = own.map(|id| id.to_string());
    // The second is what the app was called up to version 1.4.
    for id in own
        .iter()
        .map(String::as_str)
        .chain(["dev.livecapsule.desktop"])
    {
        let reset = Command::new("/usr/bin/tccutil")
            .args(["reset", "Accessibility", id])
            .stdin(Stdio::null())
            .output();
        // It does not know an app that is gone, which is just as well.
        if let Ok(output) = reset.as_ref().map_err(|e| log::warn!("tccutil: {e}")) {
            log::info!("tccutil {id}: {}", output.status);
        }
    }
}

/// Shows the system's prompt, which also lists the app in System Settings.
fn ask_to_be_trusted() {
    // SAFETY: the key is a system constant, toll-free bridged to NSString.
    let key = unsafe { kAXTrustedCheckOptionPrompt };
    let options = NSDictionary::from_slices(&[key], &[&*NSNumber::new_bool(true)]);
    // SAFETY: a dictionary that is valid for the call.
    unsafe { AXIsProcessTrustedWithOptions(Retained::as_ptr(&options)) };
}

/// This session's loginwindow, which owns the lock screen.
fn loginwindow() -> Option<i32> {
    NSRunningApplication::runningApplicationsWithBundleIdentifier(ns_string!(
        "com.apple.loginwindow"
    ))
    .firstObject()
    .map(|app| app.processIdentifier())
    .filter(|&pid| pid > 0)
}

/// Sends keys to one process and nowhere else. Keys sent the ordinary way go
/// to whatever has the focus when they arrive, which after an unlock is some
/// app on the desktop.
struct LockScreen {
    source: Option<CFRetained<CGEventSource>>,
    pid: i32,
    guard: Guard<'static>,
}

impl Keyboard for LockScreen {
    type Event = CFRetained<CGEvent>;

    fn event(&mut self, key: Key, down: bool, command: bool) -> Option<Self::Event> {
        let code = match key {
            Key::Command => 0x37,
            Key::Right => 0x7C,
            Key::Delete => 0x33,
            Key::Return => 0x24,
            Key::Text(_) => 0,
        };
        let event = CGEvent::new_keyboard_event(self.source.as_deref(), code, down)?;
        // Set always, so that a modifier the person holds does not join in.
        let flags = if command {
            CGEventFlags::MaskCommand
        } else {
            CGEventFlags(0)
        };
        CGEvent::set_flags(Some(&event), flags);
        if let Key::Text(units) = key {
            // SAFETY: the pointer and length are those of the slice, which the
            // call copies. Text on the event needs no keyboard layout.
            unsafe {
                CGEvent::keyboard_set_unicode_string(Some(&event), units.len() as _, units.as_ptr())
            };
        }
        Some(event)
    }

    fn post(&mut self, event: &Self::Event) {
        CGEvent::post_to_pid(self.pid, Some(event));
    }

    fn locked(&mut self) -> bool {
        self.guard.holds(is_locked)
    }

    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

struct System;

pub fn system() -> Arc<dyn Lock> {
    install();
    Arc::new(System)
}

impl Lock for System {
    fn watch(&self, events: Sender<LockEvent>) {
        WATCHERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(events);
        install();
    }

    fn watch_space(&self, on: bool) {
        spacebar::want(on);
        install();
        on_main(spacebar::sync);
    }

    fn is_locked(&self) -> bool {
        is_locked()
    }

    fn needs_password(&self) -> bool {
        true
    }

    fn readiness(&self) -> Readiness {
        if trusted() {
            Readiness::Ready
        } else {
            Readiness::NeedsPermission
        }
    }

    fn set_up(&self) -> Result<(), String> {
        if !trusted() {
            forget_others();
            ask_to_be_trusted();
        }
        Ok(())
    }

    fn tear_down(&self) -> Result<(), String> {
        Ok(())
    }

    fn unlock(&self, password: Option<&Secret>) -> Result<(), String> {
        let password = password.ok_or("the lock screen needs the password")?;
        let text = std::str::from_utf8(password.bytes())
            .ok()
            .filter(|text| !text.is_empty())
            .ok_or("the saved password cannot be typed")?;
        // The unlock announcements arrive on the main thread, which typing
        // there would keep from hearing them.
        if MainThreadMarker::new().is_some() {
            return Err("the password cannot be typed from the main thread".into());
        }
        install();
        let asked = Instant::now();
        while !OBSERVING.load(Ordering::SeqCst) {
            if asked.elapsed() > Duration::from_secs(2) {
                return Err("the lock screen cannot be watched".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !trusted() {
            return Err("LiveCapsule is not allowed under Accessibility".into());
        }
        let _pass = TYPING
            .enter(Instant::now())
            .ok_or("the password was just typed")?;
        let guard = Guard::begin(&UNLOCKS);
        if !guard.holds(is_locked) {
            return Err("the screen is not locked".into());
        }
        autoreleasepool(|_| {
            // Without it there is no other place the keys may go.
            let pid = loginwindow().ok_or("the lock screen was not found")?;
            let mut screen = LockScreen {
                source: CGEventSource::new(CGEventSourceStateID::HIDSystemState),
                pid,
                guard,
            };
            // Never longer than the UTF-8, so it is not reallocated.
            let mut units = Zeroizing::new(Vec::with_capacity(text.len()));
            units.extend(text.encode_utf16());
            typing::type_and_return(&mut screen, &units).map_err(|stopped| match stopped {
                Stopped::Unlocked => "the lock screen went away, so typing stopped".into(),
                Stopped::NoEvent => "a key event could not be made".into(),
            })
        })
    }
}
