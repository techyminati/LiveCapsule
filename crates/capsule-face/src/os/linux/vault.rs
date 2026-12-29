// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! polkit says who is asking, and the keyring holds the key, or a file only this
//! account can read where there is no keyring.
//!
//! The polkit question is asked when the face unlock is set up, and after long
//! without an unlock. It does not keep other programs of the same user from
//! reading the key.

use super::secrets::{self, Store};
use crate::linux_pure::keys::{self, Keyring, Plan};
use crate::vault::{Secret, Vault, VaultError};
use std::{
    collections::HashMap,
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use zbus::{
    blocking::{connection::Builder, Connection},
    zvariant::Value,
};
use zeroize::Zeroizing;

const KEY_FILE: &str = "face.key";
/// Says that the key is in the keyring, so that a keyring which is away is not
/// mistaken for a first run.
const MARKER: &str = "face.keyring";

type Key = Zeroizing<Vec<u8>>;

#[derive(Default)]
struct System {
    key: Mutex<Option<Key>>,
    /// Held while a dialog is up, so that there is only ever one.
    opening: Mutex<()>,
}

pub fn system() -> Arc<dyn Vault> {
    Arc::new(System::default())
}

fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn other(what: &str, error: impl std::fmt::Display) -> VaultError {
    VaultError::Other(format!("{what}: {error}"))
}

/// Asks polkit about `action`, with its dialog. Waits as long as the person does.
fn check(bus: &Connection, action: &str) -> zbus::Result<(bool, bool, HashMap<String, String>)> {
    let name = bus
        .unique_name()
        .ok_or_else(|| zbus::Error::Failure("no bus name".into()))?;
    let subject = (
        "system-bus-name",
        HashMap::from([("name", Value::from(name.as_str()))]),
    );
    // Only trusted callers may pass details, so the dialog's text is the
    // action's own. 1 lets it ask.
    let details: HashMap<&str, &str> = HashMap::new();
    bus.call_method(
        Some("org.freedesktop.PolicyKit1"),
        "/org/freedesktop/PolicyKit1/Authority",
        Some("org.freedesktop.PolicyKit1.Authority"),
        "CheckAuthorization",
        &(subject, action, details, 1u32, ""),
    )?
    .body()
    .deserialize()
}

fn authorize() -> Result<(), VaultError> {
    let bus = Builder::system()
        .and_then(|b| b.build())
        .map_err(|e| other("system bus", e))?;
    let answer = check(&bus, keys::ACTION).or_else(|error| {
        if error.to_string().contains("is not registered") {
            check(&bus, keys::STOCK_ACTION)
        } else {
            Err(error)
        }
    });
    let (authorized, challenge, details) = answer.map_err(|e| other("polkit", e))?;
    if authorized {
        Ok(())
    } else if challenge && !details.contains_key("polkit.dismissed") {
        Err(VaultError::Other(
            "no polkit authentication agent is running".into(),
        ))
    } else {
        Err(VaultError::Refused)
    }
}

/// `$XDG_STATE_HOME/livecapsule`, or `~/.local/state/livecapsule`.
fn state_dir() -> Result<PathBuf, VaultError> {
    let absolute = |name: &str| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))
        .map(|dir| dir.join("livecapsule"))
        .ok_or_else(|| VaultError::Other("no home folder".into()))
}

/// Creates a file that only this account can read. Fails if it is there.
fn create(name: &str, bytes: &[u8]) -> Result<(), VaultError> {
    let dir = state_dir()?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| other("state folder", e))?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join(name))
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
        .map_err(|e| other("state file", e))
}

fn remove(name: &str) -> Result<(), VaultError> {
    match fs::remove_file(state_dir()?.join(name)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(other("state file", e)),
        _ => Ok(()),
    }
}

fn mark() -> Result<(), VaultError> {
    if state_dir()?.join(MARKER).exists() {
        return Ok(());
    }
    create(MARKER, b"")
}

fn whole(key: Key) -> Result<Key, VaultError> {
    if key.len() == keys::KEY_LEN {
        Ok(key)
    } else {
        Err(VaultError::Unreadable)
    }
}

fn new_key() -> Result<Key, VaultError> {
    let mut key = Zeroizing::new(vec![0; keys::KEY_LEN]);
    getrandom::fill(&mut key).map_err(|e| other("random numbers", e))?;
    Ok(key)
}

