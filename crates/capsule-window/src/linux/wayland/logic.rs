// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The parts of the Wayland backend that need no compositor: sizes, pixel
//! order, input regions, reconnect pacing, pointer bookkeeping, and what other
//! windows mean for the island.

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

/// What a zwlr_foreign_toplevel_handle_v1 says about its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    pub minimized: bool,
    pub activated: bool,
    pub fullscreen: bool,
}

/// Reads the handle's `state` array of native-endian values.
pub fn status(states: &[u8]) -> Status {
    let mut status = Status::default();
    for &value in states.as_chunks::<4>().0 {
        match u32::from_ne_bytes(value) {
            1 => status.minimized = true,
            2 => status.activated = true,
            3 => status.fullscreen = true,
            _ => {}
        }
    }
    status
}

/// One window of another app, and the outputs it is on.
pub struct Seen<'a, K, O> {
    pub id: &'a K,
    pub status: Status,
    pub outputs: &'a [O],
}

/// Which window covers the island's output. The protocol says nothing about
/// workspaces, so a fullscreen window counts while it is activated, and then
/// for as long as the focus is on another output.
pub fn covering<K: Clone + PartialEq, O: PartialEq>(
    windows: &[Seen<'_, K, O>],
    island: &O,
    previous: Option<&K>,
) -> Option<K> {
    let covers = |w: &&Seen<'_, K, O>| {
        w.status.fullscreen && !w.status.minimized && w.outputs.contains(island)
    };
    if let Some(window) = windows.iter().filter(covers).find(|w| w.status.activated) {
        return Some(window.id.clone());
    }
    let focus_elsewhere = windows
        .iter()
        .any(|w| w.status.activated && !w.outputs.contains(island));
    windows
        .iter()
        .filter(covers)
        .find(|w| focus_elsewhere && Some(w.id) == previous)
        .map(|w| w.id.clone())
}

/// The output of the window in use.
pub fn active_output<'a, K, O>(windows: &[Seen<'a, K, O>]) -> Option<&'a O> {
    windows
        .iter()
        .find(|w| w.status.activated)
        .and_then(|w| w.outputs.first())
}

/// The output to move to, when the window in use is not on the island's.
pub fn follow<'a, K, O: PartialEq>(windows: &[Seen<'a, K, O>], island: &O) -> Option<&'a O> {
    let active = windows.iter().find(|w| w.status.activated)?;
    if active.outputs.contains(island) {
        return None;
    }
    active.outputs.first()
}

/// Without the toplevel protocol the compositor's stacking does the hiding: it
/// draws fullscreen windows above the `top` layer and below `overlay`.
pub fn yields_to_fullscreen(watch_fullscreen: bool, has_toplevels: bool) -> bool {
    watch_fullscreen && !has_toplevels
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

    pub fn pressed(&self) -> bool {
        self.pressed
    }

    /// Held down, or on the island: not the moment to move the surface.
    pub fn busy(&self, hit: Rect) -> bool {
        self.pressed || (self.inside && hit.contains(self.x, self.y))
    }

    pub fn position(&self) -> (f32, f32) {
        (self.x, self.y)
    }

    /// A drag of the system's own took the press over: no `Up` may follow.
    pub fn surrender(&mut self) {
        self.pressed = false;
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

    fn seen<'a>(id: &'a u8, states: &[u32], outputs: &'a [u8]) -> Seen<'a, u8, u8> {
        let bytes: Vec<u8> = states.iter().flat_map(|s| s.to_ne_bytes()).collect();
        Seen {
            id,
            status: status(&bytes),
            outputs,
        }
    }

    #[test]
    fn states_are_read_from_the_array() {
        assert_eq!(seen(&1, &[], &[]).status, Status::default());
        let both = seen(&1, &[2, 3, 9], &[]).status;
        assert!(both.activated && both.fullscreen && !both.minimized);
        assert!(seen(&1, &[1], &[]).status.minimized);
    }

    #[test]
    fn fullscreen_counts_on_our_output_and_while_focus_is_away() {
        let game = |states| seen(&1, states, &[0]);
        let other = |states, outputs| seen(&2, states, outputs);
        assert_eq!(covering(&[game(&[2, 3])], &0, None), Some(1));
        assert_eq!(covering(&[game(&[2, 3])], &7, None), None);
        assert_eq!(covering(&[game(&[1, 2, 3])], &0, None), None);
        // Not focused: it may be on a hidden workspace.
        assert_eq!(covering(&[game(&[3])], &0, Some(&1)), None);
        let away = [game(&[3]), other(&[2], &[5])];
        assert_eq!(covering(&away, &0, Some(&1)), Some(1));
        assert_eq!(covering(&away, &0, None), None);
        let here = [game(&[3]), other(&[2], &[0])];
        assert_eq!(covering(&here, &0, Some(&1)), None);
    }

    #[test]
    fn the_island_follows_the_focused_window() {
        let windows = [seen(&1, &[], &[4]), seen(&2, &[2], &[5, 6])];
        assert_eq!(active_output(&windows), Some(&5));
        assert_eq!(follow(&windows, &4), Some(&5));
        assert_eq!(follow(&windows, &6), None);
        assert_eq!(follow(&windows[..1], &5), None);
        assert!(yields_to_fullscreen(true, false));
        assert!(!yields_to_fullscreen(true, true));
        assert!(!yields_to_fullscreen(false, false));
    }

    #[test]
    fn the_surface_stays_put_while_in_use() {
        let mut tracker = Tracker::default();
        assert!(!tracker.busy(HIT));
        tracker.enter(200.0, 20.0);
        assert!(tracker.busy(HIT));
        tracker.press(200.0, 20.0);
        tracker.leave();
        assert!(tracker.busy(HIT));
        tracker.release(10.0, 200.0);
        assert!(!tracker.busy(HIT));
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
    fn a_surrendered_press_ends_without_an_up() {
        let mut tracker = Tracker::default();
        tracker.enter(200.0, 20.0);
        tracker.press(200.0, 20.0);
        tracker.surrender();
        assert_eq!(tracker.release(200.0, 20.0), None);
        assert_eq!(tracker.leave(), Some(PointerEvent::Left));
        assert_eq!(tracker.abort(), Vec::new());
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
