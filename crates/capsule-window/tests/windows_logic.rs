// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Runs the Windows backend's platform-free arithmetic on every host.

#[path = "../src/windows/logic.rs"]
mod logic;

use capsule_core::{PointerEvent, Rect};
use logic::*;
use std::time::Duration;

const REGION: Rect = Rect::new(100.0, 6.0, 200.0, 30.0);

fn run(tracker: &mut Tracker, inputs: &[Input]) -> Vec<PointerEvent> {
    let mut events = Vec::new();
    for &input in inputs {
        tracker.handle(input, REGION, &mut |e| events.push(e));
    }
    events
}

#[test]
fn geometry_scales_and_centers() {
    assert_eq!(window_size(1.0), (420, 240));
    assert_eq!(window_size(1.5), (630, 360));
    assert_eq!(centered_left(0, 1920, 420), 750);
    assert_eq!(centered_left(-1920, 0, 420), -1170);
    assert_eq!(to_logical((150, -30), 1.5), (100.0, -20.0));
}

#[test]
fn lparam_coordinates_are_signed() {
    let packed = ((-7_i16 as u16 as u32) << 16 | (-300_i16 as u16 as u32)) as i32 as isize;
    assert_eq!(point_from_lparam(packed), (-300, -7));
    assert_eq!(point_from_lparam(0x0014_000A), (10, 20));
}

#[test]
fn pixels_swizzle_and_report_alpha() {
    let mut pixels = [1, 2, 3, 4, 5, 6, 7, 8];
    swap_red_blue(&mut pixels);
    assert_eq!(pixels, [3, 2, 1, 4, 7, 6, 5, 8]);
    assert_eq!(alpha_at(&pixels, (2, 1), (1, 0)), 8);
    assert_eq!(alpha_at(&pixels, (2, 1), (2, 0)), 0);
    assert_eq!(alpha_at(&pixels, (2, 1), (-1, 0)), 0);
}

#[test]
fn only_visible_pixels_outside_the_region_pass_through() {
    assert!(wants_pass_through(REGION, (90.0, 20.0), 40));
    assert!(!wants_pass_through(REGION, (90.0, 20.0), 0));
    assert!(!wants_pass_through(REGION, (150.0, 20.0), 255));
}

#[test]
fn timer_waits_are_relative_and_never_zero() {
    assert_eq!(timer_due(Duration::from_millis(1)), -10_000);
    assert_eq!(timer_due(Duration::ZERO), -1);
}

#[test]
fn leaving_the_region_reports_left_once() {
    let mut tracker = Tracker::default();
    let events = run(
        &mut tracker,
        &[
            Input::Move { x: 150.0, y: 20.0 },
            Input::Move { x: 10.0, y: 20.0 },
            Input::Leave,
        ],
    );
    assert_eq!(
        events,
        [
            PointerEvent::Moved { x: 150.0, y: 20.0 },
            PointerEvent::Left
        ]
    );
}

#[test]
fn a_drag_continues_outside_and_leaves_on_release() {
    let mut tracker = Tracker::default();
    let events = run(
        &mut tracker,
        &[
            Input::Down { x: 150.0, y: 20.0 },
            Input::Move { x: -5.0, y: 300.0 },
            Input::Leave,
            Input::Up { x: -5.0, y: 300.0 },
            Input::CaptureLost,
        ],
    );
    assert_eq!(
        events,
        [
            PointerEvent::Down { x: 150.0, y: 20.0 },
            PointerEvent::Moved { x: -5.0, y: 300.0 },
            PointerEvent::Up { x: -5.0, y: 300.0 },
            PointerEvent::Left,
        ]
    );
}

#[test]
fn lost_capture_releases_and_a_shrinking_region_leaves() {
    let mut tracker = Tracker::default();
    let events = run(
        &mut tracker,
        &[Input::Down { x: 150.0, y: 20.0 }, Input::CaptureLost],
    );
    assert_eq!(events.last(), Some(&PointerEvent::Left));

    run(&mut tracker, &[Input::Move { x: 150.0, y: 20.0 }]);
    let mut left = Vec::new();
    tracker.resync((150.0, 20.0), Rect::default(), &mut |e| left.push(e));
    assert_eq!(left, [PointerEvent::Left]);
}
