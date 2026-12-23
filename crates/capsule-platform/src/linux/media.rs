// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! MPRIS over the session bus.

use super::{art, connect, get_all, subscribe, DBUS, DBUS_PATH};
use crate::linux_parse::{select_active, Player, Val};
use capsule_core::{now_ms, MediaCommand, MediaController, NowPlaying, PlatformEvent};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};
use zbus::{
    blocking::{connection::Builder, Connection},
    message::Message,
    zvariant::ObjectPath,
};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const BURST: Duration = Duration::from_millis(80);
const RESYNC: Duration = Duration::from_secs(5);
const ART_RETRY: Duration = Duration::from_secs(30);
const ART_CACHE: usize = 8;
const RULES: [&str; 3] = [
    "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',\
     member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'",
    "type='signal',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',\
     path='/org/mpris/MediaPlayer2'",
    "type='signal',interface='org.mpris.MediaPlayer2.Player',member='Seeked',\
     path='/org/mpris/MediaPlayer2'",
];

/// What commands act on, published by the event thread.
#[derive(Clone)]
struct Target {
    conn: Connection,
    name: String,
    track_path: Option<String>,
    shown: NowPlaying,
}

type Shared = Arc<Mutex<Option<Target>>>;

fn lock(shared: &Shared) -> MutexGuard<'_, Option<Target>> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Controller {
    target: Shared,
    commands: Sender<(Target, MediaCommand)>,
}

impl MediaController for Controller {
    fn send(&self, command: MediaCommand) -> Result<(), String> {
        let target = lock(&self.target).clone().ok_or("no active media player")?;
        self.commands
            .send((target, command))
            .map_err(|_| "media command thread stopped".into())
    }
}

pub fn spawn(events: Sender<PlatformEvent>) -> Arc<dyn MediaController> {
    let target = Shared::default();
    let (commands, queue) = mpsc::channel::<(Target, MediaCommand)>();
    // A busy player can take seconds to answer, which must not stall the caller.
    thread::spawn(move || {
        for (target, command) in queue {
            if let Err(error) = perform(&target, command) {
                log::warn!("media command to {} failed: {error}", target.name);
            }
        }
    });
    let shared = target.clone();
    thread::spawn(move || run(events, shared));
    Arc::new(Controller { target, commands })
}

fn call<B>(target: &Target, method: &str, body: &B) -> zbus::Result<Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    target
        .conn
        .call_method(Some(target.name.as_str()), PATH, Some(PLAYER), method, body)
}

fn perform(target: &Target, command: MediaCommand) -> zbus::Result<()> {
    match command {
        MediaCommand::Toggle => call(target, "PlayPause", &())?,
        MediaCommand::Next => call(target, "Next", &())?,
        MediaCommand::Previous => call(target, "Previous", &())?,
        MediaCommand::Seek { position_ms } => {
            let wanted = i64::try_from(position_ms.saturating_mul(1000)).unwrap_or(i64::MAX);
            let path = target
                .track_path
                .as_deref()
                .and_then(|p| ObjectPath::try_from(p).ok());
            if let Some(path) = path {
                if call(target, "SetPosition", &(path, wanted)).is_ok() {
                    return Ok(());
                }
            }
            let current = get_all(&target.conn, &target.name, PATH, PLAYER)?
                .get("Position")
                .and_then(Val::unsigned)
                .unwrap_or_else(|| target.shown.position_at(now_ms()).saturating_mul(1000));
            let current = i64::try_from(current).unwrap_or(i64::MAX);
            call(target, "Seek", &wanted.saturating_sub(current))?
        }
    };
    Ok(())
}

enum Msg {
    Signal(Option<Message>),
    Art(String, Option<Arc<[u8]>>),
}

