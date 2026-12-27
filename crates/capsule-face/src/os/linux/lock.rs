// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! logind knows whether the session is locked and can tell its locker to let
//! go. The session's owner may ask for that without authenticating, so no
//! password is ever kept.

use super::{connect, space::Space};
use crate::linux_pure::session::{self, Locker, Session, Signal};
use crate::lock::{Lock, LockEvent, Readiness};
use crate::vault::Secret;
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::MetadataExt,
    sync::{
        mpsc::{self, Sender},
        Arc, Mutex, PoisonError,
    },
    thread,
    time::Duration,
};
use zbus::{
    blocking::{connection::Builder, Connection, MessageIterator},
    message::{Message, Type},
    zvariant::{OwnedObjectPath, OwnedValue},
};

const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const UNSUPPORTED: &str = "this desktop's lock screen cannot be unlocked from outside";
const SILENT_SAVERS: [&str; 3] = [
    "org.cinnamon.ScreenSaver",
    "org.xfce.ScreenSaver",
    "org.mate.ScreenSaver",
];
/// The names a screen saver reports itself under.
const SAVERS: [&str; 5] = [
    "org.freedesktop.ScreenSaver",
    "org.gnome.ScreenSaver",
    "org.cinnamon.ScreenSaver",
    "org.mate.ScreenSaver",
    "org.xfce.ScreenSaver",
];

#[derive(Default)]
struct System {
    keys: Arc<Mutex<Keys>>,
    /// Kept open, since a scan asks many times a second.
    asking: Mutex<Option<(Buses, OwnedObjectPath)>>,
}

pub fn system() -> Arc<dyn Lock> {
    Arc::new(System::default())
}

/// Whether to listen for the space bar: only when that is wanted, and only
/// while the screen is locked.
#[derive(Default)]
struct Keys {
    wanted: bool,
    locked: bool,
    space: Option<Space>,
}

impl Keys {
    fn change(keys: &Mutex<Self>, change: impl FnOnce(&mut Self)) {
        let mut keys = keys.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut keys);
        if let Some(space) = &keys.space {
            space.listen(keys.wanted && keys.locked);
        }
    }
}

type Props = HashMap<String, OwnedValue>;

fn properties(bus: &Connection, path: &str, interface: &str) -> zbus::Result<Props> {
    bus.call_method(Some(LOGIND), path, Some(PROPERTIES), "GetAll", &interface)?
        .body()
        .deserialize()
}

fn string(props: &Props, name: &str) -> String {
    props
        .get(name)
        .and_then(|v| <&str>::try_from(v).ok())
        .unwrap_or_default()
        .to_owned()
}

fn flag(props: &Props, name: &str) -> bool {
    props
        .get(name)
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}

/// This process's own user, as the owner of its own `/proc` folder.
fn uid() -> Option<u32> {
    fs::metadata("/proc/self").ok().map(|m| m.uid())
}

/// Our desktop session and its object path.
fn find_session(bus: &Connection) -> Option<(Session, OwnedObjectPath)> {
    let uid = uid()?;
    let reply = bus
        .call_method(
            Some(LOGIND),
            MANAGER_PATH,
            Some(MANAGER),
            "ListSessions",
            &(),
        )
        .ok()?;
    let listed: Vec<(String, u32, String, String, OwnedObjectPath)> =
        reply.body().deserialize().ok()?;
    let mut paths = HashMap::new();
    let mut sessions = Vec::new();
    for (id, owner, _, _, path) in listed {
        if owner != uid {
            continue;
        }
        let Ok(props) = properties(bus, path.as_str(), SESSION) else {
            continue;
        };
        sessions.push(Session {
            id: id.clone(),
            uid: owner,
            kind: string(&props, "Type"),
            class: string(&props, "Class"),
            state: string(&props, "State"),
            active: flag(&props, "Active"),
            remote: flag(&props, "Remote"),
        });
        paths.insert(id, path);
    }
    let named = std::env::var("XDG_SESSION_ID").ok();
    let display = display_session(bus, uid);
    let chosen = session::choose(uid, named.as_deref(), display.as_deref(), &sessions)?.clone();
    let path = paths.remove(&chosen.id)?;
    Some((chosen, path))
}

