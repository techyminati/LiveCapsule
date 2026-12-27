// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The DLL's two exports, its class factory, and what every entry point shares.

use crate::provider::Provider;
use crate::wire;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::core::{Interface, Ref, Result, GUID, HRESULT};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_POINTER, E_UNEXPECTED, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::UI::Shell::ICredentialProvider;
use windows_core::{implement, BOOL};

/// Objects, locks, and threads that still need this DLL in memory.
static ALIVE: AtomicUsize = AtomicUsize::new(0);

/// Keeps the DLL loaded while it lives.
pub struct Alive;

impl Alive {
    pub fn new() -> Self {
        ALIVE.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        ALIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Runs an entry point. A panic must not reach LogonUI, so it becomes an error.
pub fn guard<T>(body: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
}

/// The same for the entry points that return a bare code.
fn guard_code(body: impl FnOnce() -> HRESULT) -> HRESULT {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or(E_UNEXPECTED)
}

/// A panic elsewhere must not turn every later call into a panic too.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[implement(IClassFactory)]
struct Factory(#[allow(dead_code)] Alive);

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<windows::core::IUnknown>,
        iid: *const GUID,
        object: *mut *mut c_void,
    ) -> Result<()> {
        guard(|| {
            if iid.is_null() || object.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: checked for null; COM hands a writable out pointer.
            unsafe { *object = std::ptr::null_mut() };
            if !outer.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let provider: ICredentialProvider = Provider::new().into();
            // SAFETY: both pointers were checked and come from COM's caller.
            unsafe { provider.query(iid, object).ok() }
        })
    }

    fn LockServer(&self, keep: BOOL) -> Result<()> {
        guard(|| {
            if keep.as_bool() {
                ALIVE.fetch_add(1, Ordering::SeqCst);
            } else {
                ALIVE.fetch_sub(1, Ordering::SeqCst);
            }
            Ok(())
        })
    }
}

/// # Safety
/// Called by COM with valid pointers, as `DllGetClassObject` is documented.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    iid: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    guard_code(|| {
        if class.is_null() || iid.is_null() || object.is_null() {
            return E_POINTER;
        }
        // SAFETY: checked for null above; the caller owns all three.
        unsafe {
            *object = std::ptr::null_mut();
            if *class != GUID::from_u128(wire::CLSID) {
                return CLASS_E_CLASSNOTAVAILABLE;
            }
            let factory: IClassFactory = Factory(Alive::new()).into();
            factory.query(iid, object)
        }
    })
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if ALIVE.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}