fn file_key() -> Result<Key, VaultError> {
    log::warn!("no keyring: the face unlock's key is kept in a file");
    let key = new_key()?;
    create(KEY_FILE, &key)?;
    Ok(key)
}

/// The key that is kept, or a new one the first time.
fn load() -> Result<Key, VaultError> {
    let dir = state_dir()?;
    match fs::read(dir.join(KEY_FILE)) {
        Ok(key) => return whole(Zeroizing::new(key)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(other("key file", e)),
    }
    let kept = dir.join(MARKER).exists();
    let store = Store::open();
    let found = match &store {
        Ok(store) => store.read(),
        Err(e) => Err(e.clone()),
    };
    let answer = match &found {
        Ok(Some(_)) => Keyring::Found,
        Ok(None) => Keyring::Missing,
        Err(e) => secrets::state(e),
    };
    match keys::plan(kept, answer) {
        Plan::UseKeyring => {
            let key = found.ok().flatten().ok_or(VaultError::Unreadable)?;
            mark()?;
            whole(key)
        }
        Plan::Create => {
            let store = store.map_err(|e| other("keyring", e))?;
            let key = new_key()?;
            // Read back: what cannot be fetched again must not seal anything.
            match store.write(&key).and_then(|()| store.read()) {
                Ok(Some(stored)) if *stored == *key => {
                    mark()?;
                    Ok(key)
                }
                Err(e) if secrets::state(&e) == Keyring::Refused => Err(VaultError::Refused),
                _ => file_key(),
            }
        }
        Plan::CreateFile => file_key(),
        Plan::Refuse => Err(VaultError::Refused),
        Plan::Wait => Err(VaultError::Other(
            "the keyring that holds the key is not available".into(),
        )),
        Plan::Lost => Err(VaultError::Unreadable),
    }
}

impl System {
    /// Loads the key once `proof` has passed, unless open already.
    fn open_after(&self, proof: impl FnOnce() -> Result<(), VaultError>) -> Result<(), VaultError> {
        let _one = hold(&self.opening);
        if self.is_open() {
            return Ok(());
        }
        proof()?;
        let key = load()?;
        *hold(&self.key) = Some(key);
        Ok(())
    }
}

impl Vault for System {
    fn is_open(&self) -> bool {
        hold(&self.key).is_some()
    }

    fn open(&self, reason: &str) -> Result<(), VaultError> {
        self.open_after(|| {
            log::debug!("asking to {reason}");
            authorize()
        })
    }

    fn reopen(&self) -> Result<(), VaultError> {
        self.open_after(|| Ok(()))
    }

    fn close(&self) {
        *hold(&self.key) = None;
    }

    fn seal(&self, bytes: &[u8]) -> Result<Vec<u8>, VaultError> {
        let key = hold(&self.key);
        let key = key.as_ref().ok_or(VaultError::Closed)?;
        keys::seal(key, bytes).ok_or_else(|| VaultError::Other("could not encrypt".into()))
    }

    fn unseal(&self, sealed: &[u8]) -> Result<Secret, VaultError> {
        let key = hold(&self.key);
        let key = key.as_ref().ok_or(VaultError::Closed)?;
        let mut plain = keys::unseal(key, sealed).ok_or(VaultError::Unreadable)?;
        Ok(Secret::new(std::mem::take(&mut *plain)))
    }

    fn ask_for_password(&self) -> Option<Secret> {
        None
    }

    fn has_password(&self) -> bool {
        false
    }

    fn save_password(&self, _password: &Secret) -> Result<(), VaultError> {
        Err(VaultError::Other("no password is kept on Linux".into()))
    }

    fn password(&self) -> Result<Secret, VaultError> {
        Err(VaultError::Other("no password is kept on Linux".into()))
    }

    fn clear(&self) -> Result<(), VaultError> {
        let _one = hold(&self.opening);
        self.close();
        remove(KEY_FILE)?;
        let deleted = Store::open().and_then(|store| store.delete());
        if state_dir()?.join(MARKER).exists() {
            deleted.map_err(|e| other("keyring", e))?;
        }
        remove(MARKER)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "shows a password dialog and writes to the real keyring"]
    fn keeps_a_key() {
        let vault = super::system();
        vault.open("test the face unlock").expect("open");
        let sealed = vault.seal(b"face").expect("seal");
        vault.close();
        vault.open("test again").expect("open again");
        assert_eq!(vault.unseal(&sealed).expect("unseal").bytes(), b"face");
        vault.clear().expect("clear");
    }
}
