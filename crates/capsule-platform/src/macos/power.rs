// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Battery state from IOKit's power-source list.

use capsule_core::{PlatformEvent, PowerState};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSObject, NSString};
use std::ffi::c_void;
use std::sync::mpsc::Sender;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(2);

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> *const c_void;
    fn IOPSCopyPowerSourcesList(info: *const c_void) -> *const NSArray<NSObject>;
    fn IOPSGetPowerSourceDescription(
        info: *const c_void,
        source: *const NSObject,
    ) -> *const NSDictionary<NSString, NSObject>;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(object: *const c_void);
}

pub fn spawn(events: Sender<PlatformEvent>) {
    std::thread::spawn(move || {
        let mut last = None;
        loop {
            let power = read();
            if last != Some(power) {
                if events.send(PlatformEvent::Power(power)).is_err() {
                    return;
                }
                last = Some(power);
            }
            if crate::alarm::rang() && events.send(PlatformEvent::Alarm).is_err() {
                return;
            }
            std::thread::sleep(POLL);
        }
    });
}

fn read() -> Option<PowerState> {
    // SAFETY: both Copy functions return an owned object or null, released
    // below. The descriptions are borrowed from `info` and not kept.
    unsafe {
        let info = IOPSCopyPowerSourcesInfo();
        if info.is_null() {
            return None;
        }
        let list = IOPSCopyPowerSourcesList(info);
        let state = list.as_ref().and_then(|sources| {
            sources
                .iter()
                .find_map(|source| parse(IOPSGetPowerSourceDescription(info, &*source).as_ref()?))
        });
        if !list.is_null() {
            CFRelease(list.cast());
        }
        CFRelease(info);
        state
    }
}

fn parse(source: &NSDictionary<NSString, NSObject>) -> Option<PowerState> {
    let get = |key: &str| source.objectForKey(&NSString::from_str(key));
    let text = |key| Some(get(key)?.downcast::<NSString>().ok()?.to_string());
    let number = |key| Some(get(key)?.downcast::<NSNumber>().ok()?.doubleValue());
    if text("Type")? != "InternalBattery" {
        return None;
    }
    let maximum = number("Max Capacity").filter(|m| *m > 0.0)?;
    let percent = number("Current Capacity")? / maximum * 100.0;
    Some(PowerState {
        percent: percent.round().clamp(0.0, 100.0) as u8,
        plugged_in: text("Power Source State")? == "AC Power",
        charging: number("Is Charging").is_some_and(|c| c != 0.0),
    })
}
