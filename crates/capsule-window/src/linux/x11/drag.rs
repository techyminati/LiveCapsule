// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! XDND, both ways: files dropped onto the window, and the shelf's files
//! dragged off it. Window ids and properties of other clients are never
//! trusted: a request about one that fails only ends the drag.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use capsule_core::{FileDrag, Island};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::wrapper::ConnectionExt as _;

use super::xdnd::{self, Release};
use super::{text, Window};
use crate::linux::dnd::{
    existing_files, uri_list, Incoming, FINISH_TIMEOUT, LIST_TIMEOUT, MAX_LIST,
};

/// How often to check that the source of a drag is still there.
const WATCH_EVERY: Duration = Duration::from_millis(500);
/// How long a target gets to answer the last position after the release.
const STATUS_TIMEOUT: Duration = Duration::from_secs(2);
/// Windows are nested a few deep; this ends a walk through a broken tree.
const MAX_DEPTH: usize = 32;
const ESCAPE_KEYSYM: u32 = 0xff1b;
/// Glyph of the hand in the core cursor font; its mask is the next one.
const HAND: u16 = 60;

/// A drag from another client over the window.
struct Inbound {
    source: xproto::Window,
    offers_uris: bool,
    logic: Incoming,
    /// The timestamp the list was asked for with.
    requested: Option<u32>,
    /// The list so far, when it comes in pieces.
    pieces: Option<Vec<u8>>,
    dropped: bool,
    /// Gives up on a drop whose list does not come.
    deadline: Option<Instant>,
    watch_at: Instant,
}

#[derive(Clone, Copy, PartialEq)]
struct Target {
    window: xproto::Window,
    /// `window`, or its proxy.
    send_to: xproto::Window,
    version: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Dragging,
    /// Released, waiting for the target's last answer.
    Releasing(Instant),
    /// Waiting for `XdndFinished`.
    Dropped(Instant),
}

/// The island's own drag.
struct Outbound {
    phase: Phase,
    target: Option<Target>,
    accepted: bool,
    /// A position is unanswered. The next one waits for the answer.
    awaiting: bool,
    stale: bool,
    at: (i16, i16),
    time: u32,
    /// The pointer moved since the target was last looked for.
    moved: bool,
    /// The list was handed out.
    served: bool,
    escape: Option<u8>,
}

#[derive(Default)]
pub(super) struct Drag {
    inbound: Option<Inbound>,
    outbound: Option<Outbound>,
    /// The list of the last drag out, for whoever asks for the selection.
    offered: Vec<u8>,
    host: String,
    cursor: xproto::Cursor,
}

impl Drag {
    pub(super) fn new(host: String, cursor: xproto::Cursor) -> Self {
        Self {
            host,
            cursor,
            ..Self::default()
        }
    }

    /// Either way, the window stays where it is meanwhile.
    pub(super) fn active(&self) -> bool {
        self.inbound.is_some() || self.outbound.is_some()
    }

    /// Our own drag, not yet dropped.
    fn ongoing(&self) -> bool {
        self.outbound
            .as_ref()
            .is_some_and(|out| !matches!(out.phase, Phase::Dropped(_)))
    }

    pub(super) fn holds_pointer(&self) -> bool {
        self.outbound
            .as_ref()
            .is_some_and(|out| out.phase == Phase::Dragging)
    }

    /// The island has been told of files from another client.
    pub(super) fn over_island(&self) -> bool {
        self.inbound.as_ref().is_some_and(|d| d.logic.shown())
    }

    /// When [`Window::settle_drag`] has something to do.
    pub(super) fn deadline(&self) -> Option<Instant> {
        let inbound = self.inbound.as_ref().map(|d| {
            d.deadline
                .map_or(d.watch_at, |deadline| deadline.min(d.watch_at))
        });
        let outbound = self.outbound.as_ref().and_then(|out| match out.phase {
            Phase::Dragging => None,
            Phase::Releasing(at) | Phase::Dropped(at) => Some(at),
        });
        inbound.into_iter().chain(outbound).min()
    }
}

