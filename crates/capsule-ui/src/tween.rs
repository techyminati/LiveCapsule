// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A timed ease for opacities.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct Tween {
    from: f32,
    pub to: f32,
    start: Instant,
    duration: Duration,
}

impl Tween {
    pub fn new(value: f32, now: Instant) -> Self {
        Self {
            from: value,
            to: value,
            start: now,
            duration: Duration::ZERO,
        }
    }

    /// Does nothing when already heading to `to`.
    pub fn aim(&mut self, to: f32, now: Instant, delay_ms: u64, duration_ms: u64) {
        if to != self.to {
            self.from = self.value(now);
            self.to = to;
            self.start = now + Duration::from_millis(delay_ms);
            self.duration = Duration::from_millis(duration_ms);
        }
    }

    pub fn value(&self, now: Instant) -> f32 {
        if self.done(now) {
            return self.to;
        }
        let t =
            now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32();
        self.from + (self.to - self.from) * (1.0 - (1.0 - t).powi(3))
    }

    pub fn done(&self, now: Instant) -> bool {
        now >= self.start + self.duration
    }
}
