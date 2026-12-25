// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The monitor the island is on, and everything that depends on it.

use super::logic::{self, Edges};
use super::surface::Surface;
use super::window::Window;
use ::windows::core::PCWSTR;
use ::windows::Win32::Foundation::POINT;
use ::windows::Win32::Graphics::Gdi::{
    EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint, DEVMODEW, ENUM_CURRENT_SETTINGS,
    HMONITOR, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY,
};
use ::windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use ::windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetSystemMetrics, SM_CMONITORS};
use capsule_core::{Canvas, Display, Island};
use std::time::{Duration, Instant};

pub struct Screen {
    /// The setting this layout was chosen for.
    pub display: Display,
    pub monitor: HMONITOR,
    /// The whole monitor, taskbar included.
    pub area: Edges,
    pub surface: Surface,
    pub position: (i32, i32),
    pub scale: f32,
    /// Duration of one display refresh.
    pub frame: Duration,
}

impl Screen {
    /// With `keep`, stays on the `current` monitor if it still exists.
    pub fn new(display: Display, current: Option<HMONITOR>, keep: bool) -> Result<Self, String> {
        let current = current.filter(|&monitor| monitor_info(monitor).is_some());
        let monitor = match (current, display) {
            (Some(monitor), _) if keep => monitor,
            (_, Display::Main) => primary_monitor(),
            (_, Display::Pointer) => pointer_monitor()
                .or(current)
                .unwrap_or_else(primary_monitor),
        };
        let info = monitor_info(monitor).ok_or("GetMonitorInfoW failed")?;
        let (mut dpi, mut dpi_y) = (96, 96);
        // SAFETY: both pointers refer to locals.
        if let Err(e) =
            unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) }
        {
            log::debug!("assuming 96 DPI: {e}");
        }
        let scale = dpi.max(48) as f32 / 96.0;
        let (width, height) = logic::window_size(scale);
        let area = info.monitorInfo.rcMonitor;
        Ok(Self {
            display,
            monitor,
            area: Edges {
                left: area.left,
                top: area.top,
                right: area.right,
                bottom: area.bottom,
            },
            surface: Surface::new(width, height)?,
            position: (logic::centered_left(area.left, area.right, width), area.top),
            scale,
            frame: Duration::from_secs(1) / refresh_rate(&info),
        })
    }

    /// Whether the island belongs on another monitor than this one. Never while
    /// the button is down or files are being dragged.
    pub fn misplaced(&self, window: &Window, wanted: Display) -> bool {
        if window.shared.holding() {
            return false;
        }
        self.display != wanted
            || (wanted == Display::Pointer
                && pointer_monitor().is_some_and(|monitor| monitor != self.monitor))
    }

    /// Lays out again after a move or a change to the displays.
    pub fn rebuild(&mut self, window: &Window, wanted: Display) {
        let held = window.shared.holding();
        let display = if held { self.display } else { wanted };
        let keep = held || (display == Display::Pointer && self.pointer_inside(window));
        match Self::new(display, Some(self.monitor), keep) {
            Ok(new) => *self = new,
            Err(e) => log::warn!("keeping the old layout: {e}"),
        }
        self.apply(window);
    }

    fn pointer_inside(&self, window: &Window) -> bool {
        cursor().is_some_and(|cursor| {
            let pixel = (cursor.x - self.position.0, cursor.y - self.position.1);
            let (x, y) = logic::to_logical(pixel, self.scale);
            window.shared.region.get().contains(x, y)
        })
    }

    pub fn apply(&self, window: &Window) {
        window.shared.origin.set(self.position);
        window.shared.scale.set(self.scale);
    }

    pub fn draw(&mut self, window: &Window, island: &mut dyn Island, now: Instant) {
        let (width, height) = self.surface.size();
        let scale = self.scale;
        let pixels = self.surface.pixels_mut();
        island.draw(
            &mut Canvas {
                width: width as u32,
                height: height as u32,
                scale,
                pixels,
            },
            now,
        );
        logic::swap_red_blue(self.surface.pixels_mut());
        if let Err(e) = self.surface.present(window.hwnd, self.position) {
            // Expected while the secure desktop is up.
            log::debug!("UpdateLayeredWindow: {e}");
        }
    }
}

/// Whether there is another monitor the pointer could be on.
pub fn has_several_monitors() -> bool {
    // SAFETY: a query of a system value.
    unsafe { GetSystemMetrics(SM_CMONITORS) > 1 }
}

/// The pointer's position, unavailable on the secure desktop.
pub fn cursor() -> Option<POINT> {
    let mut cursor = POINT::default();
    // SAFETY: `cursor` outlives the call.
    unsafe { GetCursorPos(&mut cursor) }.ok()?;
    Some(cursor)
}

fn primary_monitor() -> HMONITOR {
    // SAFETY: takes a point by value. The primary monitor contains the origin.
    unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) }
}

fn pointer_monitor() -> Option<HMONITOR> {
    // SAFETY: takes a point by value.
    cursor().map(|point| unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY) })
}

/// Fails for a monitor that is no longer connected.
fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFOEXW> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let pointer = (&raw mut info).cast::<MONITORINFO>();
    // SAFETY: `cbSize` tells Windows that the extended structure is there.
    unsafe { GetMonitorInfoW(monitor, pointer) }
        .as_bool()
        .then_some(info)
}

fn refresh_rate(info: &MONITORINFOEXW) -> u32 {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: the device name is terminated and both outlive the call.
    let found = unsafe {
        EnumDisplaySettingsW(
            PCWSTR(info.szDevice.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut mode,
        )
    };
    // 0 and 1 mean "hardware default".
    Some(mode.dmDisplayFrequency)
        .filter(|&hz| found.as_bool() && hz > 1)
        .unwrap_or(60)
}
