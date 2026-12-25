// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Volume, the current output device, and microphone streams, all through `pactl`.
//!
//! PipeWire answers it through pipewire-pulse. One `pactl subscribe` child says when
//! to read again, so nothing runs while nothing changes.

use super::{battery, microphone, privacy};
use crate::battery::Outputs;
use crate::linux_sound::{self as sound, Change, Sink, Stream};
use capsule_core::{PlatformEvent, Volume};
use std::{
    io::{self, BufRead, BufReader},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

const BURST: Duration = Duration::from_millis(30);
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(60);
/// A subscription that lasted this long was healthy, so retries start over.
const HEALTHY: Duration = Duration::from_secs(30);

pub fn spawn(events: Sender<PlatformEvent>) {
    // This thread must live as long as the child: see `die_with_parent`.
    thread::spawn(move || run(events));
}

fn run(events: Sender<PlatformEvent>) {
    let mut reporter = Reporter {
        outputs: Outputs::new(events.clone(), battery::read),
        events,
        volume: None,
        text_only: false,
    };
    let mut delay = FIRST_RETRY;
    let mut warned = false;
    loop {
        let started = Instant::now();
        match subscribe() {
            Ok(mut child) => {
                let listening = reporter.follow(&mut child);
                // Either may fail only because the child has already exited.
                let _ = child.kill();
                let _ = child.wait();
                if !listening {
                    return;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                log::info!("pactl is not installed: no volume or microphone status");
                // Nothing more will come, so say that there is nothing to show.
                let _ = reporter.events.send(PlatformEvent::Volume(None));
                let _ = reporter.events.send(PlatformEvent::Output(None));
                privacy::set_microphone(&reporter.events, false);
                microphone::gone();
                return;
            }
            Err(error) => log::debug!("cannot start pactl: {error}"),
        }
        if !warned {
            log::warn!("no sound server, retrying");
            warned = true;
        }
        microphone::gone();
        if !privacy::set_microphone(&reporter.events, false) {
            return;
        }
        if started.elapsed() >= HEALTHY {
            delay = FIRST_RETRY;
        }
        thread::sleep(delay);
        delay = (delay * 2).min(LAST_RETRY);
    }
}

fn subscribe() -> io::Result<Child> {
    let mut command = Command::new("pactl");
    command
        .arg("subscribe")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    die_with_parent(&mut command);
    command.spawn()
}

/// Has the kernel end the child if the app is killed. The signal follows the
/// spawning thread, not the process, so that thread must outlive the child.
fn die_with_parent(command: &mut Command) {
    let parent = std::process::id();
    let hook = move || {
        // SAFETY: prctl with PR_SET_PDEATHSIG takes one integer and touches no memory.
        if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // The app may have died before the request above took effect.
        if std::os::unix::process::parent_id() != parent {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    };
    // SAFETY: the hook runs between fork and exec and only makes the prctl and
    // getppid system calls; it neither allocates nor takes locks.
    unsafe { command.pre_exec(hook) };
}

/// Runs one pactl query. C.UTF-8 keeps messages in English without mangling
/// device names, which pactl 16 does to non-ASCII JSON strings under plain C.
pub(super) fn pactl(args: &[&str]) -> Option<String> {
    let output = Command::new("pactl")
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .env_remove("LANGUAGE")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

struct Reporter {
    events: Sender<PlatformEvent>,
    /// What was last sent; `None` before the first event.
    volume: Option<Option<Volume>>,
    outputs: Outputs,
    /// Set once pactl turns out to be older than 16.
    text_only: bool,
}

impl Reporter {
    /// Reports until the child stops. False when nobody listens any more.
    fn follow(&mut self, child: &mut Child) -> bool {
        let Some(stdout) = child.stdout.take() else {
            return true;
        };
        let (tx, changes) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(change) = sound::change(&line) {
                    if tx.send(change).is_err() {
                        break;
                    }
                }
            }
        });
        // Read the current state only after subscribing, so no change falls between.
        microphone::changed();
        self.read_output() && self.read_microphone() && self.watch(&changes)
    }

    fn watch(&mut self, changes: &Receiver<Change>) -> bool {
        while let Ok(first) = changes.recv() {
            let mut output = matches!(first, Change::Output | Change::Server);
            let mut capture = first == Change::Capture;
            // The server names the default source.
            let mut source = matches!(first, Change::Source | Change::Server);
            let deadline = Instant::now() + BURST;
            while let Ok(next) =
                changes.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                output |= matches!(next, Change::Output | Change::Server);
                capture |= next == Change::Capture;
                source |= matches!(next, Change::Source | Change::Server);
            }
            if source {
                microphone::changed();
            }
            if output && !self.read_output() || capture && !self.read_microphone() {
                return false;
            }
        }
        true
    }

    fn list<T>(
        &mut self,
        kind: &str,
        json: fn(&str) -> Option<T>,
        plain: fn(&str) -> T,
    ) -> Option<T> {
        if !self.text_only {
            if let Some(parsed) = pactl(&["-f", "json", "list", kind]).and_then(|s| json(&s)) {
                return Some(parsed);
            }
        }
        let parsed = plain(&pactl(&["list", kind])?);
        self.text_only = true;
        Some(parsed)
    }

    /// A failed query keeps the last state: the subscription ends if the server has.
    fn read_output(&mut self) -> bool {
        let default = pactl(&["get-default-sink"])
            .map(|name| name.trim().to_owned())
            .or_else(|| sound::default_sink(&pactl(&["info"])?).map(str::to_owned));
        let sinks: Option<Vec<Sink>> = self.list("sinks", sound::sinks_json, sound::sinks_text);
        let (Some(default), Some(sinks)) = (default, sinks) else {
            return true;
        };
        let (volume, output) = sound::output(&sinks, &default);
        // The device goes first, so a new volume is shown against the right one.
        if !self
            .outputs
            .report(output, sound::battery_id(&sinks, &default))
        {
            return false;
        }
        if self.volume != Some(volume) {
            if self.events.send(PlatformEvent::Volume(volume)).is_err() {
                return false;
            }
            self.volume = Some(volume);
        }
        true
    }

    fn read_microphone(&mut self) -> bool {
        let streams: Option<Vec<Stream>> =
            self.list("source-outputs", sound::streams_json, sound::streams_text);
        let sources = pactl(&["list", "short", "sources"]);
        let (Some(streams), Some(sources)) = (streams, sources) else {
            return true;
        };
        let used = sound::microphone_in_use(&streams, &sound::monitors(&sources));
        privacy::set_microphone(&self.events, used)
    }
}
