// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use super::{connect, get_all, subscribe};
use crate::linux_parse::{sysfs_power, upower_power, Supply, Val};
use capsule_core::{PlatformEvent, PowerState};
use std::{
    fs,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};
use zbus::{
    blocking::{connection::Builder, Connection},
    message::Message,
};

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const DEVICE: &str = "org.freedesktop.UPower.Device";
const DEVICE_PATH: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const FALLBACK_PERIOD: Duration = Duration::from_secs(30);
const RULES: [&str; 2] = [
    "type='signal',sender='org.freedesktop.UPower',\
     interface='org.freedesktop.DBus.Properties',member='PropertiesChanged'",
    "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',\
     member='NameOwnerChanged',arg0='org.freedesktop.UPower'",
];

pub fn spawn(events: Sender<PlatformEvent>) {
    thread::spawn(move || run(events));
}

struct Bus {
    conn: Connection,
    signals: Receiver<Option<Message>>,
}

impl Bus {
    fn open() -> zbus::Result<Bus> {
        let conn = connect(Builder::system())?;
        let (tx, signals) = mpsc::channel();
        subscribe(&conn, &RULES, tx, |message| message)?;
        Ok(Bus { conn, signals })
    }

    fn read(&self) -> zbus::Result<Option<PowerState>> {
        let device = get_all(&self.conn, UPOWER, DEVICE_PATH, DEVICE)?;
        let daemon = get_all(&self.conn, UPOWER, UPOWER_PATH, UPOWER)?;
        let on_battery = daemon.get("OnBattery").and_then(Val::flag).unwrap_or(false);
        Ok(upower_power(&device, on_battery))
    }

    /// Blocks until something relevant changes. False when the bus is gone.
    fn wait(&self, timeout: Option<Duration>) -> bool {
        loop {
            let next = match timeout {
                Some(t) => self.signals.recv_timeout(t),
                None => self
                    .signals
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
            };
            match next {
                Ok(Some(message)) if !relevant(&message) => continue,
                Ok(Some(_)) => {
                    // UPower updates several properties and objects at once.
                    thread::sleep(Duration::from_millis(80));
                    return self.signals.try_iter().all(|m| m.is_some());
                }
                Err(RecvTimeoutError::Timeout) => return true,
                Ok(None) | Err(RecvTimeoutError::Disconnected) => return false,
            }
        }
    }
}

fn relevant(message: &Message) -> bool {
    let header = message.header();
    match header.path() {
        Some(path) => [UPOWER_PATH, DEVICE_PATH, "/org/freedesktop/DBus"].contains(&path.as_str()),
        None => false,
    }
}

fn run(events: Sender<PlatformEvent>) {
    let mut bus: Option<Bus> = None;
    let mut last: Option<Option<PowerState>> = None;
    let mut warned = false;
    loop {
        if bus.is_none() {
            bus = match Bus::open() {
                Ok(bus) => Some(bus),
                Err(error) => {
                    if !warned {
                        log::warn!("system bus unavailable, reading sysfs: {error}");
                        warned = true;
                    }
                    None
                }
            };
        }
        let upower = bus.as_ref().and_then(|b| b.read().ok());
        // With UPower every change is signalled; without it sysfs has to be polled.
        let timeout = upower.is_none().then_some(FALLBACK_PERIOD);
        let state = upower.unwrap_or_else(read_sysfs);
        if last != Some(state) {
            if events.send(PlatformEvent::Power(state)).is_err() {
                return;
            }
            last = Some(state);
        }
        match &bus {
            Some(open) => {
                if !open.wait(timeout) {
                    log::warn!("lost the system bus");
                    bus = None;
                    thread::sleep(Duration::from_secs(5));
                }
            }
            None => thread::sleep(FALLBACK_PERIOD),
        }
    }
}

fn read_sysfs() -> Option<PowerState> {
    let entries = fs::read_dir("/sys/class/power_supply").ok()?;
    let supplies: Vec<Supply> = entries
        .filter_map(Result::ok)
        .map(|entry| {
            let dir = entry.path();
            let read = |name: &str| {
                fs::read_to_string(dir.join(name))
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default()
            };
            Supply {
                kind: read("type"),
                scope: read("scope"),
                status: read("status"),
                capacity: read("capacity").parse().ok(),
                online: read("online") == "1",
            }
        })
        .collect();
    sysfs_power(&supplies)
}
