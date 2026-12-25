// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The arithmetic of the Windows backend, free of Win32 so that it can be
//! tested on any machine (see `tests/windows_logic.rs`).

use capsule_core::{FileDrag, PointerEvent, Rect, WINDOW_HEIGHT, WINDOW_WIDTH};
use std::time::Duration;

/// Physical size of the window at `scale` physical pixels per logical pixel.
pub fn window_size(scale: f32) -> (i32, i32) {
    (
        (WINDOW_WIDTH * scale).round() as i32,
        (WINDOW_HEIGHT * scale).round() as i32,
    )
}

/// Left edge that centers a window of `width` on a monitor spanning
/// `left..right`. Virtual screen coordinates may be negative.
pub fn centered_left(left: i32, right: i32, width: i32) -> i32 {
    left + (right - left - width) / 2
}

/// The signed x and y packed into a mouse message's `lParam`.
pub fn point_from_lparam(lparam: isize) -> (i32, i32) {
    let x = lparam as u16 as i16;
    let y = (lparam >> 16) as u16 as i16;
    (i32::from(x), i32::from(y))
}

/// Physical client pixels to logical pixels.
pub fn to_logical((x, y): (i32, i32), scale: f32) -> (f32, f32) {
    (x as f32 / scale, y as f32 / scale)
}

/// Swaps red and blue in place: the canvas is RGBA, a DIB section is BGRA.
pub fn swap_red_blue(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

/// Alpha of the pixel at `(x, y)`, zero outside the image.
pub fn alpha_at(pixels: &[u8], (width, height): (i32, i32), (x, y): (i32, i32)) -> u8 {
    if x < 0 || y < 0 || x >= width || y >= height {
        return 0;
    }
    let offset = (y as usize * width as usize + x as usize) * 4 + 3;
    pixels.get(offset).copied().unwrap_or(0)
}

/// Whether the window must turn itself transparent to input. Windows already
/// passes clicks through pixels with zero alpha, so only visible pixels
/// outside the hit region, such as the soft shadow, need help.
pub fn wants_pass_through(region: Rect, (x, y): (f32, f32), alpha: u8) -> bool {
    alpha > 0 && !region.contains(x, y)
}

// Drop effects, repeated here like the window styles below.
pub const DROPEFFECT_NONE: u32 = 0;
pub const DROPEFFECT_COPY: u32 = 1;

/// The answer to files at `(x, y)`. `offered` means the data is nothing but
/// local files from someone else; `allowed` is what their source permits. Only
/// ever a copy: a source that allows nothing but a move is refused.
pub fn drop_effect(offered: bool, allowed: u32, region: Rect, (x, y): (f32, f32)) -> u32 {
    if offered && allowed & DROPEFFECT_COPY != 0 && region.contains(x, y) {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_NONE
    }
}

/// What to tell the island when accepted files were last reported at `last` and
/// are now at `now`, `None` meaning not over it.
pub fn file_step(last: Option<(f32, f32)>, now: Option<(f32, f32)>) -> Option<FileDrag> {
    match now {
        // The drag loop also asks while the pointer rests.
        Some((x, y)) => (last != now).then_some(FileDrag::Over { x, y }),
        None => last.map(|_| FileDrag::Left),
    }
}

/// The root, such as `C:\` with its terminator, of a UTF-16 path that names a
/// drive. Network shares and device paths have none.
pub fn drive_root(path: &[u16]) -> Option<[u16; 4]> {
    let &[letter, colon, slash, ..] = path else {
        return None;
    };
    let lettered = u8::try_from(letter).is_ok_and(|l| l.is_ascii_alphabetic());
    (lettered && colon == u16::from(b':') && slash == u16::from(b'\\'))
        .then_some([letter, colon, slash, 0])
}

/// A wait in `SetWaitableTimer` units: negative (relative) 100 ns ticks.
pub fn timer_due(wait: Duration) -> i64 {
    let ticks = i64::try_from(wait.as_nanos() / 100).unwrap_or(i64::MAX);
    -ticks.max(1)
}

/// A rectangle in virtual screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Edges {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Edges {
    fn covers(&self, other: Edges) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }
}

// Window styles, repeated here because this file is free of Win32.
pub const WS_CAPTION: u32 = 0x00C0_0000;
pub const WS_THICKFRAME: u32 = 0x0004_0000;

/// The desktop, the taskbars, the task switchers, and the Start, Search, and
/// lock screen hosts. Several of them span a whole monitor.
const SHELL_CLASSES: [&str; 10] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "TaskSwitcherWnd",
    "TaskSwitcherOverlayWnd",
];

