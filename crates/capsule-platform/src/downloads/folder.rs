// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The partial files in the Downloads folder, on Windows and Linux.

use super::names::{is_placeholder, split_partial};
use capsule_core::Download;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::time::{Duration, Instant};

/// A partial file that has not grown for this long is paused or abandoned.
const STALLED: Duration = Duration::from_secs(60);
/// How many new files are remembered to name Firefox's partial files after.
const REMEMBERED: usize = 32;

struct Part {
    id: u64,
    file: OsString,
    /// The name the file will have, once known.
    name: String,
    /// `None` until first read.
    size: Option<u64>,
    grew: Instant,
    /// Appeared or grew while watched. The others are leftovers.
    live: bool,
}

#[derive(Default)]
pub(super) struct Folder {
    /// Oldest first.
    parts: Vec<Part>,
    /// Other files that appeared, newest last.
    fresh: Vec<OsString>,
    ids: u64,
}

fn is_partial(file: &OsStr) -> bool {
    split_partial(&file.to_string_lossy()).is_some()
}

impl Folder {
    pub(super) fn created(&mut self, file: OsString, now: Instant) {
        if !is_partial(&file) {
            self.fresh.retain(|f| *f != file);
            self.fresh.push(file);
            if self.fresh.len() > REMEMBERED {
                self.fresh.remove(0);
            }
        } else if let Some(part) = self.parts.iter_mut().find(|p| p.file == file) {
            (part.live, part.grew) = (true, now);
        } else {
            self.add(file, None, true, now);
        }
    }

    fn add(&mut self, file: OsString, size: Option<u64>, live: bool, now: Instant) {
        self.ids += 1;
        self.parts.push(Part {
            id: self.ids,
            file,
            name: String::new(),
            size,
            grew: now,
            live,
        });
    }

    /// A deleted partial file is a cancelled download.
    pub(super) fn removed(&mut self, file: &OsStr) {
        self.parts.retain(|p| p.file != file);
        self.fresh.retain(|f| f != file);
    }

    /// Returns the file's new name if this finished a download.
    pub(super) fn renamed(&mut self, from: &OsStr, to: OsString, now: Instant) -> Option<OsString> {
        let Some(at) = self.parts.iter().position(|p| p.file == from) else {
            // Chrome starts under a temporary name, then renames.
            self.fresh.retain(|f| f != from);
            self.removed(&to);
            self.created(to, now);
            return None;
        };
        let mut part = self.parts.remove(at);
        self.removed(&to);
        if is_partial(&to) {
            part.file = to;
            part.name.clear();
            // Keeps the list oldest first.
            let at = self.parts.partition_point(|p| p.id < part.id);
            self.parts.insert(at, part);
            return None;
        }
        // A hidden name is a browser's scratch file, not a result. A leftover
        // renamed by hand was not a download.
        (part.live && !to.to_string_lossy().starts_with('.')).then_some(to)
    }

    /// Takes the folder as it is, when watching starts or events were lost.
    pub(super) fn rescan(&mut self, found: &[(OsString, u64)], now: Instant) {
        self.parts
            .retain(|p| found.iter().any(|(file, _)| *file == p.file));
        self.fresh.clear();
        for (file, size) in found {
            if is_partial(file) && !self.parts.iter().any(|p| p.file == *file) {
                self.add(file.clone(), Some(*size), false, now);
            }
        }
    }

    /// Reads the sizes. `size` is `None` for anything that is not a file there.
    pub(super) fn sample(&mut self, size: impl Fn(&OsStr) -> Option<u64>, now: Instant) {
        for at in 0..self.parts.len() {
            // A file that is gone may have been renamed, which an event will say.
            let Some(read) = size(&self.parts[at].file) else {
                continue;
            };
            let part = &mut self.parts[at];
            if part.size.is_some_and(|before| read > before) {
                (part.live, part.grew) = (true, now);
            }
            part.size = Some(read);
            if part.name.is_empty() {
                self.parts[at].name = self.name_of(&self.parts[at].file, &size);
            }
        }
    }

