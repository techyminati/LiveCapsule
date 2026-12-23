// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    PlayPause,
    Next,
    Previous,
    ToggleIsland,
    ToggleLens,
    ToggleOpenAtLogin,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrayState {
    pub has_media: bool,
    pub playing: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub show_island: bool,
    pub show_lens: bool,
    pub open_at_login: bool,
}

pub struct Tray {}

impl Tray {
    /// Call on the window's thread. `on_action` may run on any thread.
    pub fn new(
        _state: TrayState,
        _on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
    ) -> Result<Self, String> {
        Ok(Self {})
    }

    pub fn update(&mut self, _state: TrayState) {}
}
