// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Runs the Windows backend's platform-free arithmetic on every host.

#[path = "../src/windows/logic.rs"]
mod logic;

use capsule_core::{FileDrag, PointerEvent, Rect};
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

const MONITOR: Edges = Edges {
    left: 0,
    top: 0,
    right: 1920,
    bottom: 1080,
};
const FRAMED: u32 = WS_CAPTION | WS_THICKFRAME;

/// A borderless window that fills the monitor.
fn fullscreen() -> Candidate {
    Candidate {
        class: "Chrome_WidgetWin_1".into(),
        visible: true,
        bounds: MONITOR,
        on_monitor: true,
        ..Candidate::default()
    }
}

fn verdict(change: impl FnOnce(&mut Candidate)) -> Verdict {
    let mut window = fullscreen();
    change(&mut window);
    judge(&window, MONITOR)
}

#[test]
fn borderless_windows_that_fill_the_monitor_cover_it() {
    // Browser video and F11, borderless games.
    assert_eq!(verdict(|_| {}), Verdict::Covers);
    // A browser that was maximized before it went fullscreen.
    assert_eq!(verdict(|w| w.maximized = true), Verdict::Covers);
    assert_eq!(verdict(|w| w.class = "screenClass".into()), Verdict::Covers);
    // Not zoomed, so a leftover frame style does not matter.
    assert_eq!(verdict(|w| w.style = FRAMED), Verdict::Covers);
}

#[test]
fn exclusive_games_count_on_their_own_monitor_only() {
    let small = Edges {
        right: 800,
        bottom: 600,
        ..MONITOR
    };
    let exclusive = |on_monitor| {
        verdict(|w| {
            w.bounds = small;
            w.exclusive = true;
            w.on_monitor = on_monitor;
        })
    };
    assert_eq!(exclusive(true), Verdict::Covers);
    assert_eq!(exclusive(false), Verdict::Elsewhere);
}

#[test]
fn maximized_and_ordinary_windows_do_not_cover() {
    // With an auto-hidden taskbar the overhang covers the whole monitor.
    let overhang = Edges {
        left: -8,
        top: -8,
        right: 1928,
        bottom: 1088,
    };
    for style in [FRAMED, WS_CAPTION, WS_THICKFRAME] {
        let got = verdict(|w| {
            w.bounds = overhang;
            w.maximized = true;
            w.style = style;
        });
        assert_eq!(got, Verdict::Uncovered, "{style:#x}");
    }
    // Above a taskbar, or one pixel short.
    assert_eq!(verdict(|w| w.bounds.bottom = 1032), Verdict::Uncovered);
    assert_eq!(verdict(|w| w.bounds.left = 1), Verdict::Uncovered);
}

#[test]
fn the_shell_ourselves_and_unseen_windows_say_nothing() {
    for class in [
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Windows.UI.Core.CoreWindow",
        "XamlExplorerHostIslandWindow",
    ] {
        let got = verdict(|w| w.class = class.into());
        assert_eq!(got, Verdict::Elsewhere, "{class}");
    }
    assert_eq!(verdict(|w| w.own_process = true), Verdict::Elsewhere);
    assert_eq!(verdict(|w| w.visible = false), Verdict::Elsewhere);
    assert_eq!(verdict(|w| w.cloaked = true), Verdict::Elsewhere);
    assert_eq!(verdict(|w| w.minimized = true), Verdict::Elsewhere);
}

#[test]
fn only_the_island_monitor_counts() {
    let second = Edges {
        left: 1920,
        top: 0,
        right: 3840,
        bottom: 1080,
    };
    let got = verdict(|w| {
        w.bounds = second;
        w.on_monitor = false;
    });
    assert_eq!(got, Verdict::Elsewhere);
    // One window stretched over both monitors.
    let got = verdict(|w| {
        w.bounds.right = 3840;
        w.on_monitor = false;
    });
    assert_eq!(got, Verdict::Covers);
}

#[test]
fn a_background_fullscreen_window_is_remembered_while_it_lasts() {
    let gone = |_| Verdict::Elsewhere;
    let still = |_| Verdict::Covers;
    assert_eq!(
        covering_window(Some((1, Verdict::Covers)), None, gone),
        Some(1)
    );
    // Working on a second monitor.
    let other = Some((2, Verdict::Elsewhere));
    assert_eq!(covering_window(other, Some(1), still), Some(1));
    assert_eq!(covering_window(None, Some(1), still), Some(1));
    // Minimized or closed.
    assert_eq!(covering_window(other, Some(1), gone), None);
    // Another window in front on the same monitor.
    let front = Some((2, Verdict::Uncovered));
    assert_eq!(covering_window(front, Some(1), still), None);
    assert_eq!(covering_window(other, None, still), None);
}

#[test]
fn only_offered_copies_inside_the_region_are_accepted() {
    let inside = (150.0, 20.0);
    let copy_or_move = DROPEFFECT_COPY | 2;
    assert_eq!(
        drop_effect(true, copy_or_move, REGION, inside),
        DROPEFFECT_COPY
    );
    // A source that allows only a move or a link.
    assert_eq!(drop_effect(true, 2 | 4, REGION, inside), DROPEFFECT_NONE);
    assert_eq!(
        drop_effect(false, copy_or_move, REGION, inside),
        DROPEFFECT_NONE
    );
    assert_eq!(
        drop_effect(true, copy_or_move, REGION, (90.0, 20.0)),
        DROPEFFECT_NONE
    );
}

#[test]
fn files_report_arrival_moves_and_leaving_once() {
    let at = Some((150.0, 20.0));
    let over = Some(FileDrag::Over { x: 150.0, y: 20.0 });
    assert_eq!(file_step(None, at), over);
    assert_eq!(file_step(at, at), None);
    assert_eq!(file_step(Some((151.0, 20.0)), at), over);
    assert_eq!(file_step(at, None), Some(FileDrag::Left));
    assert_eq!(file_step(None, None), None);
}

#[test]
fn only_paths_on_a_drive_have_a_root() {
    let root = |path: &str| drive_root(&path.encode_utf16().collect::<Vec<_>>());
    let c: Vec<u16> = "C:\\\0".encode_utf16().collect();
    assert_eq!(root("C:\\Users\\a.txt").map(Vec::from), Some(c));
    assert_eq!(root("\\\\server\\share\\a.txt"), None);
    assert_eq!(root("\\\\?\\C:\\a.txt"), None);
    assert_eq!(root("C:a.txt"), None);
    assert_eq!(root("a.txt"), None);
    assert_eq!(root(""), None);
}

#[test]
fn a_drag_out_takes_the_press_and_no_up_follows() {
    let mut tracker = Tracker::default();
    let (x, y) = (150.0, 20.0);
    run(&mut tracker, &[Input::Down { x, y }]);
    assert!(tracker.is_down());
    tracker.lift();
    assert!(!tracker.is_down());
    assert_eq!(run(&mut tracker, &[Input::Up { x, y }]), []);
    // The island still hears that the pointer left it.
    assert_eq!(run(&mut tracker, &[Input::Leave]), [PointerEvent::Left]);
}