    /// Empty while the browser has not told.
    fn name_of(&self, file: &OsStr, size: &impl Fn(&OsStr) -> Option<u64>) -> String {
        let file = file.to_string_lossy();
        let Some((stem, suffix)) = split_partial(&file) else {
            return String::new();
        };
        if is_placeholder(stem) {
            return String::new();
        }
        if suffix != ".part" || size(OsStr::new(stem)).is_some() {
            return stem.to_string();
        }
        // Firefox may give the partial file a random name. The empty file it
        // makes beside it has the real one, and the same extension.
        let extension = Path::new(stem).extension();
        let mut beside = self.fresh.iter().filter(|f| {
            Path::new(f).extension() == extension
                && size(f) == Some(0)
                && !self.parts.iter().any(|p| f.to_str() == Some(&p.name))
        });
        match (beside.next(), beside.next()) {
            (Some(only), None) => only.to_string_lossy().into_owned(),
            _ => String::new(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub(super) fn running(&self, now: Instant) -> Vec<Download> {
        let growing = self
            .parts
            .iter()
            .filter(|p| p.live && now.saturating_duration_since(p.grew) < STALLED);
        growing
            .filter_map(|part| {
                Some(Download {
                    id: part.id.to_string(),
                    name: part.name.clone(),
                    received: part.size?,
                    total: None,
                })
            })
            .collect()
    }
}

/// The download folder named in the text of `user-dirs.dirs`.
#[cfg_attr(windows, allow(dead_code))]
pub(super) fn user_download_dir(text: &str, home: &str) -> Option<String> {
    let value = text.lines().rev().find_map(|line| {
        line.trim()
            .strip_prefix("XDG_DOWNLOAD_DIR=")?
            .strip_prefix('"')?
            .strip_suffix('"')
    })?;
    // The value is written as for a shell, with these two forms of a path.
    let dir = match value.strip_prefix("$HOME") {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
        _ => value.to_string(),
    };
    let dir = dir.replace('\\', "");
    // The home folder itself means there is no download folder.
    let real = dir.starts_with('/') && dir.trim_end_matches('/') != home.trim_end_matches('/');
    real.then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const SECOND: Duration = Duration::from_secs(1);

    fn sample(folder: &mut Folder, files: &[(&str, u64)], now: Instant) {
        let files: HashMap<&OsStr, u64> = files
            .iter()
            .map(|&(name, size)| (OsStr::new(name), size))
            .collect();
        folder.sample(|file| files.get(file).copied(), now);
    }

    fn listed(folder: &Folder, now: Instant) -> Vec<(String, u64)> {
        let running = folder.running(now);
        running.into_iter().map(|d| (d.name, d.received)).collect()
    }

    fn rename(folder: &mut Folder, from: &str, to: &str, now: Instant) -> Option<OsString> {
        folder.renamed(OsStr::new(from), to.into(), now)
    }

    #[test]
    fn follows_chrome_from_a_temporary_name_to_the_end() {
        let (mut folder, now) = (Folder::default(), Instant::now());
        folder.created(".com.google.Chrome.x".into(), now);
        let unnamed = "Unconfirmed 5.crdownload";
        assert_eq!(
            rename(&mut folder, ".com.google.Chrome.x", unnamed, now),
            None
        );
        sample(&mut folder, &[(unnamed, 10)], now);
        assert_eq!(listed(&folder, now), [(String::new(), 10)]);
        let id = folder.running(now)[0].id.clone();
        assert_eq!(rename(&mut folder, unnamed, "a.zip.crdownload", now), None);
        sample(&mut folder, &[("a.zip.crdownload", 20)], now);
        assert_eq!(listed(&folder, now), [("a.zip".to_string(), 20)]);
        assert_eq!(folder.running(now)[0].id, id);
        let done = rename(&mut folder, "a.zip.crdownload", "a.zip", now);
        assert_eq!(done, Some("a.zip".into()));
        assert!(folder.is_empty());
    }

    #[test]
    fn a_deleted_partial_file_is_not_finished() {
        let (mut folder, now) = (Folder::default(), Instant::now());
        folder.created("a.crdownload".into(), now);
        folder.removed(OsStr::new("a.crdownload"));
        assert!(folder.is_empty());
        assert_eq!(rename(&mut folder, "a.crdownload", "a", now), None);
    }

    #[test]
    fn leftovers_count_only_once_they_grow() {
        let (mut folder, start) = (Folder::default(), Instant::now());
        let found = [("old.crdownload".into(), 5), ("song.mp3".into(), 9)];
        folder.rescan(&found, start);
        sample(&mut folder, &[("old.crdownload", 5)], start);
        assert!(folder.running(start).is_empty());
        assert_eq!(rename(&mut folder, "old.crdownload", "old", start), None);
        folder.rescan(&found, start);
        sample(&mut folder, &[("old.crdownload", 6)], start + SECOND);
        assert_eq!(listed(&folder, start + SECOND), [("old".to_string(), 6)]);
    }

    #[test]
    fn drops_a_stalled_download_until_it_grows() {
        let (mut folder, start) = (Folder::default(), Instant::now());
        folder.created("a.crdownload".into(), start);
        sample(&mut folder, &[("a.crdownload", 1)], start);
        let late = start + STALLED;
        sample(&mut folder, &[("a.crdownload", 1)], late);
        assert!(folder.running(late).is_empty());
        sample(&mut folder, &[("a.crdownload", 2)], late + SECOND);
        assert_eq!(listed(&folder, late + SECOND), [("a".to_string(), 2)]);
    }

    #[test]
    fn keeps_a_file_that_a_rename_event_has_yet_to_explain() {
        let (mut folder, now) = (Folder::default(), Instant::now());
        folder.created("a.crdownload".into(), now);
        sample(&mut folder, &[("a.crdownload", 1)], now);
        sample(&mut folder, &[("a", 2)], now);
        assert_eq!(
            rename(&mut folder, "a.crdownload", "a", now),
            Some("a".into())
        );
    }

    #[test]
    fn rescanning_forgets_what_is_gone() {
        let (mut folder, now) = (Folder::default(), Instant::now());
        folder.created("a.crdownload".into(), now);
        folder.created("b.crdownload".into(), now);
        folder.rescan(&[("b.crdownload".into(), 3)], now);
        sample(&mut folder, &[("b.crdownload", 3)], now);
        assert_eq!(listed(&folder, now), [("b".to_string(), 3)]);
    }

    #[test]
    fn names_firefox_downloads_after_the_empty_file_beside_them() {
        let (mut folder, now) = (Folder::default(), Instant::now());
        folder.created("video.mp4".into(), now);
        folder.created("Xk3f9aQz.mp4.part".into(), now);
        folder.created("b.iso.part".into(), now);
        let files = [
            ("video.mp4", 0),
            ("Xk3f9aQz.mp4.part", 4),
            ("b.iso", 0),
            ("b.iso.part", 5),
        ];
        sample(&mut folder, &files, now);
        let names = [("video.mp4".to_string(), 4), ("b.iso".to_string(), 5)];
        assert_eq!(listed(&folder, now), names);
        let done = rename(&mut folder, "Xk3f9aQz.mp4.part", "video.mp4", now);
        assert_eq!(done, Some("video.mp4".into()));
    }

    #[test]
    fn does_not_guess_a_name_between_two() {
        let (mut folder, now) = (Folder::default(), Instant::now());
        folder.created("one.mp4".into(), now);
        folder.created("two.mp4".into(), now);
        folder.created("Xk3f9aQz.mp4.part".into(), now);
        let files = [("one.mp4", 0), ("two.mp4", 0), ("Xk3f9aQz.mp4.part", 4)];
        sample(&mut folder, &files, now);
        assert_eq!(listed(&folder, now), [(String::new(), 4)]);
    }

    #[test]
    fn reads_the_download_folder_from_user_dirs() {
        let dir = |text| user_download_dir(text, "/home/a");
        assert_eq!(
            dir("# c\nXDG_DOWNLOAD_DIR=\"$HOME/Pobrane\"\n").as_deref(),
            Some("/home/a/Pobrane")
        );
        assert_eq!(
            dir("XDG_DOWNLOAD_DIR=\"/data/dl\"").as_deref(),
            Some("/data/dl")
        );
        for none in [
            "",
            "XDG_DOWNLOAD_DIR=\"$HOME/\"",
            "XDG_DOWNLOAD_DIR=\"$HOME\"",
            "XDG_DOWNLOAD_DIR=\"relative\"",
            "XDG_DOWNLOAD_DIR=\"$HOMEX/y\"",
        ] {
            assert_eq!(dir(none), None, "{none}");
        }
    }
}
