// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The arithmetic of the Windows backend, free of Win32 so that it can be
//! tested on any machine (see `tests/windows_logic.rs`).

use capsule_core::{PointerEvent, Rect, WINDOW_HEIGHT, WINDOW_WIDTH};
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

/// A wait in `SetWaitableTimer` units: negative (relative) 100 ns ticks.
pub fn timer_due(wait: Duration) -> i64 {
    let ticks = i64::try_from(wait.as_nanos() / 100).unwrap_or(i64::MAX);
    -ticks.max(1)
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
