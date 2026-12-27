// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Two items in the login keychain that only this app may read.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFDictionary, CFString, CFType};
use objc2_foundation::{NSData, NSMutableDictionary, NSNumber, NSString};
use objc2_security::{
    errSecDuplicateItem, errSecItemNotFound, kSecAttrAccount, kSecAttrLabel, kSecAttrService,
    kSecClass, kSecClassGenericPassword, kSecReturnData, kSecValueData, SecItemAdd,
    SecItemCopyMatching, SecItemDelete, SecItemUpdate,
};
use zeroize::Zeroizing;

const SERVICE: &str = "dev.livecapsule.desktop.face";
/// The key that everything kept is sealed with.
pub const KEY: &str = "key";
/// The sealed password.
pub const PASSWORD: &str = "password";

const OK: i32 = 0;
/// The person pressed Deny, or the keychain may not ask them now.
const CANCELED: i32 = -128;
const AUTH_FAILED: i32 = -25293;
const NOT_ALLOWED: i32 = -25308;

#[derive(Debug)]
pub enum Error {
    /// The item is there and may not be read.
    Refused,
    Other(i32),
}

impl From<i32> for Error {
    fn from(status: i32) -> Self {
        match status {
            CANCELED | AUTH_FAILED | NOT_ALLOWED => Self::Refused,
            other => Self::Other(other),
        }
    }
}

type Query = Retained<NSMutableDictionary<NSString, AnyObject>>;

/// Core Foundation strings are toll-free bridged to NSString.
fn bridge(string: &CFString) -> &NSString {
    // SAFETY: the two types are the same object.
    unsafe { &*std::ptr::from_ref(string).cast() }
}

fn set_value(query: &Query, key: &CFString, value: &AnyObject) {
    query.insert(bridge(key), value);
}

fn cf(query: &Query) -> &CFDictionary {
    // SAFETY: NSDictionary is toll-free bridged to CFDictionary.
    unsafe { &*Retained::as_ptr(query).cast() }
}

fn item(account: &str) -> Query {
    let query = NSMutableDictionary::new();
    // SAFETY: the Security framework's constants are always initialized.
    unsafe {
        set_value(&query, kSecClass, bridge(kSecClassGenericPassword));
        set_value(&query, kSecAttrService, &NSString::from_str(SERVICE));
        set_value(&query, kSecAttrAccount, &NSString::from_str(account));
    }
    query
}

/// Without reading it, which never asks the person anything.
pub fn exists(account: &str) -> bool {
    let query = item(account);
    // SAFETY: a well-formed query, and no result is wanted.
    let status = unsafe { SecItemCopyMatching(cf(&query), std::ptr::null_mut()) };
    status != errSecItemNotFound
}

/// `None` when there is no such item.
pub fn read(account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
    let query = item(account);
    // SAFETY: a system constant.
    set_value(&query, unsafe { kSecReturnData }, &NSNumber::new_bool(true));
    let mut result: *const CFType = std::ptr::null();
    // SAFETY: a well-formed query and a place for one result.
    let status = unsafe { SecItemCopyMatching(cf(&query), &mut result) };
    if status == errSecItemNotFound {
        return Ok(None);
    }
    if status != OK {
        return Err(status.into());
    }
    // SAFETY: asked for data alone, so the result is an owned CFData, which is
    // toll-free bridged to NSData, or null.
    let data = unsafe { Retained::from_raw(result.cast_mut().cast::<NSData>()) };
    // The system's own copy cannot be wiped.
    Ok(data.map(|data| Zeroizing::new(data.to_vec())))
}

fn attributes(query: &Query, value: &[u8]) {
    // SAFETY: a system constant.
    set_value(query, unsafe { kSecValueData }, &NSData::with_bytes(value));
}

/// Adds the item. False when there already is one, which stays as it was.
pub fn add(account: &str, value: &[u8]) -> Result<bool, Error> {
    let query = item(account);
    attributes(&query, value);
    // SAFETY: a system constant.
    let label = unsafe { kSecAttrLabel };
    set_value(
        &query,
        label,
        &NSString::from_str("LiveCapsule face unlock"),
    );
    // SAFETY: a well-formed item, and no result is wanted.
    match unsafe { SecItemAdd(cf(&query), std::ptr::null_mut()) } {
        OK => Ok(true),
        status if status == errSecDuplicateItem => Ok(false),
        status => Err(status.into()),
    }
}

/// Replaces the item's value, or adds it.
pub fn write(account: &str, value: &[u8]) -> Result<(), Error> {
    let changes = NSMutableDictionary::new();
    attributes(&changes, value);
    // SAFETY: a well-formed query and changes.
    let status = unsafe { SecItemUpdate(cf(&item(account)), cf(&changes)) };
    match status {
        OK => Ok(()),
        status if status == errSecItemNotFound => add(account, value).map(|_| ()),
        status => Err(status.into()),
    }
}

pub fn delete(account: &str) -> Result<(), Error> {
    // SAFETY: a well-formed query.
    match unsafe { SecItemDelete(cf(&item(account))) } {
        OK => Ok(()),
        status if status == errSecItemNotFound => Ok(()),
        status => Err(status.into()),
    }
}
