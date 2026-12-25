// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Looks for another app's fullscreen window on our monitor. Windows belong to
//! other clients and may be gone before a request reaches them, so their errors
//! are expected and dropped without a word.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use super::geometry::{covering, undecorated, Bounds, Candidate};
use super::{text, Atoms};

#[derive(Default)]
pub struct Watcher {
    /// The windows whose changes we asked to hear about.
    watched: Vec<xproto::Window>,
    covering: Option<xproto::Window>,
}

impl Watcher {
    pub fn watches(&self, window: xproto::Window) -> bool {
        self.watched.contains(&window)
    }

    /// Whether some window covers `monitor` now.
    pub fn check(
        &mut self,
        conn: &RustConnection,
        root: xproto::Window,
        own: xproto::Window,
        atoms: &Atoms,
        monitor: Bounds,
    ) -> Result<bool, String> {
        let first = |property| property32(conn, root, property).map(|v| v?.first().copied());
        let active =
            first(atoms._NET_ACTIVE_WINDOW)?.filter(|&w| w != x11rb::NONE && w != root && w != own);
        let desktop = first(atoms._NET_CURRENT_DESKTOP)?;
        // Selected before looking, so that no change slips in between.
        self.watch(conn, [active, self.covering])?;
        let look = |window: Option<xproto::Window>| -> Result<_, String> {
            let Some(window) = window else {
                return Ok(None);
            };
            Ok(inspect(conn, root, atoms, window, desktop)?.map(|c| (window, c)))
        };
        let previous = self.covering.filter(|&w| Some(w) != active);
        self.covering = covering(look(active)?, look(previous)?, &monitor);
        self.watch(conn, [active, self.covering])?;
        Ok(self.covering.is_some())
    }

    pub fn stop(&mut self, conn: &RustConnection) -> Result<(), String> {
        self.covering = None;
        self.watch(conn, [None, None])
    }

    fn watch(
        &mut self,
        conn: &RustConnection,
        wanted: [Option<xproto::Window>; 2],
    ) -> Result<(), String> {
        let mut windows: Vec<_> = wanted.into_iter().flatten().collect();
        windows.dedup();
        let select = |window, mask| -> Result<(), String> {
            conn.change_window_attributes(
                window,
                &xproto::ChangeWindowAttributesAux::new().event_mask(mask),
            )
            .map_err(text)?
            .ignore_error();
            Ok(())
        };
        for &old in self.watched.iter().filter(|w| !windows.contains(w)) {
            select(old, xproto::EventMask::NO_EVENT)?;
        }
        for &new in windows.iter().filter(|w| !self.watched.contains(w)) {
            select(
                new,
                xproto::EventMask::PROPERTY_CHANGE | xproto::EventMask::STRUCTURE_NOTIFY,
            )?;
        }
        conn.flush().map_err(text)?;
        self.watched = windows;
        Ok(())
    }
}

/// `None` when the property cannot be read, as for a window that is gone.
fn property32(
    conn: &RustConnection,
    window: xproto::Window,
    property: xproto::Atom,
) -> Result<Option<Vec<u32>>, String> {
    let reply = conn
        .get_property(false, window, property, xproto::AtomEnum::ANY, 0, 64)
        .map_err(text)?
        .reply();
    Ok(reply.ok().and_then(|r| r.value32().map(Iterator::collect)))
}

fn inspect(
    conn: &RustConnection,
    root: xproto::Window,
    atoms: &Atoms,
    window: xproto::Window,
    current_desktop: Option<u32>,
) -> Result<Option<Candidate>, String> {
    let attributes = conn.get_window_attributes(window).map_err(text)?;
    let geometry = conn.get_geometry(window).map_err(text)?;
    let origin = conn
        .translate_coordinates(window, root, 0, 0)
        .map_err(text)?;
    // Every reply is taken: an error left behind would arrive as an event.
    let (attributes, geometry, origin) = (attributes.reply(), geometry.reply(), origin.reply());
    let (Ok(attributes), Ok(geometry), Ok(origin)) = (attributes, geometry, origin) else {
        return Ok(None);
    };
    let list = |property| property32(conn, window, property).map(Option::unwrap_or_default);
    let state = list(atoms._NET_WM_STATE)?;
    let kind = list(atoms._NET_WM_WINDOW_TYPE)?;
    let desktop = list(atoms._NET_WM_DESKTOP)?.first().copied();
    let motif = list(atoms._MOTIF_WM_HINTS)?;

    let has = |atom| state.contains(&atom);
    let elsewhere = matches!(
        (desktop, current_desktop),
        (Some(own), Some(current)) if own != current && own != u32::MAX
    );
    Ok(Some(Candidate {
        bounds: Bounds {
            x: i32::from(origin.dst_x),
            y: i32::from(origin.dst_y),
            width: i32::from(geometry.width),
            height: i32::from(geometry.height),
        },
        shown: attributes.map_state == xproto::MapState::VIEWABLE
            && !has(atoms._NET_WM_STATE_HIDDEN)
            && !elsewhere,
        ignored: kind.contains(&atoms._NET_WM_WINDOW_TYPE_DESKTOP)
            || kind.contains(&atoms._NET_WM_WINDOW_TYPE_DOCK),
        fullscreen: has(atoms._NET_WM_STATE_FULLSCREEN),
        maximized: has(atoms._NET_WM_STATE_MAXIMIZED_VERT)
            && has(atoms._NET_WM_STATE_MAXIMIZED_HORZ),
        bare: attributes.override_redirect || undecorated(&motif),
    }))
}
