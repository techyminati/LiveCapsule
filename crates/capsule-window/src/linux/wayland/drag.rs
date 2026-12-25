// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! File drag and drop over `wl_data_device`. Lists travel through pipes that
//! the event loop watches, so another client can never stall it.

use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::time::Instant;

use capsule_core::FileDrag;
use smithay_client_toolkit::{
    data_device_manager::{
        data_device::{DataDevice, DataDeviceData, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{DataSourceHandler, DragSource},
        DataDeviceManagerState, WritePipe,
    },
    reexports::{
        calloop::{generic::Generic, Interest, LoopHandle, Mode, PostAction, RegistrationToken},
        client::{
            globals::GlobalList,
            protocol::{
                wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
                wl_data_source::WlDataSource, wl_seat::WlSeat, wl_surface::WlSurface,
            },
            Connection, Proxy, QueueHandle,
        },
    },
    shell::WaylandSurface,
};

use super::App;
use crate::linux::dnd::{
    existing_files, uri_list, Incoming, FINISH_TIMEOUT, LIST_TIMEOUT, MAX_LIST, URI_LIST,
};

/// What starting a drag takes from the press.
pub(super) struct Press {
    pub seat: WlSeat,
    pub serial: u32,
}

/// The pipe that a list is coming through.
struct Reading {
    token: RegistrationToken,
    deadline: Instant,
}

/// A drag from another client over the surface.
struct Offered {
    id: u64,
    offer: DragOffer,
    logic: Incoming,
    /// What the source was last told.
    accepting: Option<bool>,
    action: DndAction,
    reading: Option<Reading>,
    dropped: bool,
}

/// The island's own drag.
struct Outgoing {
    source: DragSource,
    list: Vec<u8>,
    /// The finger dragging; `None` for the mouse.
    finger: Option<i32>,
    served: bool,
    /// The compositor showed that the drag is on.
    started: bool,
    /// Set by the drop: gives up on a target that never finishes.
    deadline: Option<Instant>,
}

pub(super) struct Drag {
    /// `None` where the compositor has no data device; nothing drags then.
    manager: Option<DataDeviceManagerState>,
    devices: Vec<(WlSeat, DataDevice)>,
    events: LoopHandle<'static, App>,
    host: String,
    incoming: Option<Offered>,
    outgoing: Option<Outgoing>,
    /// Tells the pipes of one drag from those of the next.
    drags: u64,
    pub mouse_press: Option<Press>,
    pub finger_press: Option<Press>,
}

impl Drag {
    pub fn new(
        globals: &GlobalList,
        qh: &QueueHandle<App>,
        events: LoopHandle<'static, App>,
        host: String,
    ) -> Self {
        let manager = DataDeviceManagerState::bind(globals, qh)
            .inspect_err(|error| log::warn!("no drag and drop: {error}"))
            .ok();
        Self {
            manager,
            devices: Vec::new(),
            events,
            host,
            incoming: None,
            outgoing: None,
            drags: 0,
            mouse_press: None,
            finger_press: None,
        }
    }

    pub fn add_seat(&mut self, qh: &QueueHandle<App>, seat: &WlSeat) {
        let Some(manager) = &self.manager else {
            return;
        };
        if !self.devices.iter().any(|(owner, _)| owner == seat) {
            let device = manager.get_data_device(qh, seat);
            self.devices.push((seat.clone(), device));
        }
    }

    pub fn remove_seat(&mut self, seat: &WlSeat) {
        self.devices.retain(|(owner, _)| owner != seat);
    }

    /// Either way, the surface stays as it is meanwhile.
    pub fn active(&self) -> bool {
        self.incoming.is_some() || self.outgoing.is_some()
    }
}

impl App {
    /// Call after a move with the button or finger down: the island may want
    /// to drag files out.
    pub(super) fn ask_for_drag(&mut self, finger: Option<i32>) {
        let Some(files) = self.island.take_drag() else {
            return;
        };
        // The press ends here, whatever becomes of the drag.
        let press = if finger.is_some() {
            self.finger.surrender();
            self.finger.lift();
            self.finger_id = None;
            let left = self.finger.settle(self.island.hit_region());
            self.send(left);
            self.drag.finger_press.take()
        } else {
            self.mouse.surrender();
            self.drag.mouse_press.take()
        };
        self.end_drag(None);
        if !self.start_drag(press, &files, finger) {
            log::warn!("could not start a drag");
            self.island
                .files(FileDrag::Ended { taken: false }, Instant::now());
        }
    }

    fn start_drag(&mut self, press: Option<Press>, files: &[PathBuf], finger: Option<i32>) -> bool {
        let list = uri_list(files);
        let (Some(press), Some(manager), Some(window)) = (press, &self.drag.manager, &self.window)
        else {
            return false;
        };
        // Older versions never say how a drag ended.
        if list.is_empty() || manager.data_device_manager().version() < 3 {
            return false;
        }
        let Some((_, device)) = self.drag.devices.iter().find(|(s, _)| *s == press.seat) else {
            return false;
        };
        let source = manager.create_drag_and_drop_source(&self.qh, [URI_LIST], DndAction::Copy);
        source.start_drag(device, window.layer.wl_surface(), None, press.serial);
        self.drag.outgoing = Some(Outgoing {
            source,
            list,
            finger,
            served: false,
            started: false,
            deadline: None,
        });
        true
    }

    /// Reports the end of the drag out, once. `None` takes what is known.
    fn end_drag(&mut self, taken: Option<bool>) {
        let Some(outgoing) = self.drag.outgoing.take() else {
            return;
        };
        let taken = taken.unwrap_or(outgoing.served && outgoing.deadline.is_some());
        // Dropping the source destroys it, which cancels a drag still going.
        drop(outgoing);
        self.island.files(FileDrag::Ended { taken }, Instant::now());
    }

    /// The pointer left the surface, which a held button only allows once a
    /// drag has taken it.
    pub(super) fn pointer_taken(&mut self) {
        if let Some(outgoing) = self.drag.outgoing.as_mut() {
            outgoing.started |= outgoing.finger.is_none();
        }
    }

    /// A compositor silently ignores a drag whose press is over. A button
    /// event reaching us before any sign of the drag shows that there is none.
    pub(super) fn pointer_returned(&mut self) {
        let lost = |o: &Outgoing| o.finger.is_none() && !o.started;
        if self.drag.outgoing.as_ref().is_some_and(lost) {
            self.end_drag(Some(false));
        }
    }

    pub(super) fn finger_returned(&mut self, id: i32) {
        let lost = |o: &Outgoing| o.finger == Some(id) && !o.started;
        if self.drag.outgoing.as_ref().is_some_and(lost) {
            self.end_drag(Some(false));
        }
    }

    /// The seat or the surface is gone.
    pub(super) fn abort_drags(&mut self) {
        self.drop_incoming();
        self.end_drag(None);
    }

    /// How long the loop may sleep before [`App::expire_drags`] is due.
    pub(super) fn drag_wait(&self) -> Option<std::time::Duration> {
        let reading = self.drag.incoming.as_ref().and_then(|i| i.reading.as_ref());
        let outgoing = self.drag.outgoing.as_ref().and_then(|o| o.deadline);
        reading
            .map(|r| r.deadline)
            .into_iter()
            .chain(outgoing)
            .min()
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    pub(super) fn expire_drags(&mut self) {
        let now = Instant::now();
        let reading = self.drag.incoming.as_ref().and_then(|i| i.reading.as_ref());
        if reading.is_some_and(|r| now >= r.deadline) {
            self.stop_reading();
            self.list_arrived(Vec::new());
        }
        let outgoing = self.drag.outgoing.as_ref().and_then(|o| o.deadline);
        if outgoing.is_some_and(|at| now >= at) {
            self.end_drag(None);
        }
    }

    fn stop_reading(&mut self) {
        if let Some(reading) = self.drag.incoming.as_mut().and_then(|i| i.reading.take()) {
            self.drag.events.remove(reading.token);
        }
    }

    fn drop_incoming(&mut self) {
        self.stop_reading();
        let Some(mut incoming) = self.drag.incoming.take() else {
            return;
        };
        // Past the drop the offer is ours to destroy.
        if incoming.dropped {
            incoming.offer.destroy();
        }
        if let Some(event) = incoming.logic.leave() {
            self.island.files(event, Instant::now());
        }
    }

    /// Tells the island and then the source where the drag stands.
    fn answer(&mut self) {
        let Some(incoming) = self.drag.incoming.as_mut().filter(|i| !i.dropped) else {
            return;
        };
        if let Some(event) = incoming.logic.report(self.island.hit_region()) {
            self.island.files(event, Instant::now());
        }
        let wanted = incoming.logic.wanted(self.island.hit_region());
        if incoming.accepting == Some(wanted) {
            return;
        }
        incoming.accepting = Some(wanted);
        let (mime, action) = if wanted {
            (Some(URI_LIST.to_owned()), DndAction::Copy)
        } else {
            (None, DndAction::empty())
        };
        incoming.offer.accept_mime_type(incoming.offer.serial, mime);
        incoming.offer.set_actions(action, action);
    }

    /// Asks for the list. It is wanted before the drop, so that the island
    /// only ever hears of local files.
    fn read_list(&mut self) {
        let Some(incoming) = self.drag.incoming.as_mut() else {
            return;
        };
        let id = incoming.id;
        let token = incoming
            .offer
            .receive(URI_LIST.to_owned())
            .and_then(|pipe| {
                let pipe = OwnedFd::from(pipe);
                rustix::io::ioctl_fionbio(&pipe, true)?;
                let mut list = Vec::new();
                self.drag
                    .events
                    .insert_source(
                        Generic::new(pipe, Interest::READ, Mode::Level),
                        move |_, pipe, app: &mut App| {
                            let mut chunk = [0; 4096];
                            loop {
                                match rustix::io::read(&**pipe, &mut chunk) {
                                    Ok(0) => break,
                                    Ok(read) if list.len() + read <= MAX_LIST => {
                                        list.extend_from_slice(&chunk[..read]);
                                    }
                                    Err(rustix::io::Errno::AGAIN) => {
                                        return Ok(PostAction::Continue);
                                    }
                                    Err(rustix::io::Errno::INTR) => {}
                                    // Too long, or broken.
                                    Ok(_) | Err(_) => {
                                        list.clear();
                                        break;
                                    }
                                }
                            }
                            if let Some(incoming) = &mut app.drag.incoming {
                                if incoming.id == id {
                                    incoming.reading = None;
                                    app.list_arrived(std::mem::take(&mut list));
                                }
                            }
                            Ok(PostAction::Remove)
                        },
                    )
                    .map_err(|error| std::io::Error::other(error.to_string()))
            });
        match token {
            Ok(token) => {
                incoming.reading = Some(Reading {
                    token,
                    deadline: Instant::now() + LIST_TIMEOUT,
                });
            }
            Err(error) => {
                log::warn!("could not read a dragged list: {error}");
                self.list_arrived(Vec::new());
            }
        }
    }

    fn list_arrived(&mut self, list: Vec<u8>) {
        let files = existing_files(&list, &self.drag.host);
        let Some(incoming) = self.drag.incoming.as_mut() else {
            return;
        };
        incoming.logic.resolve(files);
        if incoming.dropped {
            self.complete_drop();
        } else {
            self.answer();
        }
    }

    fn complete_drop(&mut self) {
        let Some(incoming) = self.drag.incoming.take() else {
            return;
        };
        let offer = incoming.offer;
        let (events, taken) = incoming.logic.finish(self.island.hit_region());
        for event in events {
            self.island.files(event, Instant::now());
        }
        // Finishing without an accepted copy is a protocol error.
        let agreed = offer.inner().version() < 3
            || (incoming.accepting == Some(true) && incoming.action == DndAction::Copy);
        if taken && agreed {
            offer.finish();
        }
        offer.destroy();
    }
}

impl DataDeviceHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        x: f64,
        y: f64,
        surface: &WlSurface,
    ) {
        self.drop_incoming();
        // A drag of ours that started is over one of our surfaces at once.
        if let Some(outgoing) = self.drag.outgoing.as_mut() {
            outgoing.started = true;
        }
        let Some(offer) = device
            .data::<DataDeviceData>()
            .and_then(DataDeviceData::drag_offer)
        else {
            return;
        };
        // Our own drag, until it is dropped, is refused like any other that
        // is not wanted.
        let own = self
            .drag
            .outgoing
            .as_ref()
            .is_some_and(|o| o.deadline.is_none());
        let files = offer.with_mime_types(|types| types.iter().any(|t| t == URI_LIST));
        if own || !files || !self.owns(surface) {
            offer.accept_mime_type(offer.serial, None);
            offer.set_actions(DndAction::empty(), DndAction::empty());
            return;
        }
        // No pointer events while files are over the island.
        self.abort_mouse();
        self.drag.drags += 1;
        self.drag.incoming = Some(Offered {
            id: self.drag.drags,
            offer,
            logic: Incoming::new((x as f32, y as f32)),
            accepting: None,
            action: DndAction::empty(),
            reading: None,
            dropped: false,
        });
        self.answer();
        self.read_list();
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        // A leave after the drop changes nothing.
        if self.drag.incoming.as_ref().is_some_and(|i| !i.dropped) {
            self.drop_incoming();
        }
    }

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, x: f64, y: f64) {
        if let Some(incoming) = self.drag.incoming.as_mut().filter(|i| !i.dropped) {
            incoming.logic.move_to((x as f32, y as f32));
            self.answer();
        }
    }

    // The clipboard is none of our business.
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        let Some(incoming) = self.drag.incoming.as_mut() else {
            return;
        };
        incoming.dropped = true;
        if !incoming.logic.pending() {
            self.complete_drop();
        }
    }
}

