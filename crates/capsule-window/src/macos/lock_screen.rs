// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Showing the window on the lock screen. There is no public way, so this
//! uses the window server's own, looked up at run time: without it the window
//! simply stays behind the lock screen.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, AnyThread};
use objc2_core_foundation::{CFDictionary, CFRetained};
use objc2_core_graphics::CGSessionCopyCurrentDictionary;
use objc2_foundation::{
    ns_string, NSArray, NSDictionary, NSDistributedNotificationCenter, NSNotification,
    NSNotificationSuspensionBehavior, NSNumber, NSObject, NSObjectProtocol, NSString,
};
use std::ffi::{c_char, c_int, c_void};
use std::sync::OnceLock;

/// Straight from the window server. False when it cannot tell.
pub fn screen_locked() -> bool {
    let Some(session) = CGSessionCopyCurrentDictionary() else {
        return false;
    };
    let session: *const CFDictionary = CFRetained::as_ptr(&session).as_ptr();
    // SAFETY: CFDictionary is toll-free bridged to NSDictionary, the session's
    // keys are strings, and `session` outlives the borrow.
    let session: &NSDictionary<NSString, AnyObject> = unsafe { &*session.cast() };
    session
        .objectForKey(ns_string!("CGSSessionScreenIsLocked"))
        .and_then(|value| value.downcast::<NSNumber>().ok())
        .is_some_and(|value| value.boolValue())
}

define_class!(
    // SAFETY: NSObject allows subclassing and this type has no Drop impl.
    #[unsafe(super(NSObject))]
    #[name = "LiveCapsuleLockScreenObserver"]
    struct Observer;

    impl Observer {
        #[unsafe(method(lockChanged:))]
        fn changed(&self, _note: &NSNotification) {
            super::later(super::Host::lock_changed);
        }
    }

    // SAFETY: NSObjectProtocol has no requirements of its own.
    unsafe impl NSObjectProtocol for Observer {}
);

/// Hears of locking and unlocking until dropped.
pub struct Watching(Retained<Observer>);

impl Watching {
    pub fn new() -> Self {
        // SAFETY: plain NSObject initializer on a fresh allocation.
        let observer: Retained<Observer> = unsafe { msg_send![Observer::alloc(), init] };
        let object: &AnyObject = &observer;
        let center = NSDistributedNotificationCenter::defaultCenter();
        for name in [
            "com.apple.screenIsLocked",
            "com.apple.screenIsUnlocked",
            "com.apple.screensaver.didstop",
        ] {
            // SAFETY: the observer implements the selector with one argument
            // and is removed when dropped. Delivered at once, since AppKit
            // otherwise holds these back from an app that is not active.
            unsafe {
                center.addObserver_selector_name_object_suspensionBehavior(
                    object,
                    sel!(lockChanged:),
                    Some(&NSString::from_str(name)),
                    None,
                    NSNotificationSuspensionBehavior::DeliverImmediately,
                );
            }
        }
        Self(observer)
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        let observer: &ProtocolObject<dyn NSObjectProtocol> = ProtocolObject::from_ref(&*self.0);
        let observer: &AnyObject = observer.as_ref();
        // SAFETY: added to this center in `new`.
        unsafe { NSDistributedNotificationCenter::defaultCenter().removeObserver(observer) };
    }
}

extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_NOW: c_int = 2;
/// Where Notification Center draws while the screen is locked.
const ABOVE_LOCK_SCREEN: i32 = 400;

type MainConnection = unsafe extern "C" fn() -> i32;
type SpaceCreate = unsafe extern "C" fn(i32, i32, i32) -> i32;
type SetLevel = unsafe extern "C" fn(i32, i32, i32) -> i32;
type ShowSpaces = unsafe extern "C" fn(i32, *const c_void) -> i32;
type AddAndRemove = unsafe extern "C" fn(i32, i32, *const c_void, i32) -> i32;
type Remove = unsafe extern "C" fn(i32, *const c_void, *const c_void) -> i32;

/// A space of our own above the lock screen.
pub struct Space {
    connection: i32,
    space: i32,
    add: AddAndRemove,
    remove: Remove,
}

impl Space {
    /// `None` when the system no longer offers this.
    pub fn get() -> Option<&'static Self> {
        static SPACE: OnceLock<Option<Space>> = OnceLock::new();
        SPACE.get_or_init(Self::new).as_ref()
    }

    fn new() -> Option<Self> {
        // SAFETY: a constant path; loading runs the framework's initializers.
        let library = unsafe {
            dlopen(
                c"/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/SkyLight"
                    .as_ptr(),
                RTLD_NOW,
            )
        };
        if library.is_null() {
            return None;
        }
        let find = |name: &std::ffi::CStr| {
            // SAFETY: a loaded library and a terminated name.
            let symbol = unsafe { dlsym(library, name.as_ptr()) };
            (!symbol.is_null()).then_some(symbol)
        };
        let symbols = (
            find(c"SLSMainConnectionID")?,
            find(c"SLSSpaceCreate")?,
            find(c"SLSSpaceSetAbsoluteLevel")?,
            find(c"SLSShowSpaces")?,
            find(c"SLSSpaceAddWindowsAndRemoveFromSpaces")?,
            find(c"SLSRemoveWindowsFromSpaces")?,
        );
        // SAFETY: the symbols are functions with these signatures, as used by
        // the window server's clients; none of them is null.
        let (connection, create, set_level, show, add, remove) = unsafe {
            (
                std::mem::transmute::<*mut c_void, MainConnection>(symbols.0),
                std::mem::transmute::<*mut c_void, SpaceCreate>(symbols.1),
                std::mem::transmute::<*mut c_void, SetLevel>(symbols.2),
                std::mem::transmute::<*mut c_void, ShowSpaces>(symbols.3),
                std::mem::transmute::<*mut c_void, AddAndRemove>(symbols.4),
                std::mem::transmute::<*mut c_void, Remove>(symbols.5),
            )
        };
        // SAFETY: the calls in their documented order, on our own connection.
        // Any other flag than 1 makes Finder draw desktop icons in the space.
        let (connection, space) = unsafe {
            let connection = connection();
            let space = create(connection, 1, 0);
            if space == 0 {
                return None;
            }
            set_level(connection, space, ABOVE_LOCK_SCREEN);
            let spaces = NSArray::from_retained_slice(&[NSNumber::new_i32(space)]);
            show(connection, Retained::as_ptr(&spaces).cast());
            (connection, space)
        };
        Some(Self {
            connection,
            space,
            add,
            remove,
        })
    }

    pub fn add(&self, window: isize) {
        let windows = NSArray::from_retained_slice(&[NSNumber::new_isize(window)]);
        // SAFETY: an array of window numbers, toll-free bridged, that lives
        // through the call.
        unsafe {
            (self.add)(
                self.connection,
                self.space,
                Retained::as_ptr(&windows).cast(),
                7,
            )
        };
    }

    /// The window may be in no space afterwards, until it is ordered in again.
    pub fn remove(&self, window: isize) {
        let windows = NSArray::from_retained_slice(&[NSNumber::new_isize(window)]);
        let spaces = NSArray::from_retained_slice(&[NSNumber::new_i32(self.space)]);
        // SAFETY: two arrays that live through the call.
        unsafe {
            (self.remove)(
                self.connection,
                Retained::as_ptr(&windows).cast(),
                Retained::as_ptr(&spaces).cast(),
            )
        };
    }
}
