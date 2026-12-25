// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What is known of the downloads whose progress browsers publish, on macOS.

use super::names::{is_placeholder, split_partial};
use capsule_core::{Download, Downloaded};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Browsers take a progress away when they are done with it. One left in place
/// while full for this long is done too.
const LINGERING: Duration = Duration::from_secs(2);

/// One published progress, as it reads at some moment.
#[derive(Debug, Clone, Default)]
pub(super) struct Snapshot {
    /// The published file, which may still be the partial one.
    pub path: Option<PathBuf>,
    /// Copies, uploads and the rest are published the same way.
    pub downloading: bool,
    pub completed: i64,
    pub total: i64,
    pub cancelled: bool,
}

impl Snapshot {
    /// A cancelled or failed download, and a browser that quit, leave the count
    /// short. One of unknown size cannot be told apart, so it is never full.
    fn full(&self) -> bool {
        !self.cancelled && self.total > 0 && self.completed >= self.total
    }

    /// The name and place the file will have, which need no look at the folder.
    fn target(&self) -> Option<(String, PathBuf)> {
        let path = self.path.as_deref()?;
        let name = path.file_name()?.to_string_lossy();
        let Some((stem, _)) = split_partial(&name) else {
            return Some((name.into_owned(), path.to_path_buf()));
        };
        let folder = path.parent().unwrap_or(Path::new(""));
        (!is_placeholder(stem)).then(|| (stem.to_string(), folder.join(stem)))
    }
}

struct Item {
    key: u64,
    last: Snapshot,
    full_since: Option<Instant>,
    /// Reported as done while still published.
    over: bool,
}

#[derive(Default)]
pub(super) struct Published {
    /// Oldest first.
    items: Vec<Item>,
}

impl Published {
    pub(super) fn add(&mut self, key: u64, last: Snapshot) {
        self.items.push(Item {
            key,
            last,
            full_since: None,
            over: false,
        });
    }

    pub(super) fn update(&mut self, key: u64, last: Snapshot, now: Instant) -> Option<Downloaded> {
        let item = self.items.iter_mut().find(|item| item.key == key)?;
        item.last = last;
        if !item.last.full() {
            item.full_since = None;
            return None;
        }
        let since = *item.full_since.get_or_insert(now);
        if item.over || now.saturating_duration_since(since) < LINGERING {
            return None;
        }
        item.over = true;
        done(&item.last)
    }

    /// The browser took the progress away, which last read as `last`.
    pub(super) fn remove(&mut self, key: u64, last: &Snapshot) -> Option<Downloaded> {
        let at = self.items.iter().position(|item| item.key == key)?;
        let item = self.items.remove(at);
        (!item.over && last.full()).then(|| done(last)).flatten()
    }

    pub(super) fn clear(&mut self) {
        self.items.clear();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn running(&self) -> Vec<Download> {
        let running = self
            .items
            .iter()
            .filter(|item| item.last.downloading && !item.last.cancelled && !item.over);
        running
            .map(|item| {
                let total = u64::try_from(item.last.total).ok().filter(|&t| t > 0);
                let received = u64::try_from(item.last.completed).unwrap_or(0);
                Download {
                    id: item.key.to_string(),
                    name: item.last.target().map(|(name, _)| name).unwrap_or_default(),
                    received: total.map_or(received, |total| received.min(total)),
                    total,
                }
            })
            .collect()
    }
}

fn done(last: &Snapshot) -> Option<Downloaded> {
    let (name, path) = last.target().filter(|_| last.downloading)?;
    Some(Downloaded { name, path })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(name: &str, completed: i64, total: i64) -> Snapshot {
        Snapshot {
            path: Some(Path::new("/d").join(name)),
            downloading: true,
            completed,
            total,
            cancelled: false,
        }
    }

    fn done_as(name: &str) -> Option<Downloaded> {
        Some(Downloaded {
            name: name.into(),
            path: Path::new("/d").join(name),
        })
    }

    #[test]
    fn lists_downloads_under_their_final_names() {
        let mut published = Published::default();
        published.add(1, snapshot("a.zip.download", 4, 10));
        published.add(2, snapshot("Unconfirmed 12.crdownload", 7, -1));
        let mut upload = snapshot("b", 1, 2);
        upload.downloading = false;
        published.add(3, upload);
        let listed = published.running();
        assert_eq!(listed.len(), 2);
        assert_eq!(
            (listed[0].name.as_str(), listed[0].total),
            ("a.zip", Some(10))
        );
        assert_eq!((listed[1].name.as_str(), listed[1].total), ("", None));
        assert_eq!(listed[1].received, 7);
    }

    #[test]
    fn a_full_count_is_a_finished_download() {
        let mut published = Published::default();
        published.add(1, snapshot("a.zip.crdownload", 0, 10));
        let last = snapshot("a.zip.crdownload", 10, 10);
        assert_eq!(published.remove(1, &last), done_as("a.zip"));
        assert!(published.is_empty());
    }

    #[test]
    fn anything_else_is_not() {
        let mut cancelled = snapshot("a", 10, 10);
        cancelled.cancelled = true;
        for last in [
            snapshot("a", 9, 10),
            snapshot("a", 900, -1),
            snapshot("a", 0, 0),
            snapshot("Unconfirmed 1.crdownload", 10, 10),
            cancelled,
        ] {
            let mut published = Published::default();
            published.add(1, snapshot("a", 0, 10));
            assert_eq!(published.remove(1, &last), None, "{last:?}");
            assert!(published.is_empty());
        }
    }

    #[test]
    fn a_full_progress_left_in_place_finishes_once() {
        let (mut published, start) = (Published::default(), Instant::now());
        let full = snapshot("a", 10, 10);
        published.add(1, full.clone());
        assert_eq!(published.update(1, full.clone(), start), None);
        let later = start + LINGERING;
        assert_eq!(published.update(1, full.clone(), later), done_as("a"));
        assert!(published.running().is_empty());
        assert_eq!(published.update(1, full.clone(), later + LINGERING), None);
        assert_eq!(published.remove(1, &full), None);
    }
}