// Both are called with the offer's data locked: nothing here may look at it.
impl DataOfferHandler for App {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }

    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        offer: &mut DragOffer,
        action: DndAction,
    ) {
        if let Some(incoming) = self.drag.incoming.as_mut() {
            if incoming.offer == *offer {
                incoming.action = action;
            }
        }
    }
}

impl App {
    fn outgoing(&mut self, source: &WlDataSource) -> Option<&mut Outgoing> {
        self.drag
            .outgoing
            .as_mut()
            .filter(|o| o.source.inner() == source)
    }
}

impl DataSourceHandler for App {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        _: Option<String>,
    ) {
        if let Some(outgoing) = self.outgoing(source) {
            outgoing.started = true;
        }
    }

    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        mime: String,
        pipe: WritePipe,
    ) {
        let Some(outgoing) = self.outgoing(source).filter(|_| mime == URI_LIST) else {
            return;
        };
        outgoing.served = true;
        let list = outgoing.list.clone();
        let pipe = OwnedFd::from(pipe);
        if let Err(error) = rustix::io::ioctl_fionbio(&pipe, true) {
            log::warn!("could not hand over the dragged files: {error}");
            return;
        }
        let mut written = 0;
        let writer = Generic::new(pipe, Interest::WRITE, Mode::Level);
        // Written as the target reads; the pipe closes when the list is out.
        let watched = self
            .drag
            .events
            .insert_source(writer, move |_, pipe, _: &mut App| {
                while written < list.len() {
                    match rustix::io::write(&**pipe, &list[written..]) {
                        Ok(count) => written += count,
                        Err(rustix::io::Errno::AGAIN) => return Ok(PostAction::Continue),
                        Err(rustix::io::Errno::INTR) => {}
                        Err(_) => break,
                    }
                }
                Ok(PostAction::Remove)
            });
        if let Err(error) = watched {
            log::warn!("could not hand over the dragged files: {error}");
        }
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if self.outgoing(source).is_some() {
            self.end_drag(Some(false));
        }
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if let Some(outgoing) = self.outgoing(source) {
            outgoing.started = true;
            outgoing.deadline = Some(Instant::now() + FINISH_TIMEOUT);
        }
    }

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if self.outgoing(source).is_some() {
            self.end_drag(Some(true));
        }
    }

    fn action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        _: DndAction,
    ) {
        if let Some(outgoing) = self.outgoing(source) {
            outgoing.started = true;
        }
    }
}
