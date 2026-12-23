// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The island itself: which presentation to show, how it moves, what it draws.

use capsule_core::*;
use std::time::Instant;

pub struct IslandView {}

impl IslandView {
    pub fn new(_settings: Settings, _reduced_motion: bool, _now: Instant) -> Self {
        Self {}
    }

    pub fn set_media(&mut self, _media: Option<NowPlaying>, _now: Instant) {}

    pub fn set_power(&mut self, _power: Option<PowerState>, _now: Instant) {}

    pub fn set_settings(&mut self, _settings: Settings, _now: Instant) {}

    /// Returns the command to send to the player, if the event triggered one.
    pub fn pointer(&mut self, _event: PointerEvent, _now: Instant) -> Option<MediaCommand> {
        None
    }

    pub fn draw(&mut self, canvas: &mut Canvas<'_>, _now: Instant) {
        canvas.pixels.fill(0);
    }

    pub fn next_frame(&self, _now: Instant) -> NextFrame {
        NextFrame::Idle
    }

    pub fn hit_region(&self) -> Rect {
        Rect::default()
    }
}
