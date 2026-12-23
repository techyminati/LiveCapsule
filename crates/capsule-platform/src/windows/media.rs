// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! System media transport controls. One worker thread owns every WinRT object;
//! event handlers and the controller only send it messages.

use crate::windows_convert::{
    playback_rate, progress, seek_ticks, source_name, track_id, Timeline,
};
use capsule_core::{now_ms, MediaCommand, MediaController, NowPlaying, PlatformEvent};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// One track change raises several events in quick succession.
const COALESCE: Duration = Duration::from_millis(80);
/// First of the doubling waits for artwork or properties that are not ready.
const RETRY: Duration = Duration::from_millis(150);
const ART_TRIES: u32 = 5;
const READ_TRIES: u32 = 3;
const MANAGER_RETRY: Duration = Duration::from_secs(30);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_ARTWORK: u64 = 8 * 1024 * 1024;

enum Message {
    /// The set of sessions, or which one is current, changed.
    Sessions,
    /// Metadata changed, so a cached thumbnail may be outdated.
    Properties,
    /// Playback state or timeline changed.
    Playback,
    Command(MediaCommand, Sender<std::result::Result<(), String>>),
}

struct Controller(Sender<Message>);

impl MediaController for Controller {
    fn send(&self, command: MediaCommand) -> std::result::Result<(), String> {
        let (reply, answer) = mpsc::channel();
        self.0
            .send(Message::Command(command, reply))
            .map_err(|_| "the media thread has stopped")?;
        answer
            .recv_timeout(COMMAND_TIMEOUT)
            .map_err(|_| "the player did not answer")?
    }
}

pub fn spawn(events: Sender<PlatformEvent>) -> Arc<dyn MediaController> {
    let (sender, inbox) = mpsc::channel();
    let handlers = sender.clone();
    let fallback = events.clone();
    let worker = thread::Builder::new()
        .name("capsule-media".into())
        .spawn(move || run(events, handlers, inbox));
    if let Err(error) = worker {
        log::warn!("cannot watch media sessions: {error}");
        let _ = fallback.send(PlatformEvent::Media(None));
    }
    Arc::new(Controller(sender))
}

fn run(events: Sender<PlatformEvent>, handlers: Sender<Message>, inbox: Receiver<Message>) {
    // SAFETY: first COM call on a thread this module owns; it is never
    // uninitialized because the thread lives as long as the process needs it.
    if let Err(error) = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok() {
        log::warn!("COM initialization failed: {error}");
    }
    let mut reported_missing = false;
    let manager = loop {
        match Manager::RequestAsync().and_then(|request| request.get()) {
            Ok(manager) => break manager,
            Err(error) => {
                if !reported_missing {
                    // Windows N without the Media Feature Pack ends up here.
                    log::warn!("media controls are unavailable: {error}");
                    if events.send(PlatformEvent::Media(None)).is_err() {
                        return;
                    }
                    reported_missing = true;
                }
                let retry_at = Instant::now() + MANAGER_RETRY;
                while let Some(left) = retry_at.checked_duration_since(Instant::now()) {
                    match inbox.recv_timeout(left) {
                        Ok(Message::Command(_, reply)) => {
                            let _ = reply.send(Err("media controls are unavailable".into()));
                        }
                        Ok(_) => {}
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        }
    };

    if let Err(error) = watch_manager(&manager, &handlers) {
        log::warn!("cannot follow media session changes: {error}");
    }
    let mut worker = Worker {
        watches: watch_sessions(&manager, &handlers),
        manager,
        events,
        session: None,
        sent: None,
        art: Art::default(),
        playing: None,
        resumed_ms: 0,
        failures: 0,
    };

    let mut due = Some(Instant::now());
    loop {
        let message = match due {
            Some(at) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        // An earlier deadline stands, so a chatty player cannot postpone it.
        let soon = Instant::now() + COALESCE;
        match message {
            Ok(Message::Command(command, reply)) => {
                let _ = reply.send(worker.command(command));
                continue;
            }
            Ok(Message::Sessions) => worker.watches = watch_sessions(&worker.manager, &handlers),
            Ok(Message::Properties) => worker.art.invalidate(),
            Ok(Message::Playback) => {}
            Err(RecvTimeoutError::Timeout) => {
                match worker.refresh() {
                    Ok(retry) => due = retry.map(|wait| Instant::now() + wait),
                    Err(Closed) => return,
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
        due = Some(due.map_or(soon, |at| at.min(soon)));
    }
}

fn watch_manager(manager: &Manager, sender: &Sender<Message>) -> Result<()> {
    let tx = sender.clone();
    manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = tx.send(Message::Sessions);
        Ok(())
    }))?;
    let tx = sender.clone();
    manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
        let _ = tx.send(Message::Sessions);
        Ok(())
    }))?;
    Ok(())
}

fn sessions(manager: &Manager) -> Vec<Session> {
    manager
        .GetSessions()
        .map(|list| list.into_iter().collect())
        .unwrap_or_default()
}

/// Every session is watched, so one that starts playing while the current one is
/// paused is noticed.
fn watch_sessions(manager: &Manager, sender: &Sender<Message>) -> Vec<Watch> {
    sessions(manager)
        .into_iter()
        .map(|session| Watch::new(session, sender))
        .collect()
}

/// Event subscriptions on one session, removed on drop.
struct Watch {
    session: Session,
    properties: Option<i64>,
    playback: Option<i64>,
    timeline: Option<i64>,
}

impl Watch {
    fn new(session: Session, sender: &Sender<Message>) -> Self {
        let tx = sender.clone();
        let properties = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx.send(Message::Properties);
            Ok(())
        }));
        let tx = sender.clone();
        let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx.send(Message::Playback);
            Ok(())
        }));
        let tx = sender.clone();
        let timeline = session.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx.send(Message::Playback);
            Ok(())
        }));
        Self {
            session,
            properties: properties.ok(),
            playback: playback.ok(),
            timeline: timeline.ok(),
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Failure only means the session is already gone.
        if let Some(token) = self.properties {
            let _ = self.session.RemoveMediaPropertiesChanged(token);
        }
        if let Some(token) = self.playback {
            let _ = self.session.RemovePlaybackInfoChanged(token);
        }
        if let Some(token) = self.timeline {
            let _ = self.session.RemoveTimelinePropertiesChanged(token);
        }
    }
}

