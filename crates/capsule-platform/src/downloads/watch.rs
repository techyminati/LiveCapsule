// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The worker of the backends that watch the folder.

use super::folder::Folder;
use super::notify::Change;
use super::report::Reporter;
use capsule_core::{Downloaded, PlatformEvent};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

/// How often the sizes are read while there is a partial file.
const SAMPLE: Duration = Duration::from_millis(500);
/// Until another try at a folder that cannot be watched.
const RETRY: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Batch {
    pub changes: Vec<Change>,
    /// The system dropped some, so the folder has to be read again.
    pub lost: bool,
}

pub(super) trait Watcher {
    /// Sleeps until the folder changes, the switch is touched, or the timeout.
    fn wait(&mut self, timeout: Option<Duration>) -> io::Result<Batch>;
}

/// The files directly in `dir` and their sizes.
fn scan(dir: &Path) -> io::Result<Vec<(OsString, u64)>> {
    let entries = fs::read_dir(dir)?.filter_map(Result::ok);
    Ok(entries
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            meta.is_file().then(|| (entry.file_name(), meta.len()))
        })
        .collect())
}

pub(super) fn run<W: Watcher>(
    events: &Sender<PlatformEvent>,
    switched: &Receiver<bool>,
    mut open: impl FnMut() -> io::Result<(PathBuf, W)>,
) {
    let mut on = false;
    let mut reporter = Reporter::default();
    let mut folder = Folder::default();
    let mut watching: Option<(PathBuf, W)> = None;
    let mut sampled = Instant::now();
    let mut complained = false;
    loop {
        if !on {
            watching = None;
            folder.rescan(&[], Instant::now());
            if reporter.off().is_some_and(|e| events.send(e).is_err()) {
                return;
            }
            match switched.recv() {
                Ok(wanted) => on = wanted,
                Err(_) => return,
            }
            on = switched.try_iter().last().unwrap_or(on);
            continue;
        }
        if watching.is_none() {
            // Watched first and read after, so nothing falls between.
            let opened = open().and_then(|(dir, watcher)| Ok((scan(&dir)?, dir, watcher)));
            match opened {
                Ok((found, dir, watcher)) => {
                    folder.rescan(&found, Instant::now());
                    watching = Some((dir, watcher));
                }
                Err(error) => {
                    if !complained {
                        log::warn!("downloads are not shown: {error}");
                        complained = true;
                    }
                }
            }
        }
        let now = Instant::now();
        let (messages, held) = reporter.flush(now, folder.running(now));
        for message in messages {
            if events.send(message).is_err() {
                return;
            }
        }
        let Some((dir, watcher)) = watching.as_mut() else {
            // Sooner when a list is waiting to go out.
            match switched.recv_timeout(held.unwrap_or(RETRY)) {
                Ok(wanted) => on = wanted,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            continue;
        };
        let next_sample = (!folder.is_empty())
            .then(|| SAMPLE.saturating_sub(now.saturating_duration_since(sampled)));
        let timeout = next_sample.into_iter().chain(held).min();
        let batch = watcher.wait(timeout);

        loop {
            match switched.try_recv() {
                Ok(wanted) => on = wanted,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        if !on {
            continue;
        }
        let now = Instant::now();
        let batch = batch.and_then(|batch| {
            for change in batch.changes {
                match change {
                    Change::Created(file) => folder.created(file, now),
                    Change::Removed(file) => folder.removed(&file),
                    Change::Renamed(from, to) => {
                        if let Some(file) = folder.renamed(&from, to, now) {
                            reporter.finished(Downloaded {
                                name: file.to_string_lossy().into_owned(),
                                path: dir.join(file),
                            });
                        }
                    }
                }
            }
            if batch.lost {
                folder.rescan(&scan(dir)?, now);
            }
            Ok(())
        });
        if let Err(error) = batch {
            log::warn!("stopped watching the downloads: {error}");
            watching = None;
            folder.rescan(&[], now);
            // Not at once again: the folder may be gone for good.
            match switched.recv_timeout(SAMPLE) {
                Ok(wanted) => on = wanted,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            continue;
        }
        if now.saturating_duration_since(sampled) >= SAMPLE {
            sampled = now;
            let size = |file: &OsStr| {
                let meta = fs::metadata(dir.join(file)).ok()?;
                meta.is_file().then_some(meta.len())
            };
            folder.sample(size, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    /// Plays the browser: each wait does the next step on the real folder.
    struct Script {
        dir: PathBuf,
        step: u32,
    }

    impl Watcher for Script {
        fn wait(&mut self, timeout: Option<Duration>) -> io::Result<Batch> {
            let part = self.dir.join("a.crdownload");
            self.step += 1;
            let change = match self.step {
                1 => {
                    fs::write(part, "abc")?;
                    Some(Change::Created("a.crdownload".into()))
                }
                // Once the sizes have been read and the list sent.
                4 => {
                    fs::rename(part, self.dir.join("a"))?;
                    Some(Change::Renamed("a.crdownload".into(), "a".into()))
                }
                _ => None,
            };
            if change.is_none() {
                std::thread::sleep(timeout.unwrap_or(SAMPLE).min(SAMPLE));
            }
            Ok(Batch {
                changes: change.into_iter().collect(),
                lost: false,
            })
        }
    }

    #[test]
    fn reports_a_download_from_start_to_end() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("capsule-downloads-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let (events, received) = channel();
        let (switch, switched) = channel();
        switch.send(true).ok();
        let watched = dir.clone();
        let worker = std::thread::spawn(move || {
            run(&events, &switched, || {
                let script = Script {
                    dir: watched.clone(),
                    step: 0,
                };
                Ok((watched.clone(), script))
            })
        });
        let next = || received.recv_timeout(Duration::from_secs(10));
        let first = next();
        let second = next();
        let third = next();
        drop(switch);
        let _ = worker.join();
        fs::remove_dir_all(&dir)?;
        assert!(
            matches!(&first, Ok(PlatformEvent::Downloads(list)) if list.len() == 1 && list[0].received == 3),
            "{first:?}"
        );
        assert_eq!(second, Ok(PlatformEvent::Downloads(Vec::new())));
        let done = Downloaded {
            name: "a".into(),
            path: dir.join("a"),
        };
        assert_eq!(third, Ok(PlatformEvent::Downloaded(done)));
        Ok(())
    }
}
