// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The settings file. A missing or broken file gives defaults, and saving
//! replaces the file in one step so a crash cannot leave half of it.

use capsule_core::Settings;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

const FILE: &str = "settings.json";

/// Where this person's settings live.
pub fn path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(FILE))
}

#[cfg(target_os = "macos")]
fn config_dir() -> Option<PathBuf> {
    crate::paths::home().map(|h| h.join("Library/Application Support/LiveCapsule"))
}

#[cfg(windows)]
fn config_dir() -> Option<PathBuf> {
    crate::paths::absolute_env("APPDATA").map(|dir| dir.join("LiveCapsule"))
}

#[cfg(target_os = "linux")]
fn config_dir() -> Option<PathBuf> {
    crate::paths::xdg_config_home().map(|dir| dir.join("livecapsule"))
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn config_dir() -> Option<PathBuf> {
    None
}

/// Defaults when the file is missing or unreadable.
pub fn load() -> Settings {
    path().map_or_else(Settings::default, |path| load_from(&path))
}

pub fn save(settings: &Settings) -> Result<(), String> {
    let path = path().ok_or_else(|| "no per-user settings folder".to_string())?;
    save_to(&path, settings)
}

fn load_from(path: &Path) -> Settings {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                log::warn!("could not read {}: {error}", path.display());
            }
            Settings::default()
        }
    }
}

fn parse(text: &str) -> Settings {
    serde_json::from_str(text).unwrap_or_else(|error| {
        log::warn!("settings are not valid, using defaults: {error}");
        Settings::default()
    })
}

fn save_to(path: &Path, settings: &Settings) -> Result<(), String> {
    let folder = path
        .parent()
        .ok_or_else(|| "settings path has no folder".to_string())?;
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let mut text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    text.push('\n');
    write_whole(path, &text)
}

/// Replaces `path`, whose folder exists, in one step.
pub(crate) fn write_whole(path: &Path, text: &str) -> Result<(), String> {
    // Written beside the real file so the rename stays on one volume.
    let temp = path.with_extension("json.tmp");
    let written = File::create(&temp).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error.to_string());
    }
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        error.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use capsule_core::FaceSettings;

    #[test]
    fn missing_or_corrupt_text_gives_defaults() {
        assert_eq!(parse("{ not json"), Settings::default());
        assert_eq!(parse(""), Settings::default());
    }

    #[test]
    fn partial_file_keeps_defaults_for_missing_keys() {
        let settings = parse(r#"{"show_lens": false}"#);
        assert!(settings.show_island);
        assert!(!settings.show_lens);
        assert!(!settings.hide_when_idle);
        assert!(!settings.open_on_hover);
        assert!(!settings.update_automatically);
    }

    #[test]
    fn save_then_load_round_trips_and_leaves_no_temp_file() {
        let dir = crate::paths::test_dir("settings");
        let path = dir.join("nested").join(FILE);
        let settings = Settings {
            show_island: false,
            hide_when_idle: true,
            hide_in_fullscreen: false,
            open_on_hover: true,
            display: capsule_core::Display::Pointer,
            show_song_titles: false,
            show_downloads: false,
            show_meetings: true,
            check_for_updates: true,
            update_automatically: true,
            show_lens: false,
            face: FaceSettings {
                enabled: true,
                seconds: 8,
                ..FaceSettings::default()
            },
        };
        save_to(&path, &settings).expect("save");
        assert_eq!(load_from(&path), settings);
        assert!(!path.with_extension("json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_missing_file_gives_defaults() {
        let dir = crate::paths::test_dir("settings-missing");
        assert_eq!(load_from(&dir.join(FILE)), Settings::default());
        let _ = fs::remove_dir_all(&dir);
    }
}