/// The thumbnail of one track, and how hard we are still looking for it.
#[derive(Default)]
struct Art {
    track_id: String,
    album: String,
    bytes: Option<Arc<[u8]>>,
    /// The previous track's thumbnail, which players often serve for a moment
    /// under the new title.
    outgoing: Option<Arc<[u8]>>,
    tries: u32,
    settled: bool,
}

impl Art {
    fn invalidate(&mut self) {
        self.tries = 0;
        self.settled = false;
    }

    /// Returns how long to wait before looking again, if it is worth it.
    fn update(
        &mut self,
        id: &str,
        album: &str,
        thumbnail: Option<IRandomAccessStreamReference>,
    ) -> Option<Duration> {
        if self.track_id != id {
            let same_album = !album.is_empty() && self.album == album;
            let previous = self.bytes.take();
            *self = Art {
                track_id: id.into(),
                album: album.into(),
                outgoing: previous.filter(|_| !same_album),
                ..Art::default()
            };
        }
        if self.settled {
            return None;
        }
        let found = thumbnail.and_then(|reference| {
            read_thumbnail(&reference)
                .map_err(|error| log::debug!("thumbnail is not ready: {error}"))
                .ok()
                .flatten()
        });
        self.tries += 1;
        let last_try = self.tries >= ART_TRIES;
        let stale = found.is_some() && found == self.outgoing;
        match found {
            // Still the old picture after every retry: the tracks share it.
            Some(bytes) if !stale || last_try => {
                if self.bytes.as_ref() != Some(&bytes) {
                    self.bytes = Some(bytes);
                }
                self.settled = true;
            }
            _ => self.settled = last_try,
        }
        (!self.settled).then(|| RETRY * (1 << (self.tries - 1)))
    }
}