fn run(events: Sender<PlatformEvent>, target: Shared) {
    let mut backoff = Duration::from_secs(1);
    let mut reported = false;
    loop {
        let started = Instant::now();
        let result = Session::open(target.clone()).and_then(|mut session| {
            reported = false;
            session.serve(&events)
        });
        *lock(&target) = None;
        let error = match result {
            // The receiver is gone, so the app is shutting down.
            Ok(()) => return,
            Err(error) => error,
        };
        // Say it once per outage, not on every retry.
        if !reported {
            log::warn!("session bus unavailable: {error}");
            if events.send(PlatformEvent::Media(None)).is_err() {
                return;
            }
            reported = true;
        }
        if started.elapsed() > Duration::from_secs(60) {
            backoff = Duration::from_secs(1);
        }
        thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

#[derive(Default)]
struct Entry {
    owner: String,
    identity: String,
    state: Player,
    /// Larger means it started playing or changed track more recently.
    active_at: u64,
    /// Position and the wall-clock time it was true.
    position_ms: u64,
    at_ms: u64,
}

struct Art {
    url: String,
    bytes: Option<Arc<[u8]>>,
    fetched: Instant,
}

struct Session {
    conn: Connection,
    target: Shared,
    inbox: Receiver<Msg>,
    art_requests: Sender<String>,
    art_cache: VecDeque<Art>,
    art_pending: bool,
    players: HashMap<String, Entry>,
    active: Option<String>,
    clock: u64,
    read_at: Instant,
    sent: Option<Option<NowPlaying>>,
}

impl Session {
    fn open(target: Shared) -> zbus::Result<Session> {
        let conn = connect(Builder::session())?;
        let (tx, inbox) = mpsc::channel();
        subscribe(&conn, &RULES, tx.clone(), Msg::Signal)?;
        let (art_requests, urls) = mpsc::channel::<String>();
        thread::spawn(move || {
            for url in urls {
                let bytes = art::load(&url);
                if tx.send(Msg::Art(url, bytes)).is_err() {
                    return;
                }
            }
        });
        let mut session = Session {
            conn,
            target,
            inbox,
            art_requests,
            art_cache: VecDeque::new(),
            art_pending: false,
            players: HashMap::new(),
            active: None,
            clock: 0,
            read_at: Instant::now(),
            sent: None,
        };
        let names: Vec<String> = session
            .conn
            .call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "ListNames", &())?
            .body()
            .deserialize()?;
        for name in names.iter().filter(|n| is_player(n)) {
            // A player may exit between listing and asking.
            let owner = session
                .conn
                .call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "GetNameOwner", name)
                .and_then(|reply| reply.body().deserialize::<String>());
            if let Ok(owner) = owner {
                session.add(name, owner);
                session.refresh(name, None);
            }
        }
        Ok(session)
    }

    /// Returns `Ok` when nobody is listening any more, `Err` when the bus is lost.
    fn serve(&mut self, events: &Sender<PlatformEvent>) -> zbus::Result<()> {
        // Players to re-read, with the position from a Seeked signal if any.
        let mut dirty: HashMap<String, Option<u64>> = HashMap::new();
        let mut flush_at: Option<Instant> = None;
        if !self.emit(events) {
            return Ok(());
        }
        loop {
            let playing = self
                .active
                .as_ref()
                .and_then(|n| self.players.get(n))
                .is_some_and(|e| e.state.playing);
            let deadline = flush_at.or_else(|| playing.then(|| self.read_at + RESYNC));
            let next = match deadline {
                Some(at) => self
                    .inbox
                    .recv_timeout(at.saturating_duration_since(Instant::now())),
                None => self
                    .inbox
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
            };
            match next {
                Ok(Msg::Signal(Some(message))) => {
                    let mut changed = false;
                    self.handle(&message, &mut dirty, &mut changed);
                    if changed || !dirty.is_empty() {
                        flush_at.get_or_insert_with(|| Instant::now() + BURST);
                    }
                }
                Ok(Msg::Art(url, bytes)) => {
                    self.art_pending = false;
                    self.art_cache.retain(|a| a.url != url);
                    self.art_cache.push_front(Art {
                        url,
                        bytes,
                        fetched: Instant::now(),
                    });
                    self.art_cache.truncate(ART_CACHE);
                    flush_at.get_or_insert_with(Instant::now);
                }
                Ok(Msg::Signal(None)) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(zbus::Error::Failure("connection closed".into()));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if deadline.is_some_and(|at| Instant::now() >= at)
                || flush_at.is_some_and(|at| Instant::now() >= at)
            {
                if flush_at.take().is_none() {
                    if let Some(name) = &self.active {
                        dirty.entry(name.clone()).or_default();
                    }
                }
                for (name, seeked) in std::mem::take(&mut dirty) {
                    self.refresh(&name, seeked);
                }
                if !self.emit(events) {
                    return Ok(());
                }
            }
        }
    }

    fn handle(
        &mut self,
        message: &Message,
        dirty: &mut HashMap<String, Option<u64>>,
        changed: &mut bool,
    ) {
        let header = message.header();
        let Some(member) = header.member() else {
            return;
        };
        let body = message.body();
        if member.as_str() == "NameOwnerChanged" {
            let Ok((name, _, owner)) = body.deserialize::<(String, String, String)>() else {
                return;
            };
            if !is_player(&name) {
                return;
            }
            self.players.remove(&name);
            if !owner.is_empty() {
                self.add(&name, owner);
                dirty.insert(name, None);
            }
            *changed = true;
            return;
        }
        let Some(sender) = header.sender() else {
            return;
        };
        let seeked = (member.as_str() == "Seeked")
            .then(|| body.deserialize::<i64>().ok())
            .flatten()
            .and_then(|us| u64::try_from(us).ok());
        let names: HashSet<&String> = self
            .players
            .iter()
            .filter(|(_, e)| e.owner == sender.as_str())
            .map(|(name, _)| name)
            .collect();
        for name in names {
            let slot = dirty.entry(name.clone()).or_default();
            *slot = seeked.or(*slot);
        }
    }

    fn add(&mut self, name: &str, owner: String) {
        let identity = get_all(&self.conn, name, PATH, ROOT)
            .ok()
            .and_then(|props| match props.get("Identity") {
                Some(Val::Str(s)) if !s.is_empty() => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_else(|| {
                let short = name.strip_prefix(PREFIX).unwrap_or(name);
                short.split(".instance").next().unwrap_or(short).to_owned()
            });
        self.clock += 1;
        let entry = Entry {
            owner,
            identity,
            active_at: self.clock,
            ..Entry::default()
        };
        self.players.insert(name.to_owned(), entry);
    }

    fn refresh(&mut self, name: &str, seeked_us: Option<u64>) {
        if !self.players.contains_key(name) {
            return;
        }
        let props = get_all(&self.conn, name, PATH, PLAYER);
        let at_ms = now_ms();
        if self.active.as_deref() == Some(name) {
            self.read_at = Instant::now();
        }
        let Some(entry) = self.players.get_mut(name) else {
            return;
        };
        let state = match props {
            Ok(props) => Player::parse(&props),
            Err(error) => {
                log::debug!("cannot read {name}: {error}");
                return;
            }
        };
        let same_track = state.track_id() == entry.state.track_id();
        if !same_track || (state.playing && !entry.state.playing) {
            self.clock += 1;
            entry.active_at = self.clock;
        }
        entry.position_ms = match seeked_us.or(state.position_us) {
            Some(us) => us / 1000,
            // No position reported: carry our own estimate across this update.
            None if same_track => entry
                .state
                .snapshot("", entry.position_ms, entry.at_ms)
                .position_at(at_ms),
            None => 0,
        };
        entry.at_ms = at_ms;
        entry.state = state;
    }

    /// Cached artwork, requesting it first if needed. One request runs at a time,
    /// so skipping through tracks does not queue downloads nobody will see.
    fn artwork(&mut self, url: &str) -> Option<Arc<[u8]>> {
        if url.is_empty() {
            return None;
        }
        if let Some(art) = self.art_cache.iter().find(|a| a.url == url) {
            if art.bytes.is_some() || art.fetched.elapsed() < ART_RETRY {
                return art.bytes.clone();
            }
        }
        if !self.art_pending {
            self.art_pending = self.art_requests.send(url.to_owned()).is_ok();
        }
        None
    }

    /// Publishes the active player. False when the receiver is gone.
    fn emit(&mut self, events: &Sender<PlatformEvent>) -> bool {
        let candidates: Vec<(&str, bool, u64)> = self
            .players
            .iter()
            .filter(|(_, e)| e.state.has_session())
            .map(|(name, e)| (name.as_str(), e.state.playing, e.active_at))
            .collect();
        let active = select_active(&candidates, self.active.as_deref()).map(str::to_owned);
        self.active = active;
        let current = self.active.as_ref().and_then(|name| {
            let e = self.players.get(name)?;
            let shown = e.state.snapshot(&e.identity, e.position_ms, e.at_ms);
            Some((name.clone(), e.state.clone(), shown))
        });
        let snapshot = current.map(|(name, state, mut shown)| {
            shown.artwork = self.artwork(&state.art_url);
            *lock(&self.target) = Some(Target {
                conn: self.conn.clone(),
                name,
                track_path: state.track_path,
                shown: shown.clone(),
            });
            shown
        });
        if snapshot.is_none() {
            *lock(&self.target) = None;
        }
        let changed = match (&self.sent, &snapshot) {
            (Some(Some(old)), Some(new)) => old.differs_from(new),
            (Some(None), None) => false,
            _ => true,
        };
        if !changed {
            return true;
        }
        self.sent = Some(snapshot.clone());
        events.send(PlatformEvent::Media(snapshot)).is_ok()
    }
}

fn is_player(name: &str) -> bool {
    // playerctld mirrors another player, which would be counted twice.
    name.starts_with(PREFIX) && name != "org.mpris.MediaPlayer2.playerctld"
}
