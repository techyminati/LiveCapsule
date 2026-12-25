// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! X11 backend: an ARGB window at the top center of the primary monitor, or of
//! the pointer's, used in X11 sessions and, through XWayland, on GNOME Wayland.
//! XWayland only knows about X11 windows: there the pointer is followed, and
//! fullscreen is seen, only over and among those.
//!
//! The window is override-redirect. A managed dock would not work everywhere:
//! GNOME Shell stacks its top bar above every managed window (only
//! override-redirect ones go over it), and i3 moves docks to a screen edge and
//! reserves space for them. Unmanaged, the window sits exactly where it is put
//! in Mutter, KWin, Xfwm, i3, and bspwm, at the price of raising itself
//! when focus moves. The EWMH hints are still set for compositors,
//! which pick shadows and animations by window type.

mod drag;
mod fullscreen;
mod geometry;
mod xdnd;

use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use capsule_core::{
    BuildIsland, Canvas, Display, Flow, Island, NextFrame, Placement, PointerEvent, Waker,
    WINDOW_HEIGHT, WINDOW_WIDTH,
};
use rustix::event::{eventfd, poll, EventfdFlags, PollFd, PollFlags, Timespec};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::linux::dnd::host_name;
use drag::{drag_cursor, Drag};
use fullscreen::Watcher;
use geometry::{
    bands, changed_area, physical, pick_monitor, scale_from, to_server_pixels, Area, Bounds,
};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        UTF8_STRING,
        WM_CLIENT_MACHINE,
        _MOTIF_WM_HINTS,
        _NET_ACTIVE_WINDOW,
        _NET_CURRENT_DESKTOP,
        _NET_WM_DESKTOP,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WM_STATE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_STATE_HIDDEN,
        _NET_WM_STATE_MAXIMIZED_HORZ,
        _NET_WM_STATE_MAXIMIZED_VERT,
        _NET_WM_STATE_SKIP_PAGER,
        _NET_WM_STATE_SKIP_TASKBAR,
        _NET_WM_STATE_STICKY,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        _NET_WM_WINDOW_TYPE_DOCK,
        _NET_WM_WINDOW_TYPE_NOTIFICATION,
        _NET_WM_WINDOW_TYPE_UTILITY,
        INCR,
        TARGETS,
        TEXT_URI_LIST: b"text/uri-list",
        LIVECAPSULE_DND,
        XdndActionCopy,
        XdndActionPrivate,
        XdndAware,
        XdndDrop,
        XdndEnter,
        XdndFinished,
        XdndLeave,
        XdndPosition,
        XdndProxy,
        XdndSelection,
        XdndStatus,
        XdndTypeList,
    }
}

const SUPPORTED: &str = "Supported: an X11 session, a Wayland compositor with layer-shell \
     (KDE Plasma, Sway, Hyprland), or GNOME Wayland with XWayland.";

/// PutImage's header, including the extra word of a big request.
const PUT_IMAGE_HEADER: usize = 28;

/// How often to ask where the pointer is while following it across monitors.
/// The server only reports motion over our own window.
const FOLLOW_EVERY: Duration = Duration::from_millis(500);

fn text(error: impl std::fmt::Display) -> String {
    format!("X11: {error}")
}

pub fn run(build: BuildIsland) -> Result<(), String> {
    if std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) {
        return Err(format!(
            "LiveCapsule needs a display, but DISPLAY is not set. {SUPPORTED}"
        ));
    }
    let (conn, screen) = RustConnection::connect(None)
        .map_err(|e| format!("cannot connect to the X server: {e}. {SUPPORTED}"))?;

    let wake = Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).map_err(text)?);
    let mut window = Window::open(&conn, screen)?;

    let signal = wake.clone();
    let waker: Waker = Arc::new(move || {
        // Fails only when the counter is full, and then a wake is pending anyway.
        let _ = rustix::io::write(&*signal, &1u64.to_ne_bytes());
    });
    let mut island = build(waker);
    window.event_loop(island.as_mut(), &wake)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    x: i16,
    y: i16,
    width: u16,
    height: u16,
    scale: f32,
    frame: Duration,
}