fn read_thumbnail(reference: &IRandomAccessStreamReference) -> Result<Option<Arc<[u8]>>> {
    let stream = reference.OpenReadAsync()?.get()?;
    let size = stream.Size()?;
    if size == 0 || size > MAX_ARTWORK {
        return Ok(None);
    }
    let reader = DataReader::CreateDataReader(&stream)?;
    let loaded = reader.LoadAsync(size as u32)?.get()?;
    let mut bytes = vec![0; loaded as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok((!bytes.is_empty()).then(|| bytes.into()))
}

/// Nobody is listening for events any more.
struct Closed;

struct Worker {
    manager: Manager,
    events: Sender<PlatformEvent>,
    watches: Vec<Watch>,
    /// The session being shown, which is also the one commands go to.
    session: Option<Session>,
    sent: Option<Option<NowPlaying>>,
    art: Art,
    /// App id and playing state at the last read, to notice a resume.
    playing: Option<(String, bool)>,
    resumed_ms: u64,
    failures: u32,
}

fn is_playing(session: &Session) -> bool {
    session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .is_ok_and(|status| status == Status::Playing)
}

/// The current session, unless it is idle and exactly one other is playing.
fn choose(manager: &Manager) -> Option<Session> {
    let current = manager.GetCurrentSession().ok();
    if current.as_ref().is_some_and(is_playing) {
        return current;
    }
    let all = sessions(manager);
    let mut playing = all.iter().filter(|session| is_playing(session));
    match (playing.next(), playing.next()) {
        (Some(only), None) => Some(only.clone()),
        _ => current,
    }
}

impl Worker {
    /// Reads the chosen session and reports it. Returns when to read again.
    fn refresh(&mut self) -> std::result::Result<Option<Duration>, Closed> {
        self.session = choose(&self.manager);
        let (now_playing, retry) = match self.session.clone().map(|s| self.read(&s)) {
            None => (None, None),
            Some(Ok(read)) => read,
            Some(Err(error)) => {
                log::debug!("cannot read the media session: {error}");
                self.failures += 1;
                if self.failures < READ_TRIES {
                    return Ok(Some(RETRY * self.failures));
                }
                (None, None)
            }
        };
        self.failures = 0;
        let changed = match (&self.sent, &now_playing) {
            (Some(Some(old)), Some(new)) => old.differs_from(new),
            (Some(None), None) => false,
            _ => true,
        };
        if changed {
            self.events
                .send(PlatformEvent::Media(now_playing.clone()))
                .map_err(|_| Closed)?;
            self.sent = Some(now_playing);
        }
        Ok(retry)
    }

    fn read(&mut self, session: &Session) -> Result<(Option<NowPlaying>, Option<Duration>)> {
        let app = session.SourceAppUserModelId()?.to_string_lossy();
        let properties = session.TryGetMediaPropertiesAsync()?.get()?;
        let title = properties.Title()?.to_string_lossy();
        let mut artist = properties.Artist()?.to_string_lossy();
        if artist.is_empty() {
            artist = properties.AlbumArtist()?.to_string_lossy();
        }
        if title.is_empty() && artist.is_empty() {
            return Ok((None, None));
        }
        let album = properties.AlbumTitle()?.to_string_lossy();

        let info = session.GetPlaybackInfo()?;
        let playing = info.PlaybackStatus()? == Status::Playing;
        let controls = info.Controls()?;
        let now = now_ms();
        match &self.playing {
            Some((last, was)) if *last == app => {
                if playing && !was {
                    self.resumed_ms = now;
                }
            }
            _ => self.resumed_ms = 0,
        }
        self.playing = Some((app.clone(), playing));

        let timeline = session.GetTimelineProperties()?;
        let progress = progress(
            Timeline {
                start: timeline.StartTime()?.Duration,
                end: timeline.EndTime()?.Duration,
                position: timeline.Position()?.Duration,
                updated: timeline.LastUpdatedTime()?.UniversalTime,
            },
            playing,
            self.resumed_ms,
            now,
        );

        let id = track_id(&app, &title, &artist, &album);
        let retry = self.art.update(&id, &album, properties.Thumbnail().ok());
        let now_playing = NowPlaying {
            track_id: id,
            title,
            artist,
            album,
            source: source_name(&app),
            artwork: self.art.bytes.clone(),
            duration_ms: progress.duration_ms,
            position_ms: progress.position_ms,
            position_at_ms: progress.position_at_ms,
            playing,
            rate: playback_rate(info.PlaybackRate().and_then(|rate| rate.Value()).ok()),
            can_next: controls.IsNextEnabled()?,
            can_previous: controls.IsPreviousEnabled()?,
            can_seek: controls.IsPlaybackPositionEnabled()? && progress.duration_ms.is_some(),
        };
        Ok((Some(now_playing), retry))
    }

    fn command(&self, command: MediaCommand) -> std::result::Result<(), String> {
        let session = self.session.as_ref().ok_or("nothing is playing")?;
        let accepted = (|| {
            let request = match command {
                MediaCommand::Toggle => session.TryTogglePlayPauseAsync()?,
                MediaCommand::Next => session.TrySkipNextAsync()?,
                MediaCommand::Previous => session.TrySkipPreviousAsync()?,
                MediaCommand::Seek { position_ms } => {
                    let start = session.GetTimelineProperties()?.StartTime()?.Duration;
                    session.TryChangePlaybackPositionAsync(seek_ticks(start, position_ms))?
                }
            };
            request.get()
        })()
        .map_err(|error: windows::core::Error| error.to_string())?;
        accepted
            .then_some(())
            .ok_or_else(|| format!("the player refused {command:?}"))
    }
}
