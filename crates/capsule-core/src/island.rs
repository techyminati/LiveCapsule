// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The contract between a native window and what is drawn inside it.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// The window never resizes. The island is drawn centered inside it.
/// Logical pixels.
pub const WINDOW_WIDTH: f32 = 420.0;
pub const WINDOW_HEIGHT: f32 = 240.0;

/// Logical pixels from the window's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// A camera housing cut into the top center of the display. Logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Notch {
    pub width: f32,
    pub height: f32,
}

/// Premultiplied RGBA8, tightly packed: `pixels.len() == width * height * 4`.
pub struct Canvas<'a> {
    /// Physical pixels.
    pub width: u32,
    pub height: u32,
    /// Physical pixels per logical pixel.
    pub scale: f32,
    pub pixels: &'a mut [u8],
}

/// Coordinates are logical pixels from the window's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerEvent {
    Moved {
        x: f32,
        y: f32,
    },
    /// The pointer left the hit region or the window. Not sent during a drag.
    Left,
    /// Primary button only.
    Down {
        x: f32,
        y: f32,
    },
    Up {
        x: f32,
        y: f32,
    },
}

/// Files that someone drags onto the island, or off it. Coordinates are as in
/// [`PointerEvent`]. No pointer events are sent while files are over the island.
#[derive(Debug, Clone, PartialEq)]
pub enum FileDrag {
    /// Files from another app are over the hit region. Sent when they arrive
    /// and on each move. Never sent for anything that is not a local file, nor
    /// for a drag that the island itself started.
    Over { x: f32, y: f32 },
    /// They left without being dropped.
    Left,
    /// At least one absolute path. The files stay where they are.
    Dropped { x: f32, y: f32, files: Vec<PathBuf> },
    /// The drag that [`Island::take_drag`] asked for is over. `taken` means that
    /// another app accepted the files.
    Ended { taken: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextFrame {
    /// Something is moving: draw again on the next display refresh.
    Now,
    /// Nothing moves until this moment.
    At(Instant),
    /// Nothing moves until a wake or pointer event.
    Idle,
}

/// Which display the island is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Display {
    /// The primary display, or the one with the menu bar.
    #[default]
    Main,
    /// Whichever display the pointer is on.
    Pointer,
}

/// What the window needs to know about the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Placement {
    pub display: Display,
    /// Whether to look for fullscreen apps and call [`Island::set_covered`].
    pub watch_fullscreen: bool,
    /// Whether to be visible on the lock screen too, where the system lets a
    /// window do that.
    pub above_lock_screen: bool,
    /// Whether to light the edges of the screen, where the system lets a window
    /// do that on the lock screen.
    pub edge_light: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Exit,
}

/// What a native window hosts. Every method runs on the window's thread.
///
/// The window calls `next_frame` and `hit_region` again after each `wake`,
/// `pointer`, and `draw`, and draws when `next_frame` says so. It must not
/// draw or wake the CPU while the answer is `Idle`.
pub trait Island {
    /// Called after someone used the [`Waker`].
    fn wake(&mut self, now: Instant) -> Flow;
    fn pointer(&mut self, event: PointerEvent, now: Instant);
    fn files(&mut self, _event: FileDrag, _now: Instant) {}
    /// Asked after each `pointer` call with [`PointerEvent::Moved`] while the
    /// button is down. For `Some`, never empty, the window starts a drag of the
    /// system's own that offers copies of these files, never to move them. The
    /// press is over then: no `Up` follows, but [`FileDrag::Ended`] always does.
    fn take_drag(&mut self) -> Option<Vec<PathBuf>> {
        None
    }
    /// Tells the island about the display it is on, before the first draw and
    /// after each display change. The window's top edge is the screen's.
    fn set_notch(&mut self, _notch: Option<Notch>, _now: Instant) {}
    /// Asked before the first draw and again after each `wake`. The window moves
    /// at once when the answer changes, but never while the button is down.
    fn placement(&self) -> Placement {
        Placement::default()
    }
    /// Tells the island that a fullscreen app now covers its display, or no
    /// longer does. The island hides itself; the window only reports. Sent on
    /// change, only while [`Placement::watch_fullscreen`] is on.
    fn set_covered(&mut self, _covered: bool, _now: Instant) {}
    /// Overwrites every pixel, transparent ones included.
    fn draw(&mut self, canvas: &mut Canvas<'_>, now: Instant);
    fn next_frame(&self, now: Instant) -> NextFrame;
    /// Clicks outside this rectangle go to whatever is behind the window.
    /// An empty rectangle passes everything through.
    fn hit_region(&self) -> Rect;
}

/// Asks the window to call [`Island::wake`] soon. Works from any thread, and
/// several calls may be merged into one.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Creates the island. The window calls it once, on its own thread, after the
/// native application object exists and before the event loop starts, so tray
/// icons may be created inside it.
pub type BuildIsland = Box<dyn FnOnce(Waker) -> Box<dyn Island>>;
