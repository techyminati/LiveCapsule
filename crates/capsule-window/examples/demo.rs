// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A plain black pill that grows under the pointer and turns gray while
//! pressed. Enough to judge placement, transparency, click-through, and pacing
//! without the real interface. Clicks outside the pill must reach the desktop.
use capsule_core::*;
use std::time::Instant;

struct Demo {
    hovered: bool,
    pressed: bool,
    width: f32,
    dirty: bool,
}

impl Demo {
    fn target(&self) -> f32 {
        if self.hovered {
            309.0
        } else {
            118.0
        }
    }

    fn rect(&self) -> Rect {
        let height = 30.0 + (self.width - 118.0) / 191.0 * 134.0;
        Rect::new((WINDOW_WIDTH - self.width) / 2.0, 6.0, self.width, height)
    }
}

impl Island for Demo {
    fn wake(&mut self, _now: Instant) -> Flow {
        self.dirty = true;
        Flow::Continue
    }

    fn pointer(&mut self, event: PointerEvent, _now: Instant) {
        println!("{event:?}");
        match event {
            PointerEvent::Moved { .. } => self.hovered = true,
            PointerEvent::Left => self.hovered = false,
            PointerEvent::Down { .. } => self.pressed = true,
            PointerEvent::Up { .. } => self.pressed = false,
        }
        self.dirty = true;
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, _now: Instant) {
        self.width += (self.target() - self.width) * 0.2;
        if (self.target() - self.width).abs() < 0.5 {
            self.width = self.target();
        }
        self.dirty = false;
        let rect = self.rect();
        let radius = 15.0_f32;
        let value = if self.pressed { 90 } else { 0 };
        for y in 0..canvas.height {
            for x in 0..canvas.width {
                let px = (x as f32 + 0.5) / canvas.scale;
                let py = (y as f32 + 0.5) / canvas.scale;
                let dx = (rect.x + radius - px)
                    .max(px - (rect.x + rect.width - radius))
                    .max(0.0);
                let dy = (rect.y + radius - py)
                    .max(py - (rect.y + rect.height - radius))
                    .max(0.0);
                let distance = (dx * dx + dy * dy).sqrt() - radius;
                let alpha = (0.5 - distance * canvas.scale).clamp(0.0, 1.0);
                let i = ((y * canvas.width + x) * 4) as usize;
                let c = (value as f32 * alpha) as u8;
                canvas.pixels[i..i + 4].copy_from_slice(&[c, c, c, (alpha * 255.0) as u8]);
            }
        }
    }

    fn next_frame(&self, _now: Instant) -> NextFrame {
        if self.dirty || self.width != self.target() {
            NextFrame::Now
        } else {
            NextFrame::Idle
        }
    }

    fn hit_region(&self) -> Rect {
        self.rect()
    }
}

fn main() -> Result<(), String> {
    env_logger::init();
    capsule_window::run(Box::new(|_waker| {
        Box::new(Demo {
            hovered: false,
            pressed: false,
            width: 118.0,
            dirty: true,
        })
    }))
}
