// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A random key in the login keychain seals everything. It is read into
//! memory after the person has proven who they are, or without asking when they
//! did so lately.
//!
//! The app is signed without a team, so keychain items cannot themselves
//! demand a fingerprint: the check is this app's own, and the keychain keeps
//! other apps away from the key.

use super::sealed::{self, DATA, KEY as KEY_LENGTH, NONCE, PASSWORD};
use super::{keychain, password};
use crate::vault::{Secret, Vault, VaultError};
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use zeroize::Zeroizing;

#[derive(Default)]
struct State {
    key: Option<Zeroizing<Vec<u8>>>,
    /// The sealed password, read while the person was there, so that the lock
    /// screen never waits on a keychain prompt.
    password: Option<Vec<u8>>,
    /// Lets `close` win over an `open` that is under way.
    closes: u64,
}

#[derive(Default)]
struct System {
    state: Mutex<State>,
    opening: Mutex<()>,
}

pub fn system() -> Arc<dyn Vault> {
    static SYSTEM: OnceLock<Arc<System>> = OnceLock::new();
    SYSTEM.get_or_init(Default::default).clone()
}

impl From<keychain::Error> for VaultError {
    fn from(error: keychain::Error) -> Self {
        match error {
            keychain::Error::Refused => Self::Refused,
            keychain::Error::Other(status) => Self::Other(format!("keychain error {status}")),
        }
    }
}

/// Touch ID, a watch, or the login password, in the system's own dialog.
fn prove_owner(reason: &str) -> Result<(), VaultError> {
    // An empty reason raises an exception.
    let reason = if reason.is_empty() {
        "continue"
    } else {
        reason
    };
    // SAFETY: a plain new context.
    let context = unsafe { LAContext::new() };
    let policy = LAPolicy::DeviceOwnerAuthentication;
    // SAFETY: asks about a documented policy.
    unsafe { context.canEvaluatePolicy_error(policy) }
        .map_err(|error| VaultError::Other(error.localizedDescription().to_string()))?;
    let (answer, answered) = channel();
    let reply = RcBlock::new(move |ok: Bool, _: *mut NSError| {
        let _ = answer.send(ok.as_bool());
    });
    // SAFETY: the reply block only sends on a channel, from any thread, and
    // the context outlives the wait below.
    unsafe {
        context.evaluatePolicy_localizedReason_reply(policy, &NSString::from_str(reason), &reply)
    };
    match answered.recv() {
        Ok(true) => Ok(()),
        _ => Err(VaultError::Refused),
    }
}

fn random<const N: usize>() -> Result<[u8; N], VaultError> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|error| VaultError::Other(error.to_string()))?;
    Ok(bytes)
}

/// The key, made on first use. It is only ever added, never replaced.
fn key() -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let checked = |key: Zeroizing<Vec<u8>>| {
        (key.len() == KEY_LENGTH)
            .then_some(key)
            .ok_or(VaultError::Unreadable)
    };
    if let Some(key) = keychain::read(keychain::KEY)? {
        return checked(key);
    }
    // The key is gone and what it sealed is still there, as after a move to
    // another Mac. A new one would hide that.
    if keychain::exists(keychain::PASSWORD) {
        return Err(VaultError::Unreadable);
    }
    let new = Zeroizing::new(random::<KEY_LENGTH>()?);
    keychain::add(keychain::KEY, new.as_slice())?;
    // Read back, so that what is used is what was kept.
    checked(keychain::read(keychain::KEY)?.ok_or(VaultError::Unreadable)?)
}

impl System {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn seal_as(&self, purpose: &[u8], bytes: &[u8]) -> Result<Vec<u8>, VaultError> {
        let nonce = random::<NONCE>()?;
        let state = self.state();
        let key = state.key.as_ref().ok_or(VaultError::Closed)?;
        sealed::seal(key, purpose, bytes, nonce)
            .ok_or_else(|| VaultError::Other("could not encrypt".into()))
    }

    fn unseal_as(&self, purpose: &[u8], bytes: &[u8]) -> Result<Secret, VaultError> {
        let state = self.state();
        let key = state.key.as_ref().ok_or(VaultError::Closed)?;
        sealed::unseal(key, purpose, bytes)
            .map(Secret::new)
            .ok_or(VaultError::Unreadable)
    }
}

impl System {
    /// Loads the key once `proof` has passed, unless open already.
    fn open_after(&self, proof: impl FnOnce() -> Result<(), VaultError>) -> Result<(), VaultError> {
        let _one_dialog = self.opening.lock().unwrap_or_else(PoisonError::into_inner);
        let closes = {
            let state = self.state();
            if state.key.is_some() {
                return Ok(());
            }
            state.closes
        };
        proof()?;
        let key = key()?;
        let password = keychain::read(keychain::PASSWORD)?.map(|sealed| sealed.to_vec());
        let mut state = self.state();
        if state.closes != closes {
            return Err(VaultError::Closed);
        }
        state.key = Some(key);
        state.password = password;
        Ok(())
    }
}

impl Vault for System {
    fn is_open(&self) -> bool {
        self.state().key.is_some()
    }

    fn open(&self, reason: &str) -> Result<(), VaultError> {
        self.open_after(|| prove_owner(reason))
    }

    fn reopen(&self) -> Result<(), VaultError> {
        self.open_after(|| Ok(()))
    }

    fn close(&self) {
        let mut state = self.state();
        state.key = None;
        state.password = None;
        state.closes += 1;
    }

    fn seal(&self, bytes: &[u8]) -> Result<Vec<u8>, VaultError> {
        self.seal_as(DATA, bytes)
    }

    fn unseal(&self, sealed: &[u8]) -> Result<Secret, VaultError> {
        self.unseal_as(DATA, sealed)
    }

    fn ask_for_password(&self) -> Option<Secret> {
        password::ask()
    }

    fn has_password(&self) -> bool {
        let state = self.state();
        if state.key.is_some() {
            return state.password.is_some();
        }
        drop(state);
        keychain::exists(keychain::PASSWORD)
    }

    fn save_password(&self, password: &Secret) -> Result<(), VaultError> {
        if !self.is_open() {
            return Err(VaultError::Closed);
        }
        let text = std::str::from_utf8(password.bytes())
            .ok()
            .filter(|text| !text.is_empty())
            .ok_or_else(|| VaultError::Other("that password cannot be typed".into()))?;
        match password::is_right(text) {
            Ok(true) => {}
            Ok(false) => return Err(VaultError::Refused),
            Err(why) => {
                return Err(VaultError::Other(format!(
                    "the password could not be checked: {why}"
                )))
            }
        }
        let sealed = self.seal_as(PASSWORD, password.bytes())?;
        keychain::write(keychain::PASSWORD, &sealed)?;
        let mut state = self.state();
        if state.key.is_some() {
            state.password = Some(sealed);
        }
        Ok(())
    }

    fn password(&self) -> Result<Secret, VaultError> {
        let sealed = {
            let state = self.state();
            if state.key.is_none() {
                return Err(VaultError::Closed);
            }
            state.password.clone()
        };
        let sealed = sealed.ok_or_else(|| VaultError::Other("no password is saved".into()))?;
        self.unseal_as(PASSWORD, &sealed)
    }

    fn clear(&self) -> Result<(), VaultError> {
        self.close();
        // The password first: a key without it is harmless, the other way
        // round is unreadable.
        keychain::delete(keychain::PASSWORD)?;
        keychain::delete(keychain::KEY)?;
        Ok(())
    }
}
