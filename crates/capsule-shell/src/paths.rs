// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Per-user folders. Each returns `None` instead of guessing when the
//! environment does not name one.

use std::env;
use std::ffi::OsString;
use std::path::PathBuf;

/// An environment variable that holds an absolute path. The XDG spec says
/// relative values must be ignored.
pub fn absolute_env(name: &str) -> Option<PathBuf> {
    absolute(env::var_os(name))
}

fn absolute(value: Option<OsString>) -> Option<PathBuf> {
    value
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

#[cfg(unix)]
pub fn home() -> Option<PathBuf> {
    absolute_env("HOME")
}

/// `$XDG_CONFIG_HOME`, or `~/.config`.
#[cfg(target_os = "linux")]
pub fn xdg_config_home() -> Option<PathBuf> {
    absolute_env("XDG_CONFIG_HOME").or_else(|| home().map(|h| h.join(".config")))
}

#[cfg(test)]
pub fn test_dir(name: &str) -> PathBuf {
    let dir = env::temp_dir().join(format!("capsule-shell-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("test folder");
    dir
}
