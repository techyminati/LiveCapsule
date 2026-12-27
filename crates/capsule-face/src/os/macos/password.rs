// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Asking for the login password, and checking it before it is kept: a wrong
//! one would be typed at the lock screen again and again.

use super::on_main;
use crate::vault::Secret;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication, NSSecureTextField};
use objc2_foundation::{ns_string, NSError, NSPoint, NSRect, NSSize, NSString, NSUserName};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

#[link(name = "OpenDirectory", kind = "framework")]
extern "C" {}

/// `kODNodeTypeAuthentication`, the node that logins are checked against.
const AUTHENTICATION: u32 = 0x2201;
/// `kODErrorCredentialsInvalid`.
const WRONG_PASSWORD: isize = 5000;

/// Whether this is the login password of the person running the app. Needs no
/// privileges. An error when it cannot be checked.
pub fn is_right(password: &str) -> Result<bool, String> {
    autoreleasepool(|_| {
        let missing = "Open Directory is not available";
        let session = AnyClass::get(c"ODSession").ok_or(missing)?;
        let node = AnyClass::get(c"ODNode").ok_or(missing)?;
        // SAFETY: the documented selectors and argument types of Open
        // Directory, on its own objects.
        let checked: Result<(), Retained<NSError>> = unsafe {
            let session: Option<Retained<AnyObject>> = msg_send![session, defaultSession];
            let node: Option<Retained<AnyObject>> = msg_send![
                node,
                nodeWithSession: session.as_deref(),
                type: AUTHENTICATION,
                error: std::ptr::null_mut::<*mut NSError>()
            ];
            let node = node.ok_or(missing)?;
            let record: Option<Retained<AnyObject>> = msg_send![
                &*node,
                recordWithRecordType: ns_string!("dsRecTypeStandard:Users"),
                name: &*NSUserName(),
                attributes: std::ptr::null::<AnyObject>(),
                error: std::ptr::null_mut::<*mut NSError>()
            ];
            let record = record.ok_or("your account was not found")?;
            msg_send![&*record, verifyPassword: &*NSString::from_str(password), error: _]
        };
        match checked {
            Ok(()) => Ok(true),
            Err(error) if error.code() == WRONG_PASSWORD => Ok(false),
            Err(error) => Err(error.localizedDescription().to_string()),
        }
    })
}

/// Seconds without a sign of life from the main thread before giving up, as
/// when the app is quitting.
const GONE: u32 = 30;

pub fn ask() -> Option<Secret> {
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, Ordering::SeqCst) {
        return None;
    }
    let answer = match MainThreadMarker::new() {
        Some(mtm) => dialog(mtm),
        None => ask_from_elsewhere(),
    };
    OPEN.store(false, Ordering::SeqCst);
    answer
}

fn ask_from_elsewhere() -> Option<Secret> {
    let abandoned = Arc::new(AtomicBool::new(false));
    let (answer, answered) = channel();
    let gone = abandoned.clone();
    on_main(move || {
        if let Some(mtm) = MainThreadMarker::new().filter(|_| !gone.load(Ordering::SeqCst)) {
            let _ = answer.send(dialog(mtm));
        }
    });
    let alive = Arc::new(AtomicBool::new(true));
    let mut silent = 0;
    loop {
        match answered.recv_timeout(Duration::from_secs(1)) {
            Ok(secret) => return secret,
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {}
        }
        // The dialog's own run loop answers these too.
        silent = if alive.swap(false, Ordering::SeqCst) {
            0
        } else {
            silent + 1
        };
        if silent >= GONE {
            abandoned.store(true, Ordering::SeqCst);
            return None;
        }
        let alive = alive.clone();
        on_main(move || alive.store(true, Ordering::SeqCst));
    }
}

fn dialog(mtm: MainThreadMarker) -> Option<Secret> {
    autoreleasepool(|_| {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(ns_string!("Enter your login password"));
        alert.setInformativeText(ns_string!(
            "LiveCapsule types it at the lock screen when it recognizes you. It is kept encrypted on this Mac."
        ));
        alert.addButtonWithTitle(ns_string!("Save"));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(260.0, 24.0));
        let field = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), frame);
        alert.setAccessoryView(Some(&field));
        alert.layout();
        alert.window().setInitialFirstResponder(Some(&field));
        // An accessory app is not active on its own, and the field would get
        // no keys.
        #[allow(deprecated)]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        let response = alert.runModal();
        let text = field.stringValue();
        field.setStringValue(ns_string!(""));
        (response == NSAlertFirstButtonReturn && text.length() > 0)
            .then(|| Secret::new(text.to_string().into_bytes()))
    })
}