/// The session logind counts as the user's graphical one.
fn display_session(bus: &Connection, uid: u32) -> Option<String> {
    let reply = bus
        .call_method(Some(LOGIND), MANAGER_PATH, Some(MANAGER), "GetUser", &uid)
        .ok()?;
    let user: OwnedObjectPath = reply.body().deserialize().ok()?;
    let props = properties(bus, user.as_str(), "org.freedesktop.login1.User").ok()?;
    let value = props.get("Display")?.try_clone().ok()?;
    let (id, _): (String, OwnedObjectPath) = value.try_into().ok()?;
    Some(id).filter(|id| !id.is_empty())
}

/// The commands the person is running.
fn processes(uid: u32) -> Vec<String> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.metadata().is_ok_and(|m| m.uid() == uid))
        .filter_map(|e| fs::read_to_string(e.path().join("comm")).ok())
        .map(|name| name.trim_end().to_owned())
        .collect()
}

fn locker(session_bus: Option<&Connection>) -> Locker {
    let names: Vec<String> = session_bus
        .and_then(|bus| {
            bus.call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "ListNames", &())
                .ok()?
                .body()
                .deserialize()
                .ok()
        })
        .unwrap_or_default();
    session::locker(&names, &uid().map(processes).unwrap_or_default())
}

struct Buses {
    system: Connection,
    session: Option<Connection>,
}

impl Buses {
    fn open() -> zbus::Result<Self> {
        Ok(Self {
            system: connect(Builder::system())?,
            session: connect(Builder::session()).ok(),
        })
    }

    /// From logind's hint, and from the screen saver for the desktops that do
    /// not set it. An error when logind does not answer.
    fn ask(&self, path: &str) -> zbus::Result<bool> {
        let hint = flag(&properties(&self.system, path, SESSION)?, "LockedHint");
        Ok(hint || self.session.as_ref().is_some_and(saver_active))
    }

    fn locked(&self, path: &str) -> bool {
        self.ask(path).unwrap_or(false)
    }
}

/// Asks the screen savers of Cinnamon, Xfce, and MATE, which do not tell logind.
fn saver_active(bus: &Connection) -> bool {
    SILENT_SAVERS.iter().any(|&name| {
        // Only one that is running, so that asking never starts one.
        let owned = bus
            .call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "NameHasOwner", &name)
            .ok()
            .and_then(|reply| reply.body().deserialize::<bool>().ok());
        // The object path spells the name with slashes.
        let path = format!("/{}", name.replace('.', "/"));
        owned == Some(true)
            && bus
                .call_method(Some(name), path.as_str(), Some(name), "GetActive", &())
                .ok()
                .and_then(|reply| reply.body().deserialize::<bool>().ok())
                == Some(true)
    })
}

/// Forwards signals matching `rules` into `tx`, then one `None` when the bus
/// goes away. A thread of its own, so that calls never wait behind signals.
fn subscribe(bus: &Connection, rules: &[String], tx: Sender<Option<Message>>) -> zbus::Result<()> {
    let messages = MessageIterator::from(bus);
    thread::spawn(move || {
        for message in messages {
            let Ok(message) = message else { break };
            if message.message_type() == Type::Signal && tx.send(Some(message)).is_err() {
                return;
            }
        }
        let _ = tx.send(None);
    });
    for rule in rules {
        bus.call_method(
            Some(DBUS),
            DBUS_PATH,
            Some(DBUS),
            "AddMatch",
            &rule.as_str(),
        )?;
    }
    Ok(())
}

/// What a signal tells us, if anything.
fn classify(message: &Message, session_path: &str) -> Option<Signal> {
    let header = message.header();
    let interface = header.interface()?.as_str();
    let member = header.member()?.as_str();
    let ours = header.path().is_some_and(|p| p.as_str() == session_path);
    let value = || message.body().deserialize::<bool>().ok();
    match (interface, member) {
        (SESSION, "Lock" | "Unlock") | (PROPERTIES, "PropertiesChanged") if ours => {
            Some(Signal::Changed)
        }
        (MANAGER, "PrepareForSleep") => value().map(Signal::Sleep),
        ("org.gnome.ScreenSaver", "WakeUpScreen") => Some(Signal::WakeUp),
        (name, "ActiveChanged") if SAVERS.contains(&name) => value().map(Signal::Saver),
        _ => None,
    }
}

