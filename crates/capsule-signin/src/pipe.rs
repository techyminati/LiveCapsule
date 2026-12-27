// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The pipe the app sends the password through. It exists only while LogonUI
//! listens to the provider, and only the locked session's user may write to it.

use crate::com::{lock, Alive};
use crate::logic::{Gate, PATIENCE};
use crate::system::{self, Handle};
use crate::wire;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    LocalFree, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientSessionId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use zeroize::Zeroizing;

/// Read and write for the user, without the right to create another instance of
/// the pipe.
const USER_ACCESS: &str = "0x12018b";
/// How long a client may take over its message.
const SLOW: u32 = 2000;

struct Event(Handle);

impl Event {
    fn new() -> Option<Self> {
        // SAFETY: an unnamed manual-reset event with default security.
        let event = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        Some(Self(Handle(event)))
    }

    fn set(&self) {
        // SAFETY: a live event of our own.
        let _ = unsafe { SetEvent(self.0 .0) };
    }

    fn is_set(&self, wait: u32) -> bool {
        // SAFETY: as above.
        unsafe { WaitForSingleObject(self.0 .0, wait) == WAIT_OBJECT_0 }
    }
}

// SAFETY: event handles may be used from any thread.
unsafe impl Send for Event {}
// SAFETY: as above.
unsafe impl Sync for Event {}

pub struct Server {
    stop: Arc<Event>,
    done: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Serves until dropped. `arrived` runs on the server's thread after a
    /// password was taken in.
    pub fn start(
        user: Vec<u16>,
        gate: &'static Mutex<Gate>,
        arrived: Box<dyn FnMut() + Send>,
    ) -> Option<Self> {
        let stop = Arc::new(Event::new()?);
        let done = Arc::new(Event::new()?);
        let (stopped, finished) = (stop.clone(), done.clone());
        let alive = Alive::new();
        let thread = thread::Builder::new()
            .name("capsule-signin".into())
            .spawn(move || {
                let mut arrived = arrived;
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    serve(&user, gate, &stopped, &mut arrived);
                }));
                lock(gate).forget();
                drop(arrived);
                finished.set();
                drop(alive);
            })
            .ok()?;
        Some(Self {
            stop,
            done,
            thread: Some(thread),
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.set();
        let Some(thread) = self.thread.take() else {
            return;
        };
        // LogonUI may let go of us from inside the call that told it of a
        // password, or while that call waits for this thread. Never hang it:
        // the thread keeps the DLL loaded until it ends by itself.
        if thread.thread().id() != thread::current().id() && self.done.is_set(1000) {
            let _ = thread.join();
        }
    }
}

struct Security(PSECURITY_DESCRIPTOR);

impl Security {
    fn for_user(user: &[u16]) -> Option<Self> {
        let user = String::from_utf16(user).ok()?;
        // The app trusts the pipe only when SYSTEM owns it, and LocalSystem's
        // default owner is the administrators' group. The tests are not SYSTEM
        // and could not name it.
        let owner = if system::running_as_system() {
            "O:SY"
        } else {
            ""
        };
        let text = HSTRING::from(format!("{owner}D:P(A;;GA;;;SY)(A;;{USER_ACCESS};;;{user})"));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `text` is null terminated and the result is freed on drop.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &text,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .ok()?;
        Some(Self(descriptor))
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion above and freed only here.
        unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
    }
}

fn create(name: &HSTRING, security: &Security) -> Option<Handle> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0 .0,
        bInheritHandle: false.into(),
    };
    // SAFETY: the name and the attributes outlive the call.
    let pipe = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            16,
            (wire::HEADER + wire::MAX_PASSWORD) as u32,
            0,
            Some(&attributes),
        )
    };
    (!pipe.is_invalid()).then(|| Handle(pipe))
}

/// One overlapped operation, given up when `stop` is set or `wait` runs out.
/// Returns the bytes moved.
fn overlapped(
    pipe: HANDLE,
    io: &Event,
    stop: &Event,
    wait: u32,
    start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
) -> Option<u32> {
    // SAFETY: our own event.
    unsafe { ResetEvent(io.0 .0) }.ok()?;
    let mut state = OVERLAPPED {
        hEvent: io.0 .0,
        ..Default::default()
    };
    if let Err(error) = start(&mut state) {
        if error.code() == ERROR_PIPE_CONNECTED.to_hresult() {
            return Some(0);
        }
        if error.code() != ERROR_IO_PENDING.to_hresult() {
            return None;
        }
    }
    let handles = [stop.0 .0, io.0 .0];
    // SAFETY: two live events.
    let woke = unsafe { WaitForMultipleObjects(&handles, false, wait) };
    let ready = woke.0 == WAIT_OBJECT_0.0 + 1;
    if !ready {
        // SAFETY: cancels only what was started on this pipe above.
        let _ = unsafe { CancelIoEx(pipe, Some(&state)) };
    }
    let mut moved = 0;
    // Waits even after a cancel: `state` must outlive the operation.
    // SAFETY: `state` belongs to the operation on this pipe.
    let result = unsafe { GetOverlappedResult(pipe, &state, &mut moved, true) };
    (ready && result.is_ok()).then_some(moved)
}

