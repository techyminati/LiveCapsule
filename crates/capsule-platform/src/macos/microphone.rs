// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The default input device's mute, or its volume where it has no mute.
//!
//! Only HAL properties are read and written, so nothing is captured and macOS
//! asks for no permission.

use super::audio::{
    address, code, get, has, notify_on_hal_thread, set, settable, text, Address,
    AudioObjectAddPropertyListener, AudioObjectRemovePropertyListener, Watches, GLOBAL, INPUT,
    SYSTEM,
};
use crate::microphone::{silent, volume_writes, Levels, Report};
use capsule_core::PlatformEvent;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;

const MAIN: u32 = 0;
const DEFAULT_INPUT: Address = address(code(b"dIn "), GLOBAL, MAIN);
const MUTE: Address = address(code(b"mute"), INPUT, MAIN);
const VOLUME: u32 = code(b"volm");
const UID: u32 = code(b"uid ");
/// No input has more channels with a volume of their own.
const CHANNELS: u32 = 32;

pub fn spawn(events: Sender<PlatformEvent>, requests: Receiver<bool>) {
    let (wake, wakes) = channel();
    let (pass, passed) = channel();
    let waker = wake.clone();
    // The worker waits on one channel, which the HAL wakes too.
    thread::spawn(move || {
        for mute in requests {
            if pass.send(mute).is_err() || waker.send(()).is_err() {
                break;
            }
        }
    });
    thread::spawn(move || run(Report::new(events), wake, wakes, passed));
}

fn run(mut report: Report, wake: Sender<()>, wakes: Receiver<()>, requests: Receiver<bool>) {
    notify_on_hal_thread();
    let mut watches = Watches::new(
        AudioObjectAddPropertyListener,
        AudioObjectRemovePropertyListener,
        wake,
    );
    // The volumes each device had when last heard, by its lasting identifier.
    let mut heard = HashMap::new();
    // Listen before reading, so that no change slips between the two.
    watches.set(HashSet::from([(SYSTEM, DEFAULT_INPUT)]));
    loop {
        let mut wanted = HashSet::from([(SYSTEM, DEFAULT_INPUT)]);
        if let Some(device) = default_input() {
            wanted.insert((device, MUTE));
            wanted.extend(
                (MAIN..=CHANNELS)
                    .map(volume)
                    .filter(|&target| has(device, target))
                    .map(|target| (device, target)),
            );
        }
        watches.set(wanted);

        // Only the latest request matters. The default is asked for here, as it
        // may have moved since the wake.
        if let Some(mute) = requests.try_iter().last() {
            if let Some(device) = default_input() {
                apply(device, mute, &mut heard);
            }
        }
        let muted = default_input().and_then(|device| read(device, &mut heard));
        if !report.send(muted) || wakes.recv().is_err() {
            break;
        }
        // One change often raises several notifications.
        while wakes.try_recv().is_ok() {}
    }
    watches.set(HashSet::new());
}

fn default_input() -> Option<u32> {
    get::<u32>(SYSTEM, DEFAULT_INPUT).filter(|&device| device != 0)
}

const fn volume(element: u32) -> Address {
    address(VOLUME, INPUT, element)
}

/// The volumes that can be set: the main one, or else each channel's.
fn levels(device: u32) -> Levels {
    let level = |element| {
        let target = volume(element);
        settable(device, target)
            .then(|| get::<f32>(device, target))
            .flatten()
            .map(|level| (element, level))
    };
    match level(MAIN) {
        Some(main) => vec![main],
        None => (1..=CHANNELS).filter_map(level).collect(),
    }
}

/// `None` for a microphone that cannot be muted.
fn read(device: u32, heard: &mut HashMap<String, Levels>) -> Option<bool> {
    if settable(device, MUTE) {
        return get::<u32>(device, MUTE).map(|muted| muted != 0);
    }
    let now = levels(device);
    if now.is_empty() {
        return None;
    }
    let muted = silent(&now);
    if !muted {
        if let Some(uid) = text(device, UID) {
            heard.insert(uid, now);
        }
    }
    Some(muted)
}

fn apply(device: u32, mute: bool, heard: &mut HashMap<String, Levels>) {
    if settable(device, MUTE) {
        if !set(device, MUTE, u32::from(mute)) {
            log::warn!("cannot change the microphone's mute");
        }
        return;
    }
    // Notes the volume that muting is about to replace.
    read(device, heard);
    let earlier = text(device, UID).and_then(|uid| heard.get(&uid).cloned());
    let writes = volume_writes(mute, &levels(device), &earlier.unwrap_or_default());
    for (element, level) in writes {
        if !set(device, volume(element), level) {
            log::warn!("cannot change the microphone's volume");
        }
    }
}
