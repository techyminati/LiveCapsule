// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Only one copy runs at a time. The lock belongs to the open file, so the
//! operating system releases it even if the process crashes.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Held for the life of the process.
pub struct Guard {
    _lock: Option<File>,
}

/// `None` when another copy is already running, and still is after `patience`.
pub fn acquire(patience: Duration) -> Option<Guard> {
    let start = Instant::now();
    loop {
        let guard = try_acquire();
        if guard.is_some() || start.elapsed() >= patience {
            return guard;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn try_acquire() -> Option<Guard> {
    match lock_path() {
        Some(path) => acquire_at(&path),
        None => {
            log::warn!("no per-user runtime folder; starting without the single-copy lock");
            Some(Guard { _lock: None })
        }
    }
}

fn acquire_at(path: &Path) -> Option<Guard> {
    let unlocked = Guard { _lock: None };
    if let Some(folder) = path.parent() {
        if let Err(error) = fs::create_dir_all(folder) {
            log::warn!("could not create {}: {error}", folder.display());
            return Some(unlocked);
        }
    }
    let file = match OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
    {
        Ok(file) => file,
        Err(error) => {
            log::warn!("could not open lock {}: {error}", path.display());
            return Some(unlocked);
        }
    };
    match file.try_lock() {
        Ok(()) => Some(Guard { _lock: Some(file) }),
        Err(TryLockError::WouldBlock) => None,
        Err(TryLockError::Error(error)) => {
            log::warn!("could not lock {}: {error}", path.display());
            Some(unlocked)
        }
    }
}

#[cfg(target_os = "linux")]
fn lock_path() -> Option<PathBuf> {
    // The runtime folder is per user and cleared at logout, which is what a
    // lock should be. Fall back to the cache folder when it is not set.
    let folder = crate::paths::absolute_env("XDG_RUNTIME_DIR").or_else(|| {
        crate::paths::absolute_env("XDG_CACHE_HOME")
            .or_else(|| crate::paths::home().map(|h| h.join(".cache")))
            .map(|cache| cache.join("livecapsule"))
    })?;
    Some(folder.join("livecapsule.lock"))
}

#[cfg(target_os = "macos")]
fn lock_path() -> Option<PathBuf> {
    crate::paths::home().map(|h| h.join("Library/Caches/LiveCapsule/instance.lock"))
}

#[cfg(windows)]
fn lock_path() -> Option<PathBuf> {
    crate::paths::absolute_env("LOCALAPPDATA")
        .map(|dir| dir.join("LiveCapsule").join("instance.lock"))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn lock_path() -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_holder_is_refused_until_the_first_is_dropped() {
        let dir = crate::paths::test_dir("instance");
        let path = dir.join("instance.lock");
        let first = acquire_at(&path);
        assert!(first.is_some());
        assert!(acquire_at(&path).is_none());
        drop(first);
        // A program that another test starts right now holds a copy of the lock
        // until it runs.
        let free = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            acquire_at(&path).is_some()
        });
        assert!(free);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unusable_lock_path_still_starts() {
        let dir = crate::paths::test_dir("instance-blocked");
        let blocker = dir.join("file");
        fs::write(&blocker, b"").expect("blocker");
        assert!(acquire_at(&blocker.join("instance.lock")).is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}
