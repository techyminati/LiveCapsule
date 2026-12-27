// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The space bar on an X11 lock screen. Raw key events reach a listener even
//! while the locker holds the keyboard. They are asked for only while the screen
//! is locked, and nothing but a press of the space bar is looked at.

use crate::lock::LockEvent;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
        Arc,
    },
    thread,
};
use x11rb::{
    connection::Connection,
    protocol::{
        xinput::{ConnectionExt as _, EventMask, XIEventMask},
        xproto::ConnectionExt as _,
        Event,
    },
    rust_connection::RustConnection,
};

const SPACE: u32 = 0x20;
/// XInput's "all master devices", so each press is reported once.
const ALL_MASTERS: u16 = 1;

pub struct Space {
    conn: Arc<RustConnection>,
    root: u32,
    listening: Arc<AtomicBool>,
}

fn space_keycode(conn: &RustConnection) -> Option<u32> {
    let (first, last) = (conn.setup().min_keycode, conn.setup().max_keycode);
    let map = conn
        .get_keyboard_mapping(first, last - first + 1)
        .ok()?
        .reply()
        .ok()?;
    let per_key = usize::from(map.keysyms_per_keycode).max(1);
    let index = map.keysyms.chunks(per_key).position(|k| k[0] == SPACE)?;
    Some(u32::from(first) + index as u32)
}

impl Space {
    /// `None` without an X server, or one too old for this.
    pub fn start(events: Sender<LockEvent>) -> Option<Self> {
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        // From 2.1 on, raw events arrive despite another program's grab.
        let version = conn.xinput_xi_query_version(2, 2).ok()?.reply().ok()?;
        if (version.major_version, version.minor_version) < (2, 1) {
            return None;
        }
        let keycode = space_keycode(&conn)?;
        let conn = Arc::new(conn);
        let listening = Arc::new(AtomicBool::new(false));
        let (reader, wanted) = (conn.clone(), listening.clone());
        thread::Builder::new()
            .name("space key".into())
            .spawn(move || {
                while let Ok(event) = reader.wait_for_event() {
                    let pressed =
                        matches!(event, Event::XinputRawKeyPress(e) if e.detail == keycode);
                    if pressed
                        && wanted.load(Ordering::Relaxed)
                        && events.send(LockEvent::Space).is_err()
                    {
                        return;
                    }
                }
            })
            .ok()?;
        Some(Self {
            conn,
            root,
            listening,
        })
    }

    pub fn listen(&self, on: bool) {
        if self.listening.swap(on, Ordering::Relaxed) == on {
            return;
        }
        let mask = if on {
            XIEventMask::RAW_KEY_PRESS
        } else {
            XIEventMask::default()
        };
        let selected = self.conn.xinput_xi_select_events(
            self.root,
            &[EventMask {
                deviceid: ALL_MASTERS,
                mask: vec![mask],
            }],
        );
        if selected.is_err() || self.conn.flush().is_err() {
            log::warn!("cannot listen for the space bar");
        }
    }
}

impl Drop for Space {
    /// The reading thread keeps the connection, so it must be told to stop
    /// being sent keys.
    fn drop(&mut self) {
        self.listen(false);
    }
}