/// The layout, and the monitor it was made for.
struct Screen {
    layout: Layout,
    monitor: Bounds,
    monitors: usize,
}

struct Window<'c> {
    conn: &'c RustConnection,
    root: xproto::Window,
    id: xproto::Window,
    gc: xproto::Gcontext,
    atoms: Atoms,
    layout: Layout,
    monitor: Bounds,
    monitors: usize,
    placement: Placement,
    relayout_due: bool,
    follow_at: Instant,
    watcher: Watcher,
    cover_dirty: bool,
    /// What the island was last told.
    covered: bool,
    msb_first: bool,
    has_shape: bool,
    has_randr: bool,
    /// The `_NET_WM_CM_Sn` selection, owned by a compositor when one runs.
    compositor_atom: xproto::Atom,
    composited: bool,
    /// What the server's input shape was last set to; `None` forces an update.
    shape: Option<Option<Area>>,
    /// The frame on screen, in server layout.
    shown: Vec<u8>,
    next: Vec<u8>,
    rgba: Vec<u8>,
    upload_all: bool,
    redraw: bool,
    last_draw: Option<Instant>,
    pointer: (f32, f32),
    hovering: bool,
    pressed: bool,
    drag: Drag,
}

impl<'c> Window<'c> {
    fn open(conn: &'c RustConnection, screen_number: usize) -> Result<Self, String> {
        let setup = conn.setup();
        let screen = setup
            .roots
            .get(screen_number)
            .ok_or("X11: the display has no such screen")?;
        let root = screen.root;
        let visual = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| &d.visuals)
            .find(|v| v.class == xproto::VisualClass::TRUE_COLOR)
            .map(|v| v.visual_id)
            .ok_or("X11: the server has no 32-bit ARGB visual")?;
        if !setup
            .pixmap_formats
            .iter()
            .any(|f| f.depth == 32 && f.bits_per_pixel == 32)
        {
            return Err("X11: the server has no 32 bits per pixel format".into());
        }

        let atoms = Atoms::new(conn).map_err(text)?.reply().map_err(text)?;
        let compositor_atom = conn
            .intern_atom(false, format!("_NET_WM_CM_S{screen_number}").as_bytes())
            .map_err(text)?
            .reply()
            .map_err(text)?
            .atom;

        let present = |name| -> Result<bool, String> {
            Ok(conn.extension_information(name).map_err(text)?.is_some())
        };
        let has_shape = present(shape::X11_EXTENSION_NAME)?;
        if !has_shape {
            log::warn!("no SHAPE extension: the whole window will take clicks");
        }
        let has_randr = present(randr::X11_EXTENSION_NAME)?;
        if has_randr {
            // Monitors need RandR 1.5.
            conn.randr_query_version(1, 5)
                .map_err(text)?
                .reply()
                .map_err(text)?;
            conn.randr_select_input(
                root,
                randr::NotifyMask::SCREEN_CHANGE
                    | randr::NotifyMask::CRTC_CHANGE
                    | randr::NotifyMask::OUTPUT_CHANGE,
            )
            .map_err(text)?;
        }
        if present(xfixes::X11_EXTENSION_NAME)? {
            conn.xfixes_query_version(5, 0)
                .map_err(text)?
                .reply()
                .map_err(text)?;
            conn.xfixes_select_selection_input(
                root,
                compositor_atom,
                xfixes::SelectionEventMask::SET_SELECTION_OWNER
                    | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
                    | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE,
            )
            .map_err(text)?;
        }
        // For Xft.dpi changes and focus changes.
        conn.change_window_attributes(
            root,
            &xproto::ChangeWindowAttributesAux::new()
                .event_mask(xproto::EventMask::PROPERTY_CHANGE),
        )
        .map_err(text)?;

