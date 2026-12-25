// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

mod art;
pub mod audio;
mod battery;
pub mod media;
pub mod microphone;
pub mod power;
pub mod privacy;

use crate::linux_parse::{Props, Val};
use std::{collections::HashMap, sync::mpsc::Sender, thread, time::Duration};
use zbus::{
    blocking::{connection::Builder, Connection, MessageIterator},
    message::{Message, Type},
    zvariant::{OwnedValue, Value},
};

const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";

/// Connects with a reply timeout, so one frozen service cannot hang a backend.
fn connect(builder: zbus::Result<Builder<'_>>) -> zbus::Result<Connection> {
    builder?.method_timeout(Duration::from_secs(2)).build()
}

/// Forwards signals matching `rules` into `tx`, then one `None` when the bus goes away.
///
/// A separate thread drains the connection because zbus stops reading the socket
/// while its queue is full, which would deadlock calls made by the consumer.
fn subscribe<T: Send + 'static>(
    conn: &Connection,
    rules: &[&str],
    tx: Sender<T>,
    wrap: fn(Option<Message>) -> T,
) -> zbus::Result<()> {
    let messages = MessageIterator::from(conn);
    thread::spawn(move || {
        for message in messages {
            let Ok(message) = message else { break };
            if message.message_type() == Type::Signal && tx.send(wrap(Some(message))).is_err() {
                return;
            }
        }
        let _ = tx.send(wrap(None));
    });
    for rule in rules {
        conn.call_method(Some(DBUS), DBUS_PATH, Some(DBUS), "AddMatch", rule)?;
    }
    Ok(())
}

fn get_all(conn: &Connection, dest: &str, path: &str, interface: &str) -> zbus::Result<Props> {
    let reply = conn.call_method(
        Some(dest),
        path,
        Some("org.freedesktop.DBus.Properties"),
        "GetAll",
        &interface,
    )?;
    let props: HashMap<String, OwnedValue> = reply.body().deserialize()?;
    Ok(props.iter().map(|(k, v)| (k.clone(), val(v))).collect())
}

fn val(value: &Value<'_>) -> Val {
    match value {
        Value::Bool(b) => Val::Bool(*b),
        Value::U8(n) => Val::UInt((*n).into()),
        Value::U16(n) => Val::UInt((*n).into()),
        Value::U32(n) => Val::UInt((*n).into()),
        Value::U64(n) => Val::UInt(*n),
        Value::I16(n) => Val::Int((*n).into()),
        Value::I32(n) => Val::Int((*n).into()),
        Value::I64(n) => Val::Int(*n),
        Value::F64(f) => Val::Float(*f),
        Value::Str(s) => Val::Str(s.to_string()),
        Value::ObjectPath(p) => Val::Str(p.to_string()),
        Value::Value(inner) => val(inner),
        Value::Array(items) => Val::List(items.iter().map(val).collect()),
        Value::Dict(dict) => Val::Dict(
            dict.iter()
                .filter_map(|(k, v)| match val(k) {
                    Val::Str(k) => Some((k, val(v))),
                    _ => None,
                })
                .collect(),
        ),
        _ => Val::Other,
    }
}
