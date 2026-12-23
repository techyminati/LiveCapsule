// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Whether an app is using the microphone or the camera.
//!
//! The microphone is followed by the `audio` module, which owns the `pactl`
//! subscription. The camera is followed here: inotify says when a video device
//! is opened or closed, and `/proc` says who holds it.

use crate::linux_sound::camera_streaming;
use capsule_core::{PlatformEvent, Privacy};
use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{mpsc::Sender, Mutex, PoisonError},
    thread,
    time::Duration,
};

const DEBOUNCE: Duration = Duration::from_millis(300);
/// Media servers open cameras to probe them, so their holding one proves nothing.
/// The kernel truncates process names to 15 bytes.
const SERVERS: [&str; 3] = ["pipewire", "wireplumber", "pipewire-media-"];

#[derive(Default)]
struct State {
    microphone: Option<bool>,
    camera: Option<bool>,
    sent: Option<Privacy>,
}

static STATE: Mutex<State> = Mutex::new(State {
    microphone: None,
    camera: None,
    sent: None,
});

/// Sends once both halves are known, then on change. False when nobody listens.
fn report(events: &Sender<PlatformEvent>, update: impl FnOnce(&mut State)) -> bool {
    // Held while sending, so events leave in the order the state changed.
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    update(&mut state);
    let (Some(microphone), Some(camera)) = (state.microphone, state.camera) else {
        return true;
    };
    let now = Privacy { microphone, camera };
    if state.sent == Some(now) {
        return true;
    }
    state.sent = Some(now);
    events.send(PlatformEvent::Privacy(now)).is_ok()
}

pub(super) fn set_microphone(events: &Sender<PlatformEvent>, used: bool) -> bool {
    report(events, |state| state.microphone = Some(used))
}

fn set_camera(events: &Sender<PlatformEvent>, used: bool) -> bool {
    report(events, |state| state.camera = Some(used))
}

pub fn spawn(events: Sender<PlatformEvent>) {
    thread::spawn(move || {
        if let Err(error) = watch_camera(&events) {
            log::warn!("cannot watch cameras: {error}");
            set_camera(&events, false);
        }
    });
}

/// Returns `Ok` when nobody listens any more.
fn watch_camera(events: &Sender<PlatformEvent>) -> io::Result<()> {
    // SAFETY: inotify_init1 takes only flags.
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd was just created and nothing else owns it.
    let mut inotify = unsafe { File::from_raw_fd(fd) };
    // Cameras come and go with USB, and udev grants access just after creating them.
    add_watch(
        &inotify,
        Path::new("/dev"),
        libc::IN_CREATE | libc::IN_DELETE | libc::IN_ATTRIB,
    )?;
    let mut buffer = [0; 4096];
    loop {
        // Adding a watch that exists is harmless; removed devices drop theirs.
        for device in video_devices() {
            let mask = libc::IN_OPEN | libc::IN_CLOSE_WRITE | libc::IN_CLOSE_NOWRITE;
            if let Err(error) = add_watch(&inotify, &device, mask) {
                log::debug!("cannot watch {}: {error}", device.display());
            }
        }
        if !set_camera(events, camera_in_use()) {
            return Ok(());
        }
        wait_readable(&inotify)?;
        thread::sleep(DEBOUNCE);
        // What happened does not matter, only that the holders may have changed.
        loop {
            match inotify.read(&mut buffer) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

fn add_watch(inotify: &File, path: &Path, mask: u32) -> io::Result<()> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: the descriptor is open and path is a NUL-terminated string.
    let watch = unsafe { libc::inotify_add_watch(inotify.as_raw_fd(), path.as_ptr(), mask) };
    if watch < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn wait_readable(file: &File) -> io::Result<()> {
    let mut poll = libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: poll points at one initialised pollfd, matching the count of 1.
        if unsafe { libc::poll(&mut poll, 1, -1) } >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn is_video(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_bytes().starts_with(b"video"))
        && path.parent() == Some(Path::new("/dev"))
}

fn video_devices() -> impl Iterator<Item = PathBuf> {
    fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| is_video(path))
}

/// Looks for open video devices among the processes this user may inspect.
fn camera_in_use() -> bool {
    if video_devices().next().is_none() {
        return false;
    }
    let mut held_by_server = false;
    for process in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let dir = process.path();
        let holds = fs::read_dir(dir.join("fd"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|fd| fs::read_link(fd.path()).is_ok_and(|target| is_video(&target)));
        if !holds {
            continue;
        }
        let name = fs::read_to_string(dir.join("comm")).unwrap_or_default();
        if SERVERS.contains(&name.trim_end()) {
            held_by_server = true;
        } else {
            return true;
        }
    }
    // Apps that go through PipeWire never open the device themselves.
    held_by_server && streaming_through_pipewire()
}

fn streaming_through_pipewire() -> bool {
    Command::new("pw-dump")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|out| camera_streaming(&String::from_utf8_lossy(&out.stdout)))
}
