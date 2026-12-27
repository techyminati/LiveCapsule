// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! NetworkManager for the network's name and GeoClue for the position, both on
//! the system bus. Neither asks this app for a permission here: GeoClue's own
//! agent decides, and a refusal only leaves the locations unmet.

use super::connect;
use crate::places::{Changed, Fix, Permission, Source};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zbus::{
    blocking::{connection::Builder, Connection, MessageIterator},
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const WIFI: u32 = 2;
const ACTIVATED: u32 = 100;
const GEOCLUE: &str = "org.freedesktop.GeoClue2";
const GEOCLUE_PATH: &str = "/org/freedesktop/GeoClue2/Manager";
const GEOCLUE_MANAGER: &str = "org.freedesktop.GeoClue2.Manager";
const CLIENT: &str = "org.freedesktop.GeoClue2.Client";
const LOCATION: &str = "org.freedesktop.GeoClue2.Location";
/// The name of the app's desktop file, by which GeoClue knows it.
const DESKTOP_ID: &str = "livecapsule";
const EXACT: u32 = 8;
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
/// After this a new client is asked for a new position.
const OLD: Duration = Duration::from_secs(30);

/// A position as GeoClue gave it.
#[derive(Clone, Copy)]
struct Reading {
    latitude: f64,
    longitude: f64,
    accuracy: f64,
    taken: SystemTime,
}

fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn property(
    bus: &Connection,
    service: &str,
    path: &str,
    interface: &str,
    name: &str,
) -> zbus::Result<OwnedValue> {
    let reply = bus.call_method(
        Some(service),
        path,
        Some(PROPERTIES),
        "Get",
        &(interface, name),
    )?;
    reply.body().deserialize()
}

fn number(bus: &Connection, path: &str, interface: &str, name: &str) -> Option<u32> {
    u32::try_from(property(bus, NM, path, interface, name).ok()?).ok()
}

/// The name of the network of the first Wi-Fi device that is connected. One
/// that is not text cannot be told apart safely, so it counts as none.
fn ssid(bus: &Connection) -> Option<String> {
    let reply = bus
        .call_method(Some(NM), NM_PATH, Some(NM), "GetDevices", &())
        .ok()?;
    let devices: Vec<OwnedObjectPath> = reply.body().deserialize().ok()?;
    devices.iter().find_map(|device| {
        let device = device.as_str();
        if number(bus, device, DEVICE, "DeviceType")? != WIFI
            || number(bus, device, DEVICE, "State")? != ACTIVATED
        {
            return None;
        }
        let point = property(bus, NM, device, WIRELESS, "ActiveAccessPoint").ok()?;
        let point = OwnedObjectPath::try_from(point).ok()?;
        // "/" means none.
        if point.as_str() == "/" {
            return None;
        }
        let name = property(bus, NM, point.as_str(), ACCESS_POINT, "Ssid").ok()?;
        String::from_utf8(Vec::<u8>::try_from(name).ok()?).ok()
    })
}

fn add_match(bus: &Connection, rule: &str) -> zbus::Result<()> {
    bus.call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "AddMatch", &rule)
        .map(drop)
}

/// A thread that listens on a connection of its own, until that is closed.
struct Listener {
    bus: Connection,
    alive: Arc<AtomicBool>,
}

impl Listener {
    fn start(run: impl FnOnce(Connection) -> zbus::Result<()> + Send + 'static) -> Option<Self> {
        let bus = connect(Builder::system()).ok()?;
        let alive = Arc::new(AtomicBool::new(true));
        let (own, flag) = (bus.clone(), alive.clone());
        let spawned = thread::Builder::new()
            .name("places-bus".into())
            .spawn(move || {
                if let Err(error) = run(own) {
                    log::debug!("places: {error}");
                }
                flag.store(false, Ordering::SeqCst);
            });
        spawned.ok()?;
        Some(Self { bus, alive })
    }

    fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.bus.clone().close();
    }
}

/// Says when the connection to a network may have changed.
fn watch_network(bus: Connection, changed: &Changed) -> zbus::Result<()> {
    let messages = MessageIterator::from(&bus);
    for rule in [
        format!("type='signal',sender='{NM}',interface='{DEVICE}',member='StateChanged'"),
        format!("type='signal',sender='{NM}',interface='{PROPERTIES}',arg0='{WIRELESS}'"),
        format!("type='signal',sender='{DBUS}',member='NameOwnerChanged',arg0='{NM}'"),
    ] {
        add_match(&bus, &rule)?;
    }
    // Whatever happened before the listening began.
    changed();
    for message in messages {
        let Ok(message) = message else { break };
        if message.message_type() == Type::Signal {
            changed();
        }
    }
    // The bus is gone, and the name with it.
    changed();
    Ok(())
}