        let Screen {
            layout,
            monitor,
            monitors,
        } = query_screen(conn, root, has_randr, Display::Main)?;
        let colormap = conn.generate_id().map_err(text)?;
        conn.create_colormap(xproto::ColormapAlloc::NONE, colormap, root, visual)
            .map_err(text)?;
        let id = conn.generate_id().map_err(text)?;
        conn.create_window(
            32,
            id,
            root,
            layout.x,
            layout.y,
            layout.width,
            layout.height,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            visual,
            &xproto::CreateWindowAux::new()
                .border_pixel(0)
                .colormap(colormap)
                .override_redirect(1)
                .event_mask(
                    xproto::EventMask::EXPOSURE
                        | xproto::EventMask::POINTER_MOTION
                        | xproto::EventMask::BUTTON_PRESS
                        | xproto::EventMask::BUTTON_RELEASE
                        | xproto::EventMask::ENTER_WINDOW
                        | xproto::EventMask::LEAVE_WINDOW
                        // Long drop lists arrive as property changes.
                        | xproto::EventMask::PROPERTY_CHANGE,
                ),
        )
        .map_err(text)?;
        let gc = conn.generate_id().map_err(text)?;
        conn.create_gc(gc, id, &xproto::CreateGCAux::new().graphics_exposures(0))
            .map_err(text)?;

