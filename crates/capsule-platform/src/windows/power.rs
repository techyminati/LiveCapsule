// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::windows_convert::power_state;
use capsule_core::{PlatformEvent, PowerState};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// The call reads cached kernel state, so polling it costs next to nothing and
/// avoids owning a window just to receive power broadcasts.
const INTERVAL: Duration = Duration::from_secs(2);

pub fn spawn(events: Sender<PlatformEvent>) {
    let fallback = events.clone();
    let worker = thread::Builder::new()
        .name("capsule-power".into())
        .spawn(move || {
            let mut sent = None;
            loop {
                let state = read();
                if sent != Some(state) {
                    if events.send(PlatformEvent::Power(state)).is_err() {
                        return;
                    }
                    sent = Some(state);
                }
                if crate::alarm::rang() && events.send(PlatformEvent::Alarm).is_err() {
                    return;
                }
                thread::sleep(INTERVAL);
            }
        });
    if let Err(error) = worker {
        log::warn!("cannot watch the battery: {error}");
        let _ = fallback.send(PlatformEvent::Power(None));
    }
}

fn read() -> Option<PowerState> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a valid, writable SYSTEM_POWER_STATUS for the call.
    if let Err(error) = unsafe { GetSystemPowerStatus(&mut status) } {
        log::debug!("GetSystemPowerStatus failed: {error}");
        return None;
    }
    power_state(
        status.ACLineStatus,
        status.BatteryFlag,
        status.BatteryLifePercent,
    )
}