/// Reports until nobody listens (`Ok`) or a bus is lost (`Err`).
fn run(events: &Sender<LockEvent>, keys: &Mutex<Keys>) -> zbus::Result<()> {
    let buses = Buses::open()?;
    let Some((session, path)) = find_session(&buses.system) else {
        return Err(zbus::Error::Failure("no desktop session".into()));
    };
    let path = path.as_str();
    let (tx, signals) = mpsc::channel();
    let rules = [
        format!("type='signal',sender='{LOGIND}',path='{path}'"),
        format!("type='signal',sender='{LOGIND}',member='PrepareForSleep'"),
    ];
    subscribe(&buses.system, &rules, tx.clone())?;
    if let Some(bus) = &buses.session {
        let rules = SAVERS.map(|name| format!("type='signal',interface='{name}'"));
        subscribe(bus, &rules, tx)?;
    }
    // Wayland shows no program the keys of the lock screen.
    let space = (session.kind != "wayland")
        .then(|| Space::start(events.clone()))
        .flatten();
    let mut locked = buses.locked(path);
    Keys::change(keys, |k| k.space = space);
    loop {
        Keys::change(keys, |k| k.locked = locked);
        let Ok(Some(message)) = signals.recv() else {
            return Err(zbus::Error::Failure("lost the bus".into()));
        };
        let Some(signal) = classify(&message, path) else {
            continue;
        };
        let now = buses.locked(path);
        for event in session::events(signal, locked, now) {
            if events.send(event).is_err() {
                return Ok(());
            }
        }
        locked = now;
    }
}

impl Lock for System {
    fn watch(&self, events: Sender<LockEvent>) {
        let keys = self.keys.clone();
        let spawned = thread::Builder::new().name("lock".into()).spawn(move || {
            let mut warned = false;
            while let Err(error) = run(&events, &keys) {
                // Dropping it stops the listening.
                Keys::change(&keys, |k| k.space = None);
                if !warned {
                    log::warn!("cannot watch the lock screen: {error}");
                    warned = true;
                }
                thread::sleep(Duration::from_secs(5));
            }
        });
        if let Err(error) = spawned {
            log::warn!("cannot watch the lock screen: {error}");
        }
    }

    fn watch_space(&self, on: bool) {
        Keys::change(&self.keys, |k| k.wanted = on);
    }

    fn is_locked(&self) -> bool {
        let mut asking = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((buses, path)) = asking.as_ref() {
            if let Ok(locked) = buses.ask(path.as_str()) {
                return locked;
            }
        }
        // The first time, or the bus or the session went away.
        *asking = Buses::open().ok().and_then(|buses| {
            let (_, path) = find_session(&buses.system)?;
            Some((buses, path))
        });
        asking
            .as_ref()
            .is_some_and(|(buses, path)| buses.locked(path.as_str()))
    }

    fn needs_password(&self) -> bool {
        false
    }

    fn readiness(&self) -> Readiness {
        let supported = Buses::open().is_ok_and(|buses| {
            find_session(&buses.system).is_some() && locker(buses.session.as_ref()).unlocks()
        });
        if supported {
            Readiness::Ready
        } else {
            Readiness::Unsupported
        }
    }

    fn set_up(&self) -> Result<(), String> {
        match self.readiness() {
            Readiness::Unsupported => Err(UNSUPPORTED.into()),
            _ => Ok(()),
        }
    }

    fn tear_down(&self) -> Result<(), String> {
        Ok(())
    }

    fn unlock(&self, _password: Option<&Secret>) -> Result<(), String> {
        let buses = Buses::open().map_err(|e| format!("system bus: {e}"))?;
        let (session, path) = find_session(&buses.system).ok_or("no desktop session")?;
        if !locker(buses.session.as_ref()).unlocks() {
            return Err(UNSUPPORTED.into());
        }
        if !buses.locked(path.as_str()) {
            return Err("the screen is not locked".into());
        }
        buses
            .system
            .call_method(
                Some(LOGIND),
                MANAGER_PATH,
                Some(MANAGER),
                "UnlockSession",
                &session.id,
            )
            .map(drop)
            .map_err(|e| format!("logind would not unlock: {e}"))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "asks the running desktop, and unlocks it if it is locked"]
    fn unlocks_after_ten_seconds() {
        let lock = super::system();
        println!("{:?}, locked: {}", lock.readiness(), lock.is_locked());
        let (events, seen) = std::sync::mpsc::channel();
        lock.watch(events);
        println!("lock the screen now");
        std::thread::sleep(std::time::Duration::from_secs(10));
        println!("locked: {}, {:?}", lock.is_locked(), lock.unlock(None));
        std::thread::sleep(std::time::Duration::from_secs(2));
        println!("{:?}", seen.try_iter().collect::<Vec<_>>());
    }
}