        let window = Self {
            conn,
            root,
            id,
            gc,
            atoms,
            layout,
            monitor,
            monitors,
            placement: Placement::default(),
            relayout_due: false,
            follow_at: Instant::now(),
            watcher: Watcher::default(),
            cover_dirty: false,
            covered: false,
            msb_first: setup.image_byte_order == xproto::ImageOrder::MSB_FIRST,
            has_shape,
            has_randr,
            compositor_atom,
            composited: false,
            shape: None,
            shown: Vec::new(),
            next: Vec::new(),
            rgba: Vec::new(),
            upload_all: true,
            redraw: true,
            last_draw: None,
            pointer: (0.0, 0.0),
            hovering: false,
            pressed: false,
            drag: Drag::new(host_name(), drag_cursor(conn)?),
        };
        window.set_properties()?;
        Ok(window)
    }

    fn set_properties(&self) -> Result<(), String> {
        let (conn, id, a) = (self.conn, self.id, &self.atoms);
        let atoms32 = |property, values: &[u32]| {
            conn.change_property32(
                xproto::PropMode::REPLACE,
                id,
                property,
                xproto::AtomEnum::ATOM,
                values,
            )
            .map(drop)
            .map_err(text)
        };
        atoms32(
            a._NET_WM_WINDOW_TYPE,
            &[
                a._NET_WM_WINDOW_TYPE_DOCK,
                a._NET_WM_WINDOW_TYPE_NOTIFICATION,
                a._NET_WM_WINDOW_TYPE_UTILITY,
            ],
        )?;
        atoms32(
            a._NET_WM_STATE,
            &[
                a._NET_WM_STATE_ABOVE,
                a._NET_WM_STATE_STICKY,
                a._NET_WM_STATE_SKIP_TASKBAR,
                a._NET_WM_STATE_SKIP_PAGER,
            ],
        )?;

        let cardinal = |property, value: u32| {
            conn.change_property32(
                xproto::PropMode::REPLACE,
                id,
                property,
                xproto::AtomEnum::CARDINAL,
                &[value],
            )
            .map(drop)
            .map_err(text)
        };
        cardinal(a._NET_WM_DESKTOP, u32::MAX)?;
        cardinal(a._NET_WM_PID, std::process::id())?;
        atoms32(a.XdndAware, &[xdnd::VERSION])?;

        let string = |property, kind: u32, value: &[u8]| {
            conn.change_property8(xproto::PropMode::REPLACE, id, property, kind, value)
                .map(drop)
                .map_err(text)
        };
        let latin1 = u32::from(xproto::AtomEnum::STRING);
        string(
            xproto::AtomEnum::WM_CLASS.into(),
            latin1,
            b"livecapsule\0livecapsule\0",
        )?;
        string(xproto::AtomEnum::WM_NAME.into(), latin1, b"LiveCapsule")?;
        string(a._NET_WM_NAME, a.UTF8_STRING, b"LiveCapsule")?;
        // EWMH reads _NET_WM_PID together with the host it belongs to.
        if let Ok(host) = std::fs::read("/proc/sys/kernel/hostname") {
            string(a.WM_CLIENT_MACHINE, latin1, host.trim_ascii_end())?;
        }

        // WM_HINTS: only the InputHint flag, with input = False.
        conn.change_property32(
            xproto::PropMode::REPLACE,
            id,
            xproto::AtomEnum::WM_HINTS,
            xproto::AtomEnum::WM_HINTS,
            &[1, 0, 0, 0, 0, 0, 0, 0, 0],
        )
        .map_err(text)?;
        // Motif hints: only the decorations field is set, to none.
        conn.change_property32(
            xproto::PropMode::REPLACE,
            id,
            a._MOTIF_WM_HINTS,
            a._MOTIF_WM_HINTS,
            &[2, 0, 0, 0, 0],
        )
        .map_err(text)?;
        Ok(())
    }

    fn event_loop(&mut self, island: &mut dyn Island, wake: &OwnedFd) -> Result<(), String> {
        self.update_compositor()?;
        // Placed before mapping, so that it does not show up and then jump.
        self.read_placement(island);
        self.settle(island)?;
        // Shaped before mapping, so that no black rectangle ever shows.
        self.sync_shape(island)?;
        self.conn.map_window(self.id).map_err(text)?;
        self.raise()?;

        loop {
            while let Some(event) = self.conn.poll_for_event().map_err(text)? {
                self.handle(event, island)?;
            }

            let mut count = [0; 8];
            if rustix::io::read(wake, &mut count).is_ok() {
                if island.wake(Instant::now()) == Flow::Exit {
                    return Ok(());
                }
                self.read_placement(island);
            }
            self.settle(island)?;
            self.sync_shape(island)?;

            let now = Instant::now();
            let soonest = self.last_draw.map_or(now, |t| t + self.layout.frame);
            let due = if self.redraw {
                Some(now)
            } else {
                match island.next_frame(now) {
                    NextFrame::Now => Some(soonest),
                    NextFrame::At(at) => Some(at.max(soonest)),
                    NextFrame::Idle => None,
                }
            };
            if due.is_some_and(|due| due <= now) {
                self.draw(island, now)?;
                continue;
            }

            self.conn.flush().map_err(text)?;
            // Replies awaited above may have queued events that the socket
            // will not announce again.
            if let Some(event) = self.conn.poll_for_event().map_err(text)? {
                self.handle(event, island)?;
                continue;
            }
            let follow = self.following().then_some(self.follow_at);
            let next = due
                .into_iter()
                .chain(follow)
                .chain(self.drag.deadline())
                .min();
            let timeout = next.and_then(|due| {
                Timespec::try_from(due.saturating_duration_since(Instant::now())).ok()
            });
            let mut fds = [
                PollFd::from_borrowed_fd(self.conn.stream().as_fd(), PollFlags::IN),
                PollFd::from_borrowed_fd(wake.as_fd(), PollFlags::IN),
            ];
            match poll(&mut fds, timeout.as_ref()) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(e) => return Err(text(e)),
            }
        }
    }

    fn handle(&mut self, event: Event, island: &mut dyn Island) -> Result<(), String> {
        let now = Instant::now();
        match event {
            // While the island's own drag holds the pointer, it is no hover.
            Event::MotionNotify(e) if self.drag.holds_pointer() => {
                self.drag_moved(e.root_x, e.root_y, e.time);
            }
            Event::EnterNotify(_) if self.drag.holds_pointer() => {}
            // No pointer events while files are over the island.
            Event::MotionNotify(_) | Event::EnterNotify(_) if self.drag.over_island() => {}
            Event::ButtonRelease(e) if self.drag.holds_pointer() => {
                if e.detail == 1 {
                    self.release_drag(island, e.root_x, e.root_y, e.time)?;
                }
            }
            Event::KeyPress(e) => self.drag_key(e.detail, island)?,
            Event::ClientMessage(e) if e.window == self.id => {
                self.client_message(&e, island)?;
            }
            Event::SelectionNotify(e) => self.selection_notify(&e, island)?,
            Event::SelectionRequest(e) => self.selection_request(&e)?,
            // Another client took the selection: our drag cannot be served.
            Event::SelectionClear(e)
                if e.selection == self.atoms.XdndSelection && self.drag.holds_pointer() =>
            {
                self.cancel_drag(island)?;
            }
            Event::PropertyNotify(e) if e.window == self.id => self.property_piece(&e, island)?,
            Event::MotionNotify(e) => {
                self.moved(island, e.event_x, e.event_y, now);
                self.ask_for_drag(island, e.time)?;
            }
            Event::EnterNotify(e) => self.moved(island, e.event_x, e.event_y, now),
            Event::LeaveNotify(_) => self.leave(island, now),
            Event::ButtonPress(e) if e.detail == 1 => {
                // A drag holds the pointer, so a press shows that one which
                // never said goodbye is over.
                self.forget_inbound(island);
                let (x, y) = self.logical(e.event_x, e.event_y);
                self.pointer = (x, y);
                self.pressed = true;
                self.hovering = true;
                island.pointer(PointerEvent::Down { x, y }, now);
            }
            Event::ButtonRelease(e) if e.detail == 1 && self.pressed => {
                let (x, y) = self.logical(e.event_x, e.event_y);
                self.pointer = (x, y);
                self.pressed = false;
                island.pointer(PointerEvent::Up { x, y }, now);
                if !island.hit_region().contains(x, y) {
                    self.leave(island, now);
                }
            }
            Event::Expose(e) if e.count == 0 && !self.shown.is_empty() => {
                self.upload(self.full())?;
            }
            Event::PropertyNotify(e) if e.window == self.root => {
                if e.atom == u32::from(xproto::AtomEnum::RESOURCE_MANAGER) {
                    self.relayout_due = true;
                } else if e.atom == self.atoms._NET_CURRENT_DESKTOP {
                    self.cover_dirty = true;
                } else if e.atom == self.atoms._NET_ACTIVE_WINDOW {
                    // Focus moving is when another window is likely to have
                    // been raised. Being obscured is not a reason to raise:
                    // the window on top may be a screen locker.
                    self.raise()?;
                    self.cover_dirty = true;
                }
            }
            Event::PropertyNotify(e)
                if self.watcher.watches(e.window)
                    && (e.atom == self.atoms._NET_WM_STATE
                        || e.atom == self.atoms._NET_WM_DESKTOP) =>
            {
                self.cover_dirty = true;
            }
            Event::ConfigureNotify(e) if self.watcher.watches(e.window) => self.cover_dirty = true,
            Event::MapNotify(e) if self.watcher.watches(e.window) => self.cover_dirty = true,
            Event::UnmapNotify(e) if self.watcher.watches(e.window) => self.cover_dirty = true,
            Event::DestroyNotify(e) if self.watcher.watches(e.window) => self.cover_dirty = true,
            Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => self.relayout_due = true,
            Event::XfixesSelectionNotify(e) if e.selection == self.compositor_atom => {
                self.update_compositor()?;
            }
            Event::Error(e) => log::warn!("X11 request failed: {e:?}"),
            _ => {}
        }
        Ok(())
    }

    fn logical(&self, x: i16, y: i16) -> (f32, f32) {
        (
            f32::from(x) / self.layout.scale,
            f32::from(y) / self.layout.scale,
        )
    }

    fn moved(&mut self, island: &mut dyn Island, x: i16, y: i16, now: Instant) {
        let (x, y) = self.logical(x, y);
        self.pointer = (x, y);
        if self.pressed || island.hit_region().contains(x, y) {
            self.hovering = true;
            island.pointer(PointerEvent::Moved { x, y }, now);
        } else {
            self.leave(island, now);
        }
    }

    /// A move with the button down may be the start of dragging files out.
    fn ask_for_drag(&mut self, island: &mut dyn Island, time: u32) -> Result<(), String> {
        if self.pressed {
            if let Some(files) = island.take_drag() {
                self.start_drag(island, files, time)?;
            }
        }
        Ok(())
    }

    fn leave(&mut self, island: &mut dyn Island, now: Instant) {
        if self.hovering && !self.pressed {
            self.hovering = false;
            island.pointer(PointerEvent::Left, now);
        }
    }

    fn raise(&self) -> Result<(), String> {
        self.conn
            .configure_window(
                self.id,
                &xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE),
            )
            .map_err(text)?;
        Ok(())
    }

    fn update_compositor(&mut self) -> Result<(), String> {
        let owner = self
            .conn
            .get_selection_owner(self.compositor_atom)
            .map_err(text)?
            .reply()
            .map_err(text)?
            .owner;
        self.composited = owner != x11rb::NONE;
        if self.composited && self.has_shape {
            self.conn
                .shape_mask(
                    shape::SO::SET,
                    shape::SK::BOUNDING,
                    self.id,
                    0,
                    0,
                    x11rb::NONE,
                )
                .map_err(text)?;
        }
        self.shape = None;
        self.upload_all = true;
        self.redraw = true;
        Ok(())
    }

    /// Makes the server's shapes follow the island's hit region. Without a
    /// compositor there is no alpha, so the window itself is cut to it too.
    fn sync_shape(&mut self, island: &mut dyn Island) -> Result<(), String> {
        let hit = island.hit_region();
        // The island can shrink away from under a pointer that does not move.
        if !hit.contains(self.pointer.0, self.pointer.1) {
            self.leave(island, Instant::now());
        }
        let area = physical(
            island.hit_region(),
            self.layout.scale,
            self.layout.width,
            self.layout.height,
        );
        if !self.has_shape || self.shape == Some(area) {
            return Ok(());
        }
        let rectangles: Vec<_> = area
            .iter()
            .map(|a| xproto::Rectangle {
                x: a.x as i16,
                y: a.y as i16,
                width: a.width,
                height: a.height,
            })
            .collect();
        let set = |kind| {
            self.conn
                .shape_rectangles(
                    shape::SO::SET,
                    kind,
                    xproto::ClipOrdering::UNSORTED,
                    self.id,
                    0,
                    0,
                    &rectangles,
                )
                .map(drop)
                .map_err(text)
        };
        set(shape::SK::INPUT)?;
        if !self.composited {
            set(shape::SK::BOUNDING)?;
            // Newly uncovered pixels hold nothing yet.
            if !self.shown.is_empty() {
                self.upload(self.full())?;
            }
        }
        self.shape = Some(area);
        Ok(())
    }

    fn read_placement(&mut self, island: &dyn Island) {
        let placement = island.placement();
        if placement.display != self.placement.display {
            self.relayout_due = true;
        }
        if placement.watch_fullscreen != self.placement.watch_fullscreen {
            self.cover_dirty = true;
        }
        self.placement = placement;
    }

    /// Whether the pointer has to be looked for. Not while it is on the island
    /// or held down: the window must not move then.
    fn following(&self) -> bool {
        self.placement.display == Display::Pointer
            && self.monitors > 1
            && !self.pressed
            && !self.hovering
            && !self.drag.active()
    }

    /// Catches up with the pointer, the monitors, and what covers ours.
    fn settle(&mut self, island: &mut dyn Island) -> Result<(), String> {
        self.settle_drag(island)?;
        let now = Instant::now();
        if self.following() && now >= self.follow_at {
            self.follow_at = now + FOLLOW_EVERY;
            if pointer_position(self.conn, self.root)?.is_some_and(|at| !self.monitor.contains(at))
            {
                self.relayout_due = true;
            }
        }
        if self.relayout_due && !self.pressed && !self.drag.active() {
            self.relayout_due = false;
            self.relayout()?;
        }
        if std::mem::take(&mut self.cover_dirty) {
            let covered = if self.placement.watch_fullscreen {
                self.watcher
                    .check(self.conn, self.root, self.id, &self.atoms, self.monitor)?
            } else {
                self.watcher.stop(self.conn)?;
                false
            };
            if covered != self.covered {
                self.covered = covered;
                island.set_covered(covered, Instant::now());
            }
        }
        Ok(())
    }

    fn relayout(&mut self) -> Result<(), String> {
        let Screen {
            layout,
            monitor,
            monitors,
        } = query_screen(self.conn, self.root, self.has_randr, self.placement.display)?;
        self.monitors = monitors;
        if monitor != self.monitor {
            self.monitor = monitor;
            self.cover_dirty = true;
        }
        if layout == self.layout {
            return Ok(());
        }
        self.layout = layout;
        self.conn
            .configure_window(
                self.id,
                &xproto::ConfigureWindowAux::new()
                    .x(i32::from(layout.x))
                    .y(i32::from(layout.y))
                    .width(u32::from(layout.width))
                    .height(u32::from(layout.height)),
            )
            .map_err(text)?;
        self.shape = None;
        self.shown.clear();
        self.upload_all = true;
        self.redraw = true;
        self.raise()
    }

    fn full(&self) -> Area {
        Area {
            x: 0,
            y: 0,
            width: self.layout.width,
            height: self.layout.height,
        }
    }

    fn draw(&mut self, island: &mut dyn Island, now: Instant) -> Result<(), String> {
        let Layout {
            width,
            height,
            scale,
            ..
        } = self.layout;
        let len = usize::from(width) * usize::from(height) * 4;
        self.rgba.resize(len, 0);
        self.next.resize(len, 0);
        island.draw(
            &mut Canvas {
                width: u32::from(width),
                height: u32::from(height),
                scale,
                pixels: &mut self.rgba,
            },
            now,
        );
        to_server_pixels(&self.rgba, &mut self.next, self.msb_first);
        let area = if self.upload_all || self.shown.len() != len {
            Some(self.full())
        } else {
            changed_area(&self.shown, &self.next, width)
        };
        std::mem::swap(&mut self.shown, &mut self.next);
        self.upload_all = false;
        self.redraw = false;
        self.last_draw = Some(now);
        match area {
            Some(area) => self.upload(area),
            None => Ok(()),
        }
    }

    fn upload(&self, area: Area) -> Result<(), String> {
        let stride = usize::from(self.layout.width) * 4;
        if self.shown.len() != stride * usize::from(self.layout.height) {
            return Ok(());
        }
        let max = self
            .conn
            .maximum_request_bytes()
            .saturating_sub(PUT_IMAGE_HEADER);
        let mut data = Vec::new();
        for band in bands(area, max) {
            data.clear();
            let left = usize::from(band.x) * 4;
            let row = usize::from(band.width) * 4;
            for y in band.y..band.y + band.height {
                let start = usize::from(y) * stride + left;
                data.extend_from_slice(&self.shown[start..start + row]);
            }
            self.conn
                .put_image(
                    xproto::ImageFormat::Z_PIXMAP,
                    self.id,
                    self.gc,
                    band.width,
                    band.height,
                    band.x as i16,
                    band.y as i16,
                    0,
                    32,
                    &data,
                )
                .map_err(text)?;
        }
        Ok(())
    }
}

