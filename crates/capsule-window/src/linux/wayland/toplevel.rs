// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! zwlr_foreign_toplevel_manager_v1: other apps' windows, where the compositor
//! tells. sway, Hyprland, and other wlroots-style ones do; KDE and GNOME do not,
//! and some keep it to privileged clients.

use smithay_client_toolkit::{
    dispatch2::Dispatch2,
    reexports::{
        client::{
            backend::ObjectData, protocol::wl_output::WlOutput, Connection, Proxy, QueueHandle,
        },
        protocols_wlr::foreign_toplevel::v1::client::{
            zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
            zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
        },
    },
    registry::RegistryState,
};
use std::sync::Arc;

use super::logic::{self, Seen, Status};
use super::App;

pub type Handle = ZwlrForeignToplevelHandleV1;

/// Marks the protocol's objects.
struct Foreign;

#[derive(Default, Clone)]
struct State {
    status: Status,
    outputs: Vec<WlOutput>,
}

struct Toplevel {
    handle: Handle,
    /// Changes apply together, at `done`.
    pending: State,
    current: State,
}

pub struct Toplevels {
    manager: ZwlrForeignToplevelManagerV1,
    windows: Vec<Toplevel>,
}

impl Toplevels {
    /// Version 2 is the first that reports fullscreen.
    pub fn bind(registry: &RegistryState, qh: &QueueHandle<App>) -> Option<Self> {
        let manager = registry.bind_one(qh, 2..=3, Foreign).ok()?;
        Some(Self {
            manager,
            windows: Vec::new(),
        })
    }

    pub fn seen(&self) -> Vec<Seen<'_, Handle, WlOutput>> {
        self.windows
            .iter()
            .map(|w| Seen {
                id: &w.handle,
                status: w.current.status,
                outputs: &w.current.outputs,
            })
            .collect()
    }

    fn find(&mut self, handle: &Handle) -> Option<&mut Toplevel> {
        self.windows.iter_mut().find(|w| &w.handle == handle)
    }
}

impl Dispatch2<ZwlrForeignToplevelManagerV1, App> for Foreign {
    fn event(
        &self,
        app: &mut App,
        proxy: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        let Some(toplevels) = app.toplevels.as_mut().filter(|t| &t.manager == proxy) else {
            return;
        };
        match event {
            zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } => {
                toplevels.windows.push(Toplevel {
                    handle: toplevel,
                    pending: State::default(),
                    current: State::default(),
                });
            }
            // The compositor will say no more.
            zwlr_foreign_toplevel_manager_v1::Event::Finished => app.toplevels = None,
            _ => {}
        }
    }

    fn event_created_child(_: u16, qh: &QueueHandle<App>) -> Arc<dyn ObjectData> {
        // `toplevel` is the only event that creates an object.
        qh.make_data::<Handle, _>(Foreign)
    }
}

impl Dispatch2<Handle, App> for Foreign {
    fn event(
        &self,
        app: &mut App,
        handle: &Handle,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Event;
        let Some(toplevels) = app.toplevels.as_mut() else {
            return;
        };
        if let Event::Closed = event {
            toplevels.windows.retain(|w| &w.handle != handle);
            if handle.is_alive() {
                handle.destroy();
            }
            return;
        }
        let Some(window) = toplevels.find(handle) else {
            return;
        };
        match event {
            Event::OutputEnter { output } => window.pending.outputs.push(output),
            Event::OutputLeave { output } => window.pending.outputs.retain(|o| o != &output),
            Event::State { state } => window.pending.status = logic::status(&state),
            Event::Done => window.current = window.pending.clone(),
            _ => {}
        }
    }
}