/// What is known about a window that may be fullscreen.
#[derive(Debug, Clone, Default)]
pub struct Candidate {
    pub class: String,
    pub own_process: bool,
    pub visible: bool,
    /// Hidden by the compositor, for example on another virtual desktop.
    pub cloaked: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub style: u32,
    /// The visible frame.
    pub bounds: Edges,
    /// Most of the window is on the island's monitor.
    pub on_monitor: bool,
    /// The shell reports exclusive Direct3D fullscreen.
    pub exclusive: bool,
}

/// What one window says about the island's monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// It is fullscreen there.
    Covers,
    /// It is in use there and is not fullscreen.
    Uncovered,
    /// Nothing: it is part of the shell, ours, unseen, or on another monitor.
    Elsewhere,
}

pub fn judge(window: &Candidate, monitor: Edges) -> Verdict {
    if window.own_process
        || !window.visible
        || window.cloaked
        || window.minimized
        || SHELL_CLASSES.contains(&window.class.as_str())
    {
        return Verdict::Elsewhere;
    }
    // A maximized window overhangs the monitor, and covers all of it when the
    // taskbar hides itself. Fullscreen apps drop the frame instead.
    let framed =
        window.style & WS_CAPTION == WS_CAPTION || window.style & WS_THICKFRAME == WS_THICKFRAME;
    let covers = window.bounds.covers(monitor) && !(window.maximized && framed);
    if covers || (window.exclusive && window.on_monitor) {
        Verdict::Covers
    } else if window.on_monitor {
        Verdict::Uncovered
    } else {
        Verdict::Elsewhere
    }
}

/// The window that is fullscreen on the island's monitor, if any. A foreground
/// window that says nothing about this monitor leaves the previous one in
/// place for as long as it still covers, so that a video keeps the island away
/// while someone works on a second monitor.
pub fn covering_window<W: Copy>(
    foreground: Option<(W, Verdict)>,
    previous: Option<W>,
    recheck: impl FnOnce(W) -> Verdict,
) -> Option<W> {
    match foreground {
        Some((window, Verdict::Covers)) => Some(window),
        Some((_, Verdict::Uncovered)) => None,
        _ => previous.filter(|&window| recheck(window) == Verdict::Covers),
    }
}

/// What the window procedure saw, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    Move { x: f32, y: f32 },
    Leave,
    Down { x: f32, y: f32 },
    Up { x: f32, y: f32 },
    CaptureLost,
}

/// Turns raw mouse input into the events the island contract promises.
#[derive(Debug, Default)]
pub struct Tracker {
    hovering: bool,
    /// Last position of a press that has not been released.
    drag: Option<(f32, f32)>,
}

impl Tracker {
    /// Whether a press has not been released.
    pub fn is_down(&self) -> bool {
        self.drag.is_some()
    }

    /// Ends the press without an `Up`, because a drag of files took it over.
    /// A pointer that was on the island still has to leave it.
    pub fn lift(&mut self) {
        self.drag = None;
    }

    pub fn handle(&mut self, input: Input, region: Rect, emit: &mut dyn FnMut(PointerEvent)) {
        match input {
            Input::Move { x, y } => {
                if self.drag.is_some() {
                    self.drag = Some((x, y));
                    emit(PointerEvent::Moved { x, y });
                } else if region.contains(x, y) {
                    self.hovering = true;
                    emit(PointerEvent::Moved { x, y });
                } else {
                    self.leave(emit);
                }
            }
            Input::Leave => {
                if self.drag.is_none() {
                    self.leave(emit);
                }
            }
            Input::Down { x, y } => {
                self.drag = Some((x, y));
                self.hovering = true;
                emit(PointerEvent::Down { x, y });
            }
            Input::Up { x, y } => {
                if self.drag.take().is_some() {
                    emit(PointerEvent::Up { x, y });
                    if !region.contains(x, y) {
                        self.leave(emit);
                    }
                }
            }
            Input::CaptureLost => {
                if let Some((x, y)) = self.drag.take() {
                    emit(PointerEvent::Up { x, y });
                    self.leave(emit);
                }
            }
        }
    }

    /// The region can shrink away from a pointer that is not moving, which
    /// produces no mouse message.
    pub fn resync(&mut self, (x, y): (f32, f32), region: Rect, emit: &mut dyn FnMut(PointerEvent)) {
        if self.drag.is_none() && !region.contains(x, y) {
            self.leave(emit);
        }
    }

    fn leave(&mut self, emit: &mut dyn FnMut(PointerEvent)) {
        if std::mem::take(&mut self.hovering) {
            emit(PointerEvent::Left);
        }
    }
}