#[derive(Default)]
struct Position {
    reading: Mutex<Option<Reading>>,
    refused: AtomicBool,
}

fn read_location(bus: &Connection, path: &str) -> Option<Reading> {
    let get = |name| property(bus, GEOCLUE, path, LOCATION, name).ok();
    let float = |name| f64::try_from(get(name)?).ok();
    let (seconds, micros) = <(u64, u64)>::try_from(get("Timestamp")?).ok()?;
    let since = Duration::from_secs(seconds).checked_add(Duration::from_micros(micros))?;
    Some(Reading {
        latitude: float("Latitude")?,
        longitude: float("Longitude")?,
        accuracy: float("Accuracy")?,
        taken: UNIX_EPOCH.checked_add(since)?,
    })
}

/// Runs one GeoClue client, which lives as long as its connection.
fn watch_location(bus: Connection, position: &Position, changed: &Changed) -> zbus::Result<()> {
    let reply = bus.call_method(
        Some(GEOCLUE),
        GEOCLUE_PATH,
        Some(GEOCLUE_MANAGER),
        "CreateClient",
        &(),
    )?;
    let client: OwnedObjectPath = reply.body().deserialize()?;
    let client = client.as_str();
    let set = |name: &str, value: Value<'_>| {
        bus.call_method(
            Some(GEOCLUE),
            client,
            Some(PROPERTIES),
            "Set",
            &(CLIENT, name, value),
        )
        .map(drop)
    };
    set("DesktopId", Value::from(DESKTOP_ID))?;
    set("RequestedAccuracyLevel", Value::from(EXACT))?;
    let messages = MessageIterator::from(&bus);
    add_match(
        &bus,
        &format!("type='signal',sender='{GEOCLUE}',path='{client}'"),
    )?;
    if let Err(error) = bus.call_method(Some(GEOCLUE), client, Some(CLIENT), "Start", &()) {
        if matches!(&error, zbus::Error::MethodError(name, ..)
            if name.as_str() == "org.freedesktop.DBus.Error.AccessDenied")
        {
            position.refused.store(true, Ordering::SeqCst);
            changed();
        }
        return Err(error);
    }
    for message in messages {
        let Ok(message) = message else { break };
        let header = message.header();
        if header
            .member()
            .is_none_or(|m| m.as_str() != "LocationUpdated")
        {
            continue;
        }
        let Ok((_, new)) = message
            .body()
            .deserialize::<(OwnedObjectPath, OwnedObjectPath)>()
        else {
            continue;
        };
        if let Some(reading) = read_location(&bus, new.as_str()) {
            *hold(&position.reading) = Some(reading);
            changed();
        }
    }
    Ok(())
}

struct System {
    changed: Changed,
    bus: Option<Connection>,
    network: Option<Listener>,
    location: Option<Listener>,
    position: Arc<Position>,
}

pub fn system(changed: Changed) -> Box<dyn Source> {
    Box::new(System {
        changed,
        bus: None,
        network: None,
        location: None,
        position: Arc::default(),
    })
}

impl System {
    fn start_location(&mut self) {
        self.position = Arc::default();
        let (position, changed) = (self.position.clone(), self.changed.clone());
        self.location = Listener::start(move |bus| watch_location(bus, &position, &changed));
    }
}

impl Source for System {
    fn watch(&mut self, places: bool, location: bool) {
        if !places {
            self.network = None;
            self.bus = None;
        } else if !self.network.as_ref().is_some_and(Listener::alive) {
            let changed = self.changed.clone();
            self.network = Listener::start(move |bus| watch_network(bus, &changed));
        }
        // Started by `request_fix`.
        if !location {
            self.location = None;
            self.position = Arc::default();
        }
    }

    fn permission(&mut self) -> Permission {
        Permission::Granted
    }

    fn ask_permission(&mut self) {}

    fn network(&mut self) -> Option<String> {
        if self.bus.is_none() {
            self.bus = connect(Builder::system()).ok();
        }
        let name = ssid(self.bus.as_ref()?);
        if name.is_none() {
            // Connect anew next time, in case the bus was restarted.
            self.bus = None;
        }
        name
    }

    fn request_fix(&mut self) {
        let running = self.location.as_ref().is_some_and(Listener::alive);
        let old = hold(&self.position.reading)
            .is_some_and(|r| r.taken.elapsed().is_ok_and(|age| age > OLD));
        // One that has not answered yet is left to do so.
        if !running || old {
            self.start_location();
        }
    }

    fn fix(&mut self, now: Instant) -> Option<Fix> {
        let r = (*hold(&self.position.reading))?;
        Fix::stamped(now, r.latitude, r.longitude, r.accuracy, r.taken)
    }

    fn location_refused(&self) -> bool {
        self.position.refused.load(Ordering::SeqCst)
    }
}