/// The pointer a drag out shows. `NONE`, keeping the usual one, if the server
/// has no cursor font.
pub(super) fn drag_cursor(conn: &impl Connection) -> Result<xproto::Cursor, String> {
    let font = conn.generate_id().map_err(text)?;
    let cursor = conn.generate_id().map_err(text)?;
    if conn
        .open_font(font, b"cursor")
        .map_err(text)?
        .check()
        .is_err()
    {
        return Ok(x11rb::NONE);
    }
    let made = conn
        .create_glyph_cursor(
            cursor,
            font,
            font,
            HAND,
            HAND + 1,
            0,
            0,
            0,
            u16::MAX,
            u16::MAX,
            u16::MAX,
        )
        .map_err(text)?
        .check()
        .is_ok();
    conn.close_font(font).map_err(text)?;
    Ok(if made { cursor } else { x11rb::NONE })
}

impl Window<'_> {
    pub(super) fn client_message(
        &mut self,
        event: &xproto::ClientMessageEvent,
        island: &mut dyn Island,
    ) -> Result<(), String> {
        if event.format != 32 {
            return Ok(());
        }
        let data = event.data.as_data32();
        let kind = event.type_;
        let a = &self.atoms;
        if kind == a.XdndEnter {
            self.drag_enter(data, island)
        } else if kind == a.XdndPosition {
            self.drag_position(data, island)
        } else if kind == a.XdndLeave {
            if self.inbound_from(data[0]).is_some_and(|d| !d.dropped) {
                self.drop_inbound(island);
            }
            Ok(())
        } else if kind == a.XdndDrop {
            self.drag_drop(data, island)
        } else if kind == a.XdndStatus {
            self.target_status(data, island)
        } else if kind == a.XdndFinished {
            self.target_finished(data, island);
            Ok(())
        } else {
            Ok(())
        }
    }

    fn inbound_from(&mut self, source: xproto::Window) -> Option<&mut Inbound> {
        self.drag.inbound.as_mut().filter(|d| d.source == source)
    }

    fn drag_enter(&mut self, data: [u32; 5], island: &mut dyn Island) -> Result<(), String> {
        let Some(enter) = xdnd::read_enter(data) else {
            return Ok(());
        };
        // Our own drag is refused: it gets no state, so its moves get "no".
        if enter.source == self.id || self.drag.ongoing() {
            return Ok(());
        }
        self.drop_inbound(island);
        let uris = self.atoms.TEXT_URI_LIST;
        let offers_uris = if enter.more {
            self.conn
                .get_property(
                    false,
                    enter.source,
                    self.atoms.XdndTypeList,
                    xproto::AtomEnum::ATOM,
                    0,
                    1024,
                )
                .map_err(text)?
                .reply()
                .ok()
                .and_then(|reply| reply.value32().map(|mut types| types.any(|t| t == uris)))
                .unwrap_or(false)
        } else {
            enter.types.contains(&uris)
        };
        // The source holds the pointer now.
        self.leave(island, Instant::now());
        self.drag.inbound = Some(Inbound {
            source: enter.source,
            offers_uris,
            logic: Incoming::new((-1.0, -1.0)),
            requested: None,
            pieces: None,
            dropped: false,
            deadline: None,
            watch_at: Instant::now() + WATCH_EVERY,
        });
        Ok(())
    }

    fn drag_position(&mut self, data: [u32; 5], island: &mut dyn Island) -> Result<(), String> {
        let [source, _, packed, time, _] = data;
        let (x, y) = xdnd::unpack_point(packed);
        let scale = self.layout.scale;
        let at = (
            (f32::from(x) - f32::from(self.layout.x)) / scale,
            (f32::from(y) - f32::from(self.layout.y)) / scale,
        );
        let mut accept = false;
        if self.inbound_from(source).is_some_and(|d| d.offers_uris) {
            self.request_list(time)?;
            if let Some(inbound) = self.drag.inbound.as_mut().filter(|d| !d.dropped) {
                inbound.logic.move_to(at);
                if let Some(event) = inbound.logic.report(island.hit_region()) {
                    island.files(event, Instant::now());
                }
                accept = inbound.logic.wanted(island.hit_region());
            }
        }
        let message = xdnd::status(self.id, accept, self.atoms.XdndActionCopy);
        self.tell(source, source, self.atoms.XdndStatus, message)
    }

    /// Asks the source for its list, once.
    fn request_list(&mut self, time: u32) -> Result<(), String> {
        let Some(inbound) = self.drag.inbound.as_mut() else {
            return Ok(());
        };
        if inbound.requested.is_some() {
            return Ok(());
        }
        inbound.requested = Some(time);
        self.conn
            .convert_selection(
                self.id,
                self.atoms.XdndSelection,
                self.atoms.TEXT_URI_LIST,
                self.atoms.LIVECAPSULE_DND,
                time,
            )
            .map_err(text)?;
        Ok(())
    }

    fn drag_drop(&mut self, data: [u32; 5], island: &mut dyn Island) -> Result<(), String> {
        let [source, _, time, ..] = data;
        let usable = self.inbound_from(source).map(|d| {
            d.dropped = true;
            d.deadline = Some(Instant::now() + LIST_TIMEOUT);
            d.offers_uris
        });
        match usable {
            // A drop from a source that was never let in is still answered.
            None => {
                let message = xdnd::finished(self.id, false, self.atoms.XdndActionCopy);
                self.tell(source, source, self.atoms.XdndFinished, message)
            }
            Some(false) => self.complete_drop(island),
            Some(true) => {
                self.request_list(time)?;
                if self
                    .drag
                    .inbound
                    .as_ref()
                    .is_some_and(|d| !d.logic.pending())
                {
                    self.complete_drop(island)?;
                }
                Ok(())
            }
        }
    }

    fn complete_drop(&mut self, island: &mut dyn Island) -> Result<(), String> {
        let Some(inbound) = self.drag.inbound.take() else {
            return Ok(());
        };
        let source = inbound.source;
        let (events, taken) = inbound.logic.finish(island.hit_region());
        for event in events {
            island.files(event, Instant::now());
        }
        let message = xdnd::finished(self.id, taken, self.atoms.XdndActionCopy);
        self.tell(source, source, self.atoms.XdndFinished, message)
    }

    fn drop_inbound(&mut self, island: &mut dyn Island) {
        if let Some(event) = self.drag.inbound.take().and_then(|mut d| d.logic.leave()) {
            island.files(event, Instant::now());
        }
    }

    /// Drops a drag from another client, unless it was dropped on us.
    pub(super) fn forget_inbound(&mut self, island: &mut dyn Island) {
        if self.drag.inbound.as_ref().is_some_and(|d| !d.dropped) {
            self.drop_inbound(island);
        }
    }

    /// The answer to [`Window::request_list`].
    pub(super) fn selection_notify(
        &mut self,
        event: &xproto::SelectionNotifyEvent,
        island: &mut dyn Island,
    ) -> Result<(), String> {
        let expected = self.drag.inbound.as_ref().is_some_and(|d| {
            d.requested == Some(event.time) && d.pieces.is_none() && d.logic.pending()
        });
        if !expected || event.requestor != self.id || event.selection != self.atoms.XdndSelection {
            return Ok(());
        }
        if event.property == x11rb::NONE {
            return self.list_arrived(Vec::new(), island);
        }
        match self.take_property()? {
            Some((kind, _)) if kind == self.atoms.INCR => {
                // Deleting the property asked the owner for the first piece.
                if let Some(inbound) = self.drag.inbound.as_mut() {
                    inbound.pieces = Some(Vec::new());
                }
                Ok(())
            }
            Some((_, list)) => self.list_arrived(list, island),
            None => self.list_arrived(Vec::new(), island),
        }
    }

    /// A new value of our property: the next piece of a long list.
    pub(super) fn property_piece(
        &mut self,
        event: &xproto::PropertyNotifyEvent,
        island: &mut dyn Island,
    ) -> Result<(), String> {
        if event.atom != self.atoms.LIVECAPSULE_DND
            || event.state != xproto::Property::NEW_VALUE
            || self
                .drag
                .inbound
                .as_ref()
                .is_none_or(|d| d.pieces.is_none())
        {
            return Ok(());
        }
        let piece = self.take_property()?;
        let Some(pieces) = self.drag.inbound.as_mut().and_then(|d| d.pieces.as_mut()) else {
            return Ok(());
        };
        let list = match piece {
            // An empty piece ends the list.
            Some((_, piece)) if piece.is_empty() => std::mem::take(pieces),
            Some((_, piece)) if pieces.len() + piece.len() <= MAX_LIST => {
                pieces.extend_from_slice(&piece);
                return Ok(());
            }
            // Too long, or unreadable. The source gives up in its own time.
            _ => Vec::new(),
        };
        if let Some(inbound) = self.drag.inbound.as_mut() {
            inbound.pieces = None;
        }
        self.list_arrived(list, island)
    }

    /// The type and bytes of our property, which is deleted. `None` when it is
    /// longer than a list may be.
    fn take_property(&self) -> Result<Option<(xproto::Atom, Vec<u8>)>, String> {
        let property = self.atoms.LIVECAPSULE_DND;
        let reply = self
            .conn
            .get_property(
                true,
                self.id,
                property,
                xproto::AtomEnum::ANY,
                0,
                (MAX_LIST / 4) as u32,
            )
            .map_err(text)?
            .reply()
            .map_err(text)?;
        if reply.bytes_after > 0 {
            // The server deletes only what was read whole.
            self.conn.delete_property(self.id, property).map_err(text)?;
            return Ok(None);
        }
        Ok(Some((reply.type_, reply.value)))
    }

    fn list_arrived(&mut self, list: Vec<u8>, island: &mut dyn Island) -> Result<(), String> {
        let files = existing_files(&list, &self.drag.host);
        let Some(inbound) = self.drag.inbound.as_mut() else {
            return Ok(());
        };
        inbound.logic.resolve(files);
        if inbound.dropped {
            return self.complete_drop(island);
        }
        if let Some(event) = inbound.logic.report(island.hit_region()) {
            island.files(event, Instant::now());
        }
        Ok(())
    }

    /// The button went down and moved, and the island wants these files to go.
    pub(super) fn start_drag(
        &mut self,
        island: &mut dyn Island,
        files: Vec<PathBuf>,
        time: u32,
    ) -> Result<(), String> {
        // The press ends here, whatever becomes of the drag.
        self.pressed = false;
        self.leave(island, Instant::now());
        // An earlier one may still be waiting for its target.
        match self
            .drag
            .outbound
            .as_ref()
            .map(|out| (out.phase, out.served))
        {
            Some((Phase::Dropped(_), served)) => self.end_drag(island, served)?,
            _ => self.cancel_drag(island)?,
        }
        self.drag.offered = uri_list(&files);
        if self.grab(time)? {
            let escape = self.escape_key()?;
            self.drag.outbound = Some(Outbound {
                phase: Phase::Dragging,
                target: None,
                accepted: false,
                awaiting: false,
                stale: false,
                at: (0, 0),
                time,
                moved: false,
                served: false,
                escape,
            });
            if let Some(pointer) = self.query_pointer()? {
                self.drag_moved(pointer.0, pointer.1, time);
            }
        } else {
            log::warn!("could not start a drag");
            island.files(FileDrag::Ended { taken: false }, Instant::now());
        }
        Ok(())
    }

    /// Owns the selection and takes the pointer. False when either fails, or
    /// the button is up again.
    fn grab(&mut self, time: u32) -> Result<bool, String> {
        let selection = self.atoms.XdndSelection;
        let room = self.conn.maximum_request_bytes().saturating_sub(64);
        if self.drag.offered.is_empty() || self.drag.offered.len() > room {
            return Ok(false);
        }
        self.conn
            .set_selection_owner(self.id, selection, time)
            .map_err(text)?;
        let owner = self
            .conn
            .get_selection_owner(selection)
            .map_err(text)?
            .reply()
            .map_err(text)?
            .owner;
        if owner != self.id {
            return Ok(false);
        }
        let status = self
            .conn
            .grab_pointer(
                false,
                self.id,
                xproto::EventMask::BUTTON_RELEASE | xproto::EventMask::POINTER_MOTION,
                xproto::GrabMode::ASYNC,
                xproto::GrabMode::ASYNC,
                x11rb::NONE,
                self.drag.cursor,
                time,
            )
            .map_err(text)?
            .reply()
            .map_err(text)?
            .status;
        if status != xproto::GrabStatus::SUCCESS {
            return Ok(false);
        }
        let held = self
            .conn
            .query_pointer(self.root)
            .map_err(text)?
            .reply()
            .map_err(text)?
            .mask
            .contains(xproto::KeyButMask::BUTTON1);
        if !held {
            self.ungrab()?;
        }
        Ok(held)
    }

    /// Takes the keyboard for Escape, if the server lets us.
    fn escape_key(&self) -> Result<Option<u8>, String> {
        let setup = self.conn.setup();
        let (first, last) = (setup.min_keycode, setup.max_keycode);
        let mapping = self
            .conn
            .get_keyboard_mapping(first, last.saturating_sub(first).saturating_add(1))
            .map_err(text)?
            .reply()
            .map_err(text)?;
        let per_key = usize::from(mapping.keysyms_per_keycode);
        let key = (per_key > 0)
            .then(|| {
                mapping
                    .keysyms
                    .chunks(per_key)
                    .position(|syms| syms.first() == Some(&ESCAPE_KEYSYM))
            })
            .flatten()
            .and_then(|index| u8::try_from(index).ok())
            .and_then(|index| first.checked_add(index));
        if key.is_some() {
            let taken = self
                .conn
                .grab_keyboard(
                    false,
                    self.id,
                    x11rb::CURRENT_TIME,
                    xproto::GrabMode::ASYNC,
                    xproto::GrabMode::ASYNC,
                )
                .map_err(text)?
                .reply()
                .map_err(text)?
                .status;
            if taken != xproto::GrabStatus::SUCCESS {
                return Ok(None);
            }
        }
        Ok(key)
    }

    fn ungrab(&self) -> Result<(), String> {
        self.conn
            .ungrab_pointer(x11rb::CURRENT_TIME)
            .map_err(text)?;
        self.conn
            .ungrab_keyboard(x11rb::CURRENT_TIME)
            .map_err(text)?;
        Ok(())
    }

    fn query_pointer(&self) -> Result<Option<(i16, i16)>, String> {
        let pointer = self
            .conn
            .query_pointer(self.root)
            .map_err(text)?
            .reply()
            .map_err(text)?;
        Ok(pointer
            .same_screen
            .then_some((pointer.root_x, pointer.root_y)))
    }

    /// Only noted here: looking for the target takes round trips, so it waits
    /// until the queued motion is through.
    pub(super) fn drag_moved(&mut self, x: i16, y: i16, time: u32) {
        if let Some(out) = self.drag.outbound.as_mut() {
            if out.phase == Phase::Dragging {
                out.at = (x, y);
                out.time = time;
                out.moved = true;
            }
        }
    }

    /// Follows the pointer to the window under it.
    fn track(&mut self, island: &mut dyn Island) -> Result<(), String> {
        let Some(out) = self.drag.outbound.as_mut() else {
            return Ok(());
        };
        if !std::mem::take(&mut out.moved) {
            return Ok(());
        }
        let (at, time, old) = (out.at, out.time, out.target);
        let new = self.target_at(at, island)?;
        if new != old {
            if let Some(old) = old {
                self.tell_leave(old)?;
            }
            if let Some(new) = new {
                let message = xdnd::enter(self.id, new.version, self.atoms.TEXT_URI_LIST);
                self.tell(new.send_to, new.window, self.atoms.XdndEnter, message)?;
            }
        }
        let Some(out) = self.drag.outbound.as_mut() else {
            return Ok(());
        };
        if new != old {
            out.target = new;
            out.accepted = false;
            out.awaiting = false;
        }
        let Some(target) = new else {
            return Ok(());
        };
        if out.awaiting {
            out.stale = true;
            return Ok(());
        }
        out.awaiting = true;
        out.stale = false;
        let message = xdnd::position(self.id, at, time, self.atoms.XdndActionCopy);
        self.tell(
            target.send_to,
            target.window,
            self.atoms.XdndPosition,
            message,
        )
    }

    /// The first window at `at`, from the top level down, that takes drops.
    fn target_at(&self, at: (i16, i16), island: &dyn Island) -> Result<Option<Target>, String> {
        let scale = self.layout.scale;
        let ours = (
            (f32::from(at.0) - f32::from(self.layout.x)) / scale,
            (f32::from(at.1) - f32::from(self.layout.y)) / scale,
        );
        // Over the island, which refuses its own drag.
        if island.hit_region().contains(ours.0, ours.1) {
            return Ok(None);
        }
        let Some(mut window) = self.child_at(self.root, at)? else {
            return Ok(None);
        };
        // The clear part of our window: look behind it.
        if window == self.id {
            window = self.toplevel_below(at)?.unwrap_or(x11rb::NONE);
        }
        for _ in 0..MAX_DEPTH {
            if window == x11rb::NONE {
                break;
            }
            if let Some(target) = self.aware(window)? {
                return Ok(Some(target));
            }
            window = self.child_at(window, at)?.unwrap_or(x11rb::NONE);
        }
        // Desktop icons take drops through a proxy named on the root.
        self.aware(self.root)
    }

    /// The child of `parent` that holds the root point, if any.
    fn child_at(
        &self,
        parent: xproto::Window,
        (x, y): (i16, i16),
    ) -> Result<Option<xproto::Window>, String> {
        Ok(self
            .conn
            .translate_coordinates(self.root, parent, x, y)
            .map_err(text)?
            .reply()
            .ok()
            .map(|reply| reply.child)
            .filter(|&child| child != x11rb::NONE))
    }

    /// The highest mapped top-level window at the point, apart from ours.
    fn toplevel_below(&self, (x, y): (i16, i16)) -> Result<Option<xproto::Window>, String> {
        let children = self
            .conn
            .query_tree(self.root)
            .map_err(text)?
            .reply()
            .map_err(text)?
            .children;
        for &window in children.iter().rev().filter(|&&w| w != self.id) {
            let attributes = self.conn.get_window_attributes(window).map_err(text)?;
            let geometry = self.conn.get_geometry(window).map_err(text)?;
            let (Ok(attributes), Ok(g)) = (attributes.reply(), geometry.reply()) else {
                continue;
            };
            let side = |at: i16, start: i16, length: u16| {
                (i32::from(start)..i32::from(start) + i32::from(length)).contains(&i32::from(at))
            };
            if attributes.map_state == xproto::MapState::VIEWABLE
                && attributes.class == xproto::WindowClass::INPUT_OUTPUT
                && side(x, g.x, g.width)
                && side(y, g.y, g.height)
            {
                return Ok(Some(window));
            }
        }
        Ok(None)
    }

    fn aware(&self, window: xproto::Window) -> Result<Option<Target>, String> {
        let proxy = self.first32(window, self.atoms.XdndProxy, xproto::AtomEnum::WINDOW)?;
        let of_proxy = match proxy {
            Some(proxy) => self.first32(proxy, self.atoms.XdndProxy, xproto::AtomEnum::WINDOW)?,
            None => None,
        };
        let send_to = xdnd::recipient(window, proxy, of_proxy);
        // The root takes nothing itself.
        if send_to == self.root || send_to == self.id {
            return Ok(None);
        }
        let version = self
            .first32(send_to, self.atoms.XdndAware, xproto::AtomEnum::ATOM)?
            .and_then(xdnd::negotiate);
        Ok(version.map(|version| Target {
            window,
            send_to,
            version,
        }))
    }

    fn first32(
        &self,
        window: xproto::Window,
        property: xproto::Atom,
        kind: xproto::AtomEnum,
    ) -> Result<Option<u32>, String> {
        Ok(self
            .conn
            .get_property(false, window, property, kind, 0, 1)
            .map_err(text)?
            .reply()
            .ok()
            .and_then(|reply| reply.value32().and_then(|mut values| values.next())))
    }

    fn tell(
        &self,
        send_to: xproto::Window,
        window: xproto::Window,
        kind: xproto::Atom,
        data: [u32; 5],
    ) -> Result<(), String> {
        let event = xproto::ClientMessageEvent::new(32, window, kind, data);
        // A window that is gone by now only leaves an error event behind.
        self.conn
            .send_event(false, send_to, xproto::EventMask::NO_EVENT, event)
            .map_err(text)?;
        Ok(())
    }

    fn tell_leave(&self, target: Target) -> Result<(), String> {
        self.tell(
            target.send_to,
            target.window,
            self.atoms.XdndLeave,
            [self.id, 0, 0, 0, 0],
        )
    }

    fn target_status(&mut self, data: [u32; 5], island: &mut dyn Island) -> Result<(), String> {
        let (copy, private) = (self.atoms.XdndActionCopy, self.atoms.XdndActionPrivate);
        let Some(out) = self.drag.outbound.as_mut() else {
            return Ok(());
        };
        if out.target.is_none_or(|t| t.window != data[0]) || matches!(out.phase, Phase::Dropped(_))
        {
            return Ok(());
        }
        out.accepted = xdnd::status_accepts(data, copy, private);
        out.awaiting = false;
        match out.phase {
            // The position it answered was the last one.
            Phase::Releasing(_) => self.release(island),
            _ => {
                out.moved |= out.stale;
                Ok(())
            }
        }
    }

    /// The button is up.
    pub(super) fn release_drag(
        &mut self,
        island: &mut dyn Island,
        x: i16,
        y: i16,
        time: u32,
    ) -> Result<(), String> {
        let at = self.drag.outbound.as_ref().map(|out| out.at);
        if at != Some((x, y)) {
            self.drag_moved(x, y, time);
        }
        self.track(island)?;
        if let Some(out) = self.drag.outbound.as_mut() {
            out.time = time;
            out.phase = Phase::Releasing(Instant::now() + STATUS_TIMEOUT);
        }
        self.ungrab()?;
        self.release(island)
    }

    fn release(&mut self, island: &mut dyn Island) -> Result<(), String> {
        let Some(out) = self.drag.outbound.as_mut() else {
            return Ok(());
        };
        match xdnd::on_release(out.target.is_some(), out.awaiting, out.accepted) {
            Release::Wait => Ok(()),
            Release::Drop => {
                out.phase = Phase::Dropped(Instant::now() + FINISH_TIMEOUT);
                let (target, time) = (out.target, out.time);
                match target {
                    Some(t) => self.tell(
                        t.send_to,
                        t.window,
                        self.atoms.XdndDrop,
                        [self.id, 0, time, 0, 0],
                    ),
                    None => Ok(()),
                }
            }
            Release::Cancel => self.cancel_drag(island),
        }
    }

    /// Takes the drag back from the target and ends it.
    pub(super) fn cancel_drag(&mut self, island: &mut dyn Island) -> Result<(), String> {
        if let Some(out) = self.drag.outbound.as_ref() {
            if let (Some(target), false) = (out.target, matches!(out.phase, Phase::Dropped(_))) {
                self.tell_leave(target)?;
            }
        }
        self.end_drag(island, false)
    }

    /// Reports the end of the drag out, once.
    fn end_drag(&mut self, island: &mut dyn Island, taken: bool) -> Result<(), String> {
        let Some(out) = self.drag.outbound.take() else {
            return Ok(());
        };
        // After the release, another grab of ours may not be disturbed.
        if out.phase == Phase::Dragging {
            self.ungrab()?;
        }
        island.files(FileDrag::Ended { taken }, Instant::now());
        Ok(())
    }

    fn target_finished(&mut self, data: [u32; 5], island: &mut dyn Island) {
        let taken = self.drag.outbound.as_ref().and_then(|out| {
            let target = out.target.filter(|t| t.window == data[0])?;
            matches!(out.phase, Phase::Dropped(_))
                .then(|| xdnd::finished_taken(target.version, data))
        });
        if let Some(taken) = taken {
            self.drag.outbound = None;
            island.files(FileDrag::Ended { taken }, Instant::now());
        }
    }

    pub(super) fn drag_key(&mut self, key: u8, island: &mut dyn Island) -> Result<(), String> {
        let escape = self.drag.holds_pointer()
            && self
                .drag
                .outbound
                .as_ref()
                .is_some_and(|out| out.escape == Some(key));
        if escape {
            self.cancel_drag(island)?;
        }
        Ok(())
    }

    /// Someone asks for what the drag out offers.
    pub(super) fn selection_request(
        &mut self,
        event: &xproto::SelectionRequestEvent,
    ) -> Result<(), String> {
        let uris = self.atoms.TEXT_URI_LIST;
        let ours = event.owner == self.id
            && event.selection == self.atoms.XdndSelection
            && event.requestor != self.id;
        // Obsolete requestors name no property and mean the target.
        let property = if event.property == x11rb::NONE {
            event.target
        } else {
            event.property
        };
        let answered = if !ours || self.drag.offered.is_empty() {
            false
        } else if event.target == uris {
            self.conn
                .change_property8(
                    xproto::PropMode::REPLACE,
                    event.requestor,
                    property,
                    uris,
                    &self.drag.offered,
                )
                .map_err(text)?;
            if let Some(out) = self.drag.outbound.as_mut() {
                out.served = true;
            }
            true
        } else if event.target == self.atoms.TARGETS {
            self.conn
                .change_property32(
                    xproto::PropMode::REPLACE,
                    event.requestor,
                    property,
                    xproto::AtomEnum::ATOM,
                    &[self.atoms.TARGETS, uris],
                )
                .map_err(text)?;
            true
        } else {
            false
        };
        let reply = xproto::SelectionNotifyEvent {
            response_type: xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: event.time,
            requestor: event.requestor,
            selection: event.selection,
            target: event.target,
            property: if answered { property } else { x11rb::NONE },
        };
        self.conn
            .send_event(false, event.requestor, xproto::EventMask::NO_EVENT, reply)
            .map_err(text)?;
        Ok(())
    }

    /// The pointer motion that is through, and whatever has timed out.
    pub(super) fn settle_drag(&mut self, island: &mut dyn Island) -> Result<(), String> {
        self.track(island)?;
        let now = Instant::now();
        match self
            .drag
            .outbound
            .as_ref()
            .map(|out| (out.phase, out.served))
        {
            Some((Phase::Releasing(at), _)) if now >= at => self.cancel_drag(island)?,
            // A target that fetched the list but never said so has the files.
            Some((Phase::Dropped(at), served)) if now >= at => self.end_drag(island, served)?,
            _ => {}
        }
        let Some(inbound) = self.drag.inbound.as_mut() else {
            return Ok(());
        };
        if inbound.deadline.is_some_and(|at| now >= at) {
            inbound.logic.resolve(Vec::new());
            return self.complete_drop(island);
        }
        if now >= inbound.watch_at {
            inbound.watch_at = now + WATCH_EVERY;
            let source = inbound.source;
            // A source that died sends no leave.
            let gone = self
                .conn
                .get_window_attributes(source)
                .map_err(text)?
                .reply()
                .is_err();
            if gone {
                self.drop_inbound(island);
            }
        }
        Ok(())
    }
}
