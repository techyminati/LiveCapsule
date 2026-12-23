// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Hosts `capsule-mediaremote`, in-process or inside `/usr/bin/perl`.

use base64::{engine::general_purpose::STANDARD, Engine};
use capsule_core::{now_ms, MediaCommand, MediaController, NowPlaying, PlatformEvent};
use capsule_mediaremote::{Report, Request, Session};
use objc2_foundation::NSProcessInfo;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const LIBRARY: &str = "libcapsule_mediaremote.dylib";
const POLL: Duration = Duration::from_millis(500);
const RESTART_DELAY: Duration = Duration::from_secs(5);

/// Loads the library named by the first argument and calls its entry point.
const PERL: &str = r#"
use strict; use DynaLoader;
my $lib = DynaLoader::dl_load_file($ARGV[0], 0) or die DynaLoader::dl_error();
my $entry = DynaLoader::dl_find_symbol($lib, "capsule_mediaremote_main") or die "no entry point";
DynaLoader::dl_install_xsub("main::serve", $entry);
main::serve();
"#;

pub fn spawn(events: Sender<PlatformEvent>) -> Arc<dyn MediaController> {
    let _ = events.send(PlatformEvent::Media(None));
    if media_remote_is_restricted() {
        Hosted::spawn(events)
    } else {
        InProcess::spawn(events)
    }
}

fn media_remote_is_restricted() -> bool {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    (version.majorVersion, version.minorVersion) >= (15, 4)
}

fn request(command: MediaCommand) -> Request {
    match command {
        MediaCommand::Toggle => Request::Toggle,
        MediaCommand::Next => Request::Next,
        MediaCommand::Previous => Request::Previous,
        MediaCommand::Seek { position_ms } => Request::Seek(position_ms as f64 / 1000.0),
    }
}

/// Turns reports into snapshots and drops the ones nobody could notice.
struct Publisher {
    events: Sender<PlatformEvent>,
    last: Option<NowPlaying>,
    artwork: Option<(String, Arc<[u8]>)>,
}

impl Publisher {
    fn new(events: Sender<PlatformEvent>) -> Self {
        Self {
            events,
            last: None,
            artwork: None,
        }
    }

    fn artwork_key(&self) -> Option<&str> {
        self.artwork.as_ref().map(|(key, _)| key.as_str())
    }

    /// Returns false once nobody is listening.
    fn publish(&mut self, report: Option<Report>) -> bool {
        let next = report.map(|report| self.snapshot(report));
        let changed = match (&self.last, &next) {
            (Some(last), Some(next)) => last.differs_from(next),
            (None, None) => false,
            _ => true,
        };
        if !changed {
            return true;
        }
        self.last.clone_from(&next);
        self.events.send(PlatformEvent::Media(next)).is_ok()
    }

    fn snapshot(&mut self, report: Report) -> NowPlaying {
        if let (Some(key), Some(data)) = (&report.artwork_key, &report.artwork) {
            if let Ok(bytes) = STANDARD.decode(data) {
                self.artwork = Some((key.clone(), bytes.into()));
            }
        }
        let artwork = self
            .artwork
            .as_ref()
            .filter(|(key, _)| Some(key) == report.artwork_key.as_ref())
            .map(|(_, bytes)| bytes.clone());
        NowPlaying {
            track_id: format!("{}\n{}\n{}", report.title, report.artist, report.album),
            title: report.title,
            artist: report.artist,
            album: report.album,
            source: report.source,
            artwork,
            duration_ms: report.duration.map(|d| (d * 1000.0) as u64),
            position_ms: (report.elapsed * 1000.0) as u64,
            // A paused player keeps an old timestamp, which must not count.
            position_at_ms: if report.playing {
                (report.timestamp * 1000.0) as u64
            } else {
                now_ms()
            },
            playing: report.playing,
            rate: report.rate,
            can_next: true,
            can_previous: true,
            can_seek: report.duration.is_some(),
        }
    }
}

struct InProcess {
    requests: Mutex<Sender<Request>>,
}

impl InProcess {
    fn spawn(events: Sender<PlatformEvent>) -> Arc<dyn MediaController> {
        let (sender, requests) = channel();
        std::thread::spawn(move || {
            let Some(session) = Session::open() else {
                log::warn!("MediaRemote is unavailable, so media is off");
                return;
            };
            let mut publisher = Publisher::new(events);
            loop {
                let report = session.read(publisher.artwork_key());
                if !publisher.publish(report) {
                    return;
                }
                match requests.recv_timeout(POLL) {
                    Ok(request) => {
                        session.send(request);
                        std::thread::sleep(Duration::from_millis(60));
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Arc::new(Self {
            requests: Mutex::new(sender),
        })
    }
}

impl MediaController for InProcess {
    fn send(&self, command: MediaCommand) -> Result<(), String> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(request(command))
            .map_err(|_| "MediaRemote is unavailable".into())
    }
}

#[derive(Default)]
struct Hosted {
    input: Mutex<Option<ChildStdin>>,
}

impl Hosted {
    fn spawn(events: Sender<PlatformEvent>) -> Arc<dyn MediaController> {
        let hosted = Arc::new(Self::default());
        let controller = hosted.clone();
        std::thread::spawn(move || {
            let Some(library) = library() else {
                log::warn!("{LIBRARY} is missing, so media is off");
                return;
            };
            let mut publisher = Publisher::new(events);
            loop {
                match hosted.serve(&library, &mut publisher) {
                    Ok(true) => log::warn!("the media helper exited; restarting it"),
                    Ok(false) => return,
                    Err(error) => log::warn!("the media helper failed: {error}"),
                }
                // A new helper sends artwork again only if we forget ours.
                publisher.artwork = None;
                if !publisher.publish(None) {
                    return;
                }
                std::thread::sleep(RESTART_DELAY);
            }
        });
        controller
    }

    /// Returns false once nobody is listening.
    fn serve(&self, library: &PathBuf, publisher: &mut Publisher) -> std::io::Result<bool> {
        let mut child = Command::new("/usr/bin/perl")
            .args(["-e", PERL])
            .arg(library)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        *self.input.lock().unwrap_or_else(PoisonError::into_inner) = child.stdin.take();
        let mut listening = true;
        if let Some(output) = child.stdout.take() {
            for line in BufReader::new(output).lines() {
                match serde_json::from_str::<Option<Report>>(&line?) {
                    Ok(report) => listening = publisher.publish(report),
                    Err(error) => log::warn!("unreadable media report: {error}"),
                }
                if !listening {
                    break;
                }
            }
        }
        *self.input.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let _ = child.kill();
        child.wait()?;
        Ok(listening)
    }
}

impl MediaController for Hosted {
    fn send(&self, command: MediaCommand) -> Result<(), String> {
        let mut input = self.input.lock().unwrap_or_else(PoisonError::into_inner);
        let input = input.as_mut().ok_or("the media helper is not running")?;
        let line = serde_json::to_string(&request(command)).map_err(|e| e.to_string())?;
        writeln!(input, "{line}").map_err(|e| e.to_string())
    }
}

/// In `Contents/Frameworks` of the app bundle, or beside the binary when run
/// from a Cargo target directory.
fn library() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?.canonicalize().ok()?;
    let folder = executable.parent()?;
    [
        folder.join("../Frameworks"),
        folder.to_owned(),
        folder.join("deps"),
        folder.join(".."),
    ]
    .into_iter()
    .map(|folder| folder.join(LIBRARY))
    .find(|path| path.is_file())
}
