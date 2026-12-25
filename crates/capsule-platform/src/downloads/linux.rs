// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Watches the download folder with inotify.

use super::folder::user_download_dir;
use super::notify::{inotify, is_split, pair, Change, Record};
use super::start;
use super::watch::{self, Batch, Watcher};
use capsule_core::PlatformEvent;
use std::ffi::{CString, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

/// How long the second half of a rename is waited for.
const OTHER_HALF_MS: i32 = 10;

pub(super) fn spawn(events: Sender<PlatformEvent>, switched: Receiver<bool>) {
    // SAFETY: eventfd takes only a count and flags.
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if fd < 0 {
        let error = io::Error::last_os_error();
        log::warn!("downloads are not shown: {error}");
        return;
    }
    // SAFETY: fd was just created and nothing else owns it.
    let wake = Arc::new(unsafe { File::from_raw_fd(fd) });
    let (forward, inbox) = channel();
    let poke = wake.clone();
    start("downloads-switch", move || {
        for on in switched {
            let sent = forward.send(on).is_ok();
            // Fails only when the counter is full, which wakes just as well.
            let _ = (&*poke).write(&1u64.to_ne_bytes());
            if !sent {
                return;
            }
        }
        drop(forward);
        let _ = (&*poke).write(&1u64.to_ne_bytes());
    });
    start("downloads", move || {
        watch::run(&events, &inbox, || {
            let dir = download_dir()?;
            let watch = Inotify::new(&dir, wake.clone())?;
            Ok((dir, watch))
        });
    });
}

/// `XDG_DOWNLOAD_DIR` as the desktop wrote it down, else `~/Downloads`.
fn download_dir() -> io::Result<PathBuf> {
    let home = std::env::var("HOME")
        .map_err(|_| io::Error::new(io::ErrorKind::NotFound, "there is no home folder"))?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        // The XDG spec says relative values must be ignored.
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| Path::new(&home).join(".config"));
    let named = fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| user_download_dir(&text, &home));
    Ok(named.map_or_else(|| Path::new(&home).join("Downloads"), PathBuf::from))
}

struct Inotify {
    events: File,
    wake: Arc<File>,
}

impl Inotify {
    fn new(dir: &Path, wake: Arc<File>) -> io::Result<Self> {
        // SAFETY: inotify_init1 takes only flags.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd was just created and nothing else owns it.
        let events = unsafe { File::from_raw_fd(fd) };
        let path = CString::new(dir.as_os_str().as_bytes())?;
        let mask = libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_MOVED_FROM
            | libc::IN_MOVED_TO
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF
            | libc::IN_ONLYDIR;
        // SAFETY: the descriptor is open and path is a NUL-terminated string.
        if unsafe { libc::inotify_add_watch(events.as_raw_fd(), path.as_ptr(), mask) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { events, wake })
    }

    /// Reads all that is queued.
    fn drain(&mut self, records: &mut Vec<Record>, lost: &mut bool) -> io::Result<()> {
        let mut buffer = [0; 4096];
        loop {
            let read = match self.events.read(&mut buffer) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            for (mask, cookie, name) in inotify(&buffer[..read]) {
                if mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED) != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "the download folder was moved or removed",
                    ));
                }
                *lost |= mask & libc::IN_Q_OVERFLOW != 0;
                if mask & libc::IN_ISDIR != 0 || name.is_empty() {
                    continue;
                }
                let name = OsString::from_vec(name.to_vec());
                if mask & libc::IN_CREATE != 0 {
                    records.push(Record::Whole(Change::Created(name)));
                } else if mask & libc::IN_DELETE != 0 {
                    records.push(Record::Whole(Change::Removed(name)));
                } else if mask & libc::IN_MOVED_FROM != 0 {
                    records.push(Record::From(cookie, name));
                } else if mask & libc::IN_MOVED_TO != 0 {
                    records.push(Record::To(cookie, name));
                }
            }
        }
    }
}

impl Watcher for Inotify {
    fn wait(&mut self, timeout: Option<Duration>) -> io::Result<Batch> {
        // Rounded up, so a short wait does not turn into a spin.
        let ms = timeout.map_or(-1, |t| {
            i32::try_from(t.as_micros().div_ceil(1000)).unwrap_or(i32::MAX)
        });
        poll([self.events.as_raw_fd(), self.wake.as_raw_fd()], ms)?;
        // Empties the counter, or finds it empty.
        let _ = (&*self.wake).read(&mut [0; 8]);
        let (mut records, mut lost) = (Vec::new(), false);
        self.drain(&mut records, &mut lost)?;
        if is_split(&records) {
            // A negative descriptor is skipped.
            poll([self.events.as_raw_fd(), -1], OTHER_HALF_MS)?;
            self.drain(&mut records, &mut lost)?;
        }
        Ok(Batch {
            changes: pair(records),
            lost,
        })
    }
}

fn poll(fds: [RawFd; 2], ms: i32) -> io::Result<()> {
    let mut polls = fds.map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    // SAFETY: two initialised pollfds, matching the count of 2.
    if unsafe { libc::poll(polls.as_mut_ptr(), 2, ms) } < 0 {
        let error = io::Error::last_os_error();
        // An early return only costs another look.
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}
