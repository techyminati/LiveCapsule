// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The parts of the Wayland backend that need no compositor: sizes, pixel
//! order, input regions, reconnect pacing, and pointer bookkeeping.

use capsule_core::{PointerEvent, Rect, WINDOW_HEIGHT, WINDOW_WIDTH};
use std::time::Duration;

/// Keeps a broken compositor value from asking for an enormous buffer.
pub fn sane_scale(scale: f64) -> f64 {
    if scale.is_finite() {
        scale.clamp(0.5, 8.0)
    } else {
        1.0
    }
}

/// Physical size of the window, rounded as wp_fractional_scale_v1 asks.
pub fn buffer_size(scale: f64) -> (u32, u32) {
    let side = |logical: f32| (f64::from(logical) * scale).round() as u32;
    (side(WINDOW_WIDTH), side(WINDOW_HEIGHT))
}

/// The whole-pixel rectangle covering `rect` inside the window, as
/// `[x, y, width, height]`, or `None` when nothing should take input.
pub fn input_region(rect: Rect) -> Option<[i32; 4]> {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let left = rect.x.floor().clamp(0.0, WINDOW_WIDTH) as i32;
    let top = rect.y.floor().clamp(0.0, WINDOW_HEIGHT) as i32;
    let right = (rect.x + rect.width).ceil().clamp(0.0, WINDOW_WIDTH) as i32;
    let bottom = (rect.y + rect.height).ceil().clamp(0.0, WINDOW_HEIGHT) as i32;
    (right > left && bottom > top).then(|| [left, top, right - left, bottom - top])
}

/// Premultiplied RGBA to the little-endian byte order of wl_shm ARGB8888.
pub fn rgba_to_bgra(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

const FIRST_RETRY: Duration = Duration::from_millis(200);
const LAST_RETRY: Duration = Duration::from_secs(5);

/// How long to wait before recreating a surface the compositor closed.
#[derive(Default)]
pub struct Backoff(Duration);

impl Backoff {
    /// `lived` is how long the closed surface lasted; a stable one starts over.
    pub fn next(&mut self, lived: Duration) -> Duration {
        self.0 = if lived > LAST_RETRY || self.0.is_zero() {
            FIRST_RETRY
        } else {
            (self.0 * 2).min(LAST_RETRY)
        };
        self.0
    }
}

/// Where a released or cancelled press lands so that it clicks nothing.
const NOWHERE: PointerEvent = PointerEvent::Up { x: -1.0, y: -1.0 };

/// Turns one input device's raw events into the island's pointer contract.
#[derive(Default)]
pub struct Tracker {
    inside: bool,
    pressed: bool,
    /// The island has seen the pointer and is owed a `Left`.
    hovering: bool,
    x: f32,
    y: f32,
}

impl Tracker {
    pub fn enter(&mut self, x: f32, y: f32) -> Vec<PointerEvent> {
        // A press still open here lost its release to a broken grab.
        let lost = std::mem::take(&mut self.pressed).then_some(NOWHERE);
        self.inside = true;
        lost.into_iter().chain([self.motion(x, y)]).collect()
    }

    pub fn motion(&mut self, x: f32, y: f32) -> PointerEvent {
        (self.x, self.y) = (x, y);
        self.hovering = true;
        PointerEvent::Moved { x, y }
    }

    pub fn leave(&mut self) -> Option<PointerEvent> {
        self.inside = false;
        if self.pressed {
            return None;
        }
        std::mem::take(&mut self.hovering).then_some(PointerEvent::Left)
    }

    pub fn press(&mut self, x: f32, y: f32) -> PointerEvent {
        (self.x, self.y) = (x, y);
        self.pressed = true;
        self.hovering = true;
        PointerEvent::Down { x, y }
    }

    pub fn release(&mut self, x: f32, y: f32) -> Option<PointerEvent> {
        (self.x, self.y) = (x, y);
        std::mem::take(&mut self.pressed).then_some(PointerEvent::Up { x, y })
    }

    /// Call after the island handled a release: the `Left` held back during the
    /// drag is due if the pointer ended up outside.
    pub fn settle(&mut self, hit: Rect) -> Option<PointerEvent> {
        let outside = !self.inside || !hit.contains(self.x, self.y);
        (!self.pressed && outside && std::mem::take(&mut self.hovering))
            .then_some(PointerEvent::Left)
    }

    pub fn position(&self) -> (f32, f32) {
        (self.x, self.y)
    }

    /// A finger lifted: it cannot go on hovering.
    pub fn lift(&mut self) {
        self.inside = false;
    }

    /// The device or surface is gone.
    pub fn abort(&mut self) -> Vec<PointerEvent> {
        let up = std::mem::take(&mut self.pressed).then_some(NOWHERE);
        up.into_iter().chain(self.leave()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIT: Rect = Rect::new(151.0, 6.0, 118.0, 30.0);

    #[test]
    fn sizes_follow_the_scale() {
        assert_eq!(buffer_size(1.0), (420, 240));
        assert_eq!(buffer_size(1.25), (525, 300));
        assert_eq!(buffer_size(sane_scale(f64::NAN)), (420, 240));
        assert_eq!(buffer_size(sane_scale(1e9)), (3360, 1920));
    }

    #[test]
    fn regions_cover_the_shape_and_stay_inside() {
        let region = input_region(Rect::new(150.5, 6.0, 118.0, 30.0));
        assert_eq!(region, Some([150, 6, 119, 30]));
        assert_eq!(input_region(Rect::default()), None);
        let huge = Rect::new(-10.0, -10.0, 1000.0, 1000.0);
        assert_eq!(input_region(huge), Some([0, 0, 420, 240]));
    }

    #[test]
    fn red_and_blue_swap() {
        let mut pixels = [1, 2, 3, 4, 5, 6, 7, 8];
        rgba_to_bgra(&mut pixels);
        assert_eq!(pixels, [3, 2, 1, 4, 7, 6, 5, 8]);
    }

    #[test]
    fn retries_slow_down_until_a_surface_lasts() {
        let mut backoff = Backoff::default();
        assert_eq!(backoff.next(Duration::ZERO), FIRST_RETRY);
        assert_eq!(backoff.next(Duration::ZERO), FIRST_RETRY * 2);
        for _ in 0..10 {
            backoff.next(Duration::ZERO);
        }
        assert_eq!(backoff.next(Duration::ZERO), LAST_RETRY);
        assert_eq!(backoff.next(Duration::from_secs(60)), FIRST_RETRY);
    }

    #[test]
    fn left_waits_for_the_end_of_a_drag() {
        let mut tracker = Tracker::default();
        tracker.enter(200.0, 20.0);
        tracker.press(200.0, 20.0);
        assert_eq!(tracker.leave(), None);
        assert_eq!(tracker.settle(HIT), None);
        assert!(tracker.release(10.0, 200.0).is_some());
        assert_eq!(tracker.settle(HIT), Some(PointerEvent::Left));
        assert_eq!(tracker.leave(), None);
    }

    #[test]
    fn a_release_inside_keeps_hovering_and_abort_clicks_nothing() {
        let mut tracker = Tracker::default();
        tracker.enter(200.0, 20.0);
        tracker.press(200.0, 20.0);
        tracker.release(201.0, 20.0);
        assert_eq!(tracker.settle(HIT), None);
        tracker.press(200.0, 20.0);
        assert_eq!(tracker.abort(), vec![NOWHERE, PointerEvent::Left]);
        assert!(tracker.abort().is_empty());
    }
}