/// `None` when the pointer is on another X screen.
fn pointer_position(
    conn: &RustConnection,
    root: xproto::Window,
) -> Result<Option<(i32, i32)>, String> {
    let pointer = conn
        .query_pointer(root)
        .map_err(text)?
        .reply()
        .map_err(text)?;
    Ok(pointer
        .same_screen
        .then(|| (i32::from(pointer.root_x), i32::from(pointer.root_y))))
}

/// Where the window belongs now: top center of the chosen monitor, at the
/// desktop's scale.
fn query_screen(
    conn: &RustConnection,
    root: xproto::Window,
    has_randr: bool,
    display: Display,
) -> Result<Screen, String> {
    let dpi = x11rb::resource_manager::new_from_default(conn)
        .ok()
        .and_then(|db| db.get_value::<f64>("Xft.dpi", "Xft.Dpi").ok().flatten());
    let gdk = std::env::var("GDK_SCALE").ok();
    let scale = scale_from(gdk.as_deref(), dpi);
    let width = (WINDOW_WIDTH * scale).round() as u16;
    let height = (WINDOW_HEIGHT * scale).round() as u16;

    let mut monitors = if has_randr {
        conn.randr_get_monitors(root, true)
            .map_err(text)?
            .reply()
            .map_err(text)?
            .monitors
    } else {
        Vec::new()
    };
    let areas: Vec<_> = monitors
        .iter()
        .map(|m| {
            let bounds = Bounds {
                x: i32::from(m.x),
                y: i32::from(m.y),
                width: i32::from(m.width),
                height: i32::from(m.height),
            };
            (bounds, m.primary)
        })
        .collect();
    let pointer = match display {
        Display::Pointer => pointer_position(conn, root)?,
        Display::Main => None,
    };
    let count = areas.len().max(1);
    let (monitor, hz) = match pick_monitor(&areas, pointer) {
        Some(index) => {
            let chosen = monitors.swap_remove(index);
            let hz = chosen
                .outputs
                .first()
                .and_then(|&output| refresh_rate(conn, root, output));
            (areas[index].0, hz)
        }
        None => {
            let geometry = conn
                .get_geometry(root)
                .map_err(text)?
                .reply()
                .map_err(text)?;
            let bounds = Bounds {
                x: 0,
                y: 0,
                width: i32::from(geometry.width),
                height: i32::from(geometry.height),
            };
            (bounds, None)
        }
    };
    let x = monitor.x + (monitor.width - i32::from(width)) / 2;
    let hz = hz.unwrap_or(60.0).clamp(60.0, 240.0);
    let coordinate = |v: i32| v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
    Ok(Screen {
        layout: Layout {
            x: coordinate(x),
            y: coordinate(monitor.y),
            width,
            height,
            scale,
            frame: Duration::from_secs_f64(1.0 / hz),
        },
        monitor,
        monitors: count,
    })
}

/// `None` whenever RandR cannot say; the caller then assumes 60 Hz.
fn refresh_rate(conn: &RustConnection, root: xproto::Window, output: randr::Output) -> Option<f64> {
    let resources = conn
        .randr_get_screen_resources_current(root)
        .ok()?
        .reply()
        .ok()?;
    let time = resources.config_timestamp;
    let crtc = conn
        .randr_get_output_info(output, time)
        .ok()?
        .reply()
        .ok()?
        .crtc;
    let mode = conn
        .randr_get_crtc_info(crtc, time)
        .ok()?
        .reply()
        .ok()?
        .mode;
    let mode = resources.modes.iter().find(|m| m.id == mode)?;
    let total = f64::from(mode.htotal) * f64::from(mode.vtotal);
    (total > 0.0 && mode.dot_clock > 0).then(|| f64::from(mode.dot_clock) / total)
}