fn read_exact(pipe: HANDLE, io: &Event, stop: &Event, buffer: &mut [u8]) -> Option<()> {
    let deadline = Instant::now() + Duration::from_millis(SLOW.into());
    let mut filled = 0;
    while filled < buffer.len() {
        let left = deadline.checked_duration_since(Instant::now())?.as_millis() as u32;
        let rest = &mut buffer[filled..];
        // SAFETY: `rest` and `state` stay alive until `overlapped` returns,
        // which is after the read has ended.
        let moved = overlapped(pipe, io, stop, left, |state| unsafe {
            ReadFile(pipe, Some(rest), None, Some(state))
        })?;
        if moved == 0 {
            return None;
        }
        filled += moved as usize;
    }
    Some(())
}

/// Reads one message and says whether its password was taken in.
fn receive(pipe: HANDLE, io: &Event, stop: &Event, gate: &Mutex<Gate>) -> Option<bool> {
    let mut client = 0;
    // SAFETY: a connected pipe and a writable out value.
    unsafe { GetNamedPipeClientSessionId(pipe, &mut client) }.ok()?;
    if Some(client) != system::session_id() {
        return Some(false);
    }
    let mut header = [0; wire::HEADER];
    read_exact(pipe, io, stop, &mut header)?;
    let Some(length) = wire::body_len(&header) else {
        return Some(false);
    };
    let mut body = Zeroizing::new(vec![0; length]);
    read_exact(pipe, io, stop, &mut body)?;
    Some(match wire::decode_password(&body) {
        Some(password) => lock(gate).offer(password, Instant::now()),
        None => false,
    })
}

fn serve(user: &[u16], gate: &Mutex<Gate>, stop: &Event, arrived: &mut dyn FnMut()) {
    let (Some(session), Some(security), Some(io)) =
        (system::session_id(), Security::for_user(user), Event::new())
    else {
        return;
    };
    let name = HSTRING::from(wire::pipe_name(session));
    // An instance that is on its way out may still hold the name.
    let pipe = loop {
        if let Some(pipe) = create(&name, &security) {
            break pipe;
        }
        if stop.is_set(500) {
            return;
        }
    };
    let mut waiting = false;
    while !stop.is_set(0) {
        let patience = if waiting {
            PATIENCE.as_millis() as u32
        } else {
            INFINITE
        };
        // SAFETY: `state` outlives the operation, see `overlapped`.
        let connected = overlapped(pipe.0, &io, stop, patience, |state| unsafe {
            ConnectNamedPipe(pipe.0, Some(state))
        });
        let taken = connected.and_then(|_| receive(pipe.0, &io, stop, gate));
        if let Some(taken) = taken {
            answer(pipe.0, &io, stop, taken);
        }
        // SAFETY: a pipe of our own, whether or not anyone is connected.
        let _ = unsafe { DisconnectNamedPipe(pipe.0) };
        if taken == Some(true) {
            waiting = true;
            arrived();
        } else if connected.is_none() {
            // Wipe a password that Windows never came for.
            if !lock(gate).has_password(Instant::now()) {
                lock(gate).forget();
                waiting = false;
            }
            if stop.is_set(200) {
                return;
            }
        }
    }
}

/// Sends the answer, then lets the client hang up first: disconnecting throws
/// away what it has not read, and `FlushFileBuffers` could wait for ever.
fn answer(pipe: HANDLE, io: &Event, stop: &Event, taken: bool) {
    let reply = [if taken { wire::ACCEPTED } else { wire::REFUSED }];
    // SAFETY: `reply` and `state` outlive the operation, see `overlapped`.
    let sent = overlapped(pipe, io, stop, SLOW, |state| unsafe {
        WriteFile(pipe, Some(&reply), None, Some(state))
    });
    if sent.is_some() {
        let mut rest = [0; 1];
        // SAFETY: as above, with `rest`.
        overlapped(pipe, io, stop, SLOW, |state| unsafe {
            ReadFile(pipe, Some(&mut rest), None, Some(state))
        });
    }
}
