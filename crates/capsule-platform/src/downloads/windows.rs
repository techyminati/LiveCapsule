// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Watches the download folder with ReadDirectoryChangesW.

use super::notify::{notify_information, pair, Change, Record};
use super::start;
use super::watch::{self, Batch, Watcher};
use capsule_core::PlatformEvent;
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_NOTIFY_ENUM_DIR, HANDLE, WAIT_FAILED, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_ACTION, FILE_ACTION_ADDED, FILE_ACTION_REMOVED,
    FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

/// In 32-bit words, which gives the alignment the records need.
const BUFFER: usize = 16 * 1024;

/// A handle that is closed when dropped.
struct Handle(HANDLE);

// SAFETY: events and files may be used and closed from any thread.
unsafe impl Send for Handle {}
// SAFETY: as above; the functions used on them are thread safe.
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open and owned here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn event(manual_reset: bool) -> io::Result<Handle> {
    // SAFETY: an unnamed event with default security.
    let event = unsafe { CreateEventW(None, manual_reset, false, PCWSTR::null()) };
    Ok(Handle(event?))
}

pub(super) fn spawn(events: Sender<PlatformEvent>, switched: Receiver<bool>) {
    let wake = match event(false) {
        Ok(wake) => Arc::new(wake),
        Err(error) => {
            log::warn!("downloads are not shown: {error}");
            return;
        }
    };
    let (forward, inbox) = channel();
    let poke = wake.clone();
    start("downloads-switch", move || {
        // SAFETY: the event stays open while this thread holds it.
        let set = || drop(unsafe { SetEvent(poke.0) });
        for on in switched {
            let sent = forward.send(on).is_ok();
            set();
            if !sent {
                return;
            }
        }
        drop(forward);
        set();
    });
    start("downloads", move || {
        watch::run(&events, &inbox, || {
            let dir = download_dir()?;
            let watch = Changes::new(&dir, wake.clone())?;
            Ok((dir, watch))
        });
    });
}

fn download_dir() -> io::Result<PathBuf> {
    // SAFETY: a known folder id, for the current user.
    let path = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: on success the string is NUL-terminated and ours to free.
    let dir = OsString::from_wide(unsafe { path.as_wide() });
    // SAFETY: allocated by the shell for the caller, and not used after this.
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    Ok(dir.into())
}

struct Changes {
    folder: Handle,
    done: Handle,
    wake: Arc<Handle>,
    /// The kernel writes into these two while `pending`, so both stay boxed.
    buffer: Box<[u32; BUFFER]>,
    overlapped: Box<OVERLAPPED>,
    pending: bool,
    /// The old name of a rename whose new name is in the next read.
    half: Option<OsString>,
}

impl Changes {
    fn new(dir: &Path, wake: Arc<Handle>) -> io::Result<Self> {
        let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a NUL-terminated path that outlives the call.
        let folder = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        }?;
        let folder = Handle(folder);
        let mut changes = Self {
            folder,
            done: event(true)?,
            wake,
            buffer: Box::new([0; BUFFER]),
            overlapped: Box::default(),
            pending: false,
            half: None,
        };
        // Changes are kept from the first request on, so ask before the folder
        // is read.
        changes.request()?;
        Ok(changes)
    }

    fn request(&mut self) -> io::Result<()> {
        *self.overlapped = OVERLAPPED {
            hEvent: self.done.0,
            ..Default::default()
        };
        // SAFETY: the buffer and the OVERLAPPED stay in place until the read is
        // over, which `drop` makes sure of. The call resets the event.
        unsafe {
            ReadDirectoryChangesW(
                self.folder.0,
                self.buffer.as_mut_ptr().cast(),
                size_of_val(&*self.buffer) as u32,
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME,
                None,
                Some(&mut *self.overlapped),
                None,
            )
        }?;
        self.pending = true;
        Ok(())
    }

    /// The records of the read that just ended. `None` if some were lost.
    fn take(&mut self) -> io::Result<Option<Vec<Record>>> {
        let mut length = 0;
        // SAFETY: the OVERLAPPED of the request on this handle, which is over.
        let read =
            unsafe { GetOverlappedResult(self.folder.0, &*self.overlapped, &mut length, false) };
        self.pending = false;
        // Too many changes to hold are told by this error, or by no bytes.
        match read {
            Err(error) if error.code() == ERROR_NOTIFY_ENUM_DIR.to_hresult() => length = 0,
            read => read?,
        }
        if length == 0 {
            self.half = None;
            return Ok(None);
        }
        let length = (length as usize).min(size_of_val(&*self.buffer));
        // SAFETY: the buffer's own bytes, no longer being written.
        let bytes = unsafe { std::slice::from_raw_parts(self.buffer.as_ptr().cast(), length) };
        // Renames come as two records in order, so one key serves them all.
        let mut records: Vec<Record> = self
            .half
            .take()
            .map(|n| Record::From(0, n))
            .into_iter()
            .collect();
        for (action, name) in notify_information(bytes) {
            let name = OsString::from_wide(&name);
            match FILE_ACTION(action) {
                FILE_ACTION_ADDED => records.push(Record::Whole(Change::Created(name))),
                FILE_ACTION_REMOVED => records.push(Record::Whole(Change::Removed(name))),
                FILE_ACTION_RENAMED_OLD_NAME => records.push(Record::From(0, name)),
                FILE_ACTION_RENAMED_NEW_NAME => records.push(Record::To(0, name)),
                _ => {}
            }
        }
        if matches!(records.last(), Some(Record::From(..))) {
            if let Some(Record::From(_, name)) = records.pop() {
                self.half = Some(name);
            }
        }
        Ok(Some(records))
    }
}

impl Watcher for Changes {
    fn wait(&mut self, timeout: Option<Duration>) -> io::Result<Batch> {
        if !self.pending {
            self.request()?;
        }
        // Rounded up, so a short wait does not turn into a spin.
        let ms = timeout.map_or(INFINITE, |t| {
            u32::try_from(t.as_micros().div_ceil(1000))
                .map_or(INFINITE - 1, |ms| ms.min(INFINITE - 1))
        });
        // SAFETY: two open events.
        let woke = unsafe { WaitForMultipleObjects(&[self.done.0, self.wake.0], false, ms) };
        if woke == WAIT_FAILED {
            return Err(io::Error::last_os_error());
        }
        let mut batch = Batch::default();
        if woke == WAIT_OBJECT_0 {
            match self.take()? {
                Some(records) => batch.changes = pair(records),
                None => batch.lost = true,
            }
            // At once, so little is missed while the changes are handled.
            self.request()?;
        }
        Ok(batch)
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        if !self.pending {
            return;
        }
        let mut length = 0;
        // SAFETY: cancels this handle's own request and waits for it to end, so
        // the kernel is done with the buffer before it is freed.
        unsafe {
            let _ = CancelIoEx(self.folder.0, Some(&*self.overlapped));
            let _ = GetOverlappedResult(self.folder.0, &*self.overlapped, &mut length, true);
        }
    }
}
