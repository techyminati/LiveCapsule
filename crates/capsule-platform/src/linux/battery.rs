// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Headphone batteries from UPower, then from BlueZ.

use super::{connect, get_all, val};
use crate::battery::{self, Target};
use crate::linux_parse::{
    bluez_peripheral, peripheral_battery, upower_peripheral, Peripheral, Props,
};
use std::collections::HashMap;
use zbus::{
    blocking::{connection::Builder, Connection},
    zvariant::{OwnedObjectPath, OwnedValue},
};

const UPOWER: &str = "org.freedesktop.UPower";

type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

/// Connects each time: looks are minutes apart.
pub fn read(target: &Target) -> Option<u8> {
    let conn = connect(Builder::system())
        .map_err(|error| log::debug!("no system bus: {error}"))
        .ok()?;
    // Either service may be missing, which leaves the other.
    let sources = [upower, bluez].map(|source| {
        source(&conn).unwrap_or_else(|error| {
            log::debug!("cannot list batteries: {error}");
            Vec::new()
        })
    });
    let address = battery::address(&target.id);
    peripheral_battery(&sources, address.as_deref(), &target.name)
}

fn upower(conn: &Connection) -> zbus::Result<Vec<Peripheral>> {
    let reply = conn.call_method(
        Some(UPOWER),
        "/org/freedesktop/UPower",
        Some(UPOWER),
        "EnumerateDevices",
        &(),
    )?;
    let paths: Vec<OwnedObjectPath> = reply.body().deserialize()?;
    Ok(paths
        .iter()
        // A device may vanish between being listed and being read.
        .filter_map(|path| {
            let device = "org.freedesktop.UPower.Device";
            get_all(conn, UPOWER, path.as_str(), device).ok()
        })
        .filter_map(|device| upower_peripheral(&device))
        .collect())
}

fn bluez(conn: &Connection) -> zbus::Result<Vec<Peripheral>> {
    let reply = conn.call_method(
        Some("org.bluez"),
        "/",
        Some("org.freedesktop.DBus.ObjectManager"),
        "GetManagedObjects",
        &(),
    )?;
    let objects: Objects = reply.body().deserialize()?;
    Ok(objects
        .into_values()
        .filter_map(|interfaces| {
            let interfaces = interfaces
                .into_iter()
                .map(|(name, props)| {
                    let props: Props = props.iter().map(|(k, v)| (k.clone(), val(v))).collect();
                    (name, props)
                })
                .collect();
            bluez_peripheral(&interfaces)
        })
        .collect())
}
