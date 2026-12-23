// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Whether an app is using the microphone or the camera.
//!
//! Only HAL properties are read, so nothing is opened and macOS asks for no
//! permission.

use super::audio::{
    address, code, get, has, list, notify_on_hal_thread, Address, AudioObjectAddPropertyListener,
    AudioObjectRemovePropertyListener, Listener, Watches, GLOBAL, INPUT, SYSTEM,
};
use capsule_core::{PlatformEvent, Privacy};
use std::collections::HashSet;
use std::ffi::c_void;
use std::ptr;
use std::sync::mpsc::{channel, Sender};

const MAIN: u32 = 0;
const DEVICES: Address = address(code(b"dev#"), GLOBAL, MAIN);
const STREAMS: u32 = code(b"stm#");
const RUNNING_SOMEWHERE: u32 = code(b"gone");
/// Both exist from macOS 14.
const PROCESSES: Address = address(code(b"prs#"), GLOBAL, MAIN);
const PROCESS_RUNNING: Address = address(code(b"pir?"), GLOBAL, MAIN);
const PROCESS_RUNNING_INPUT: Address = address(code(b"piri"), GLOBAL, MAIN);

#[link(name = "CoreMediaIO", kind = "framework")]
extern "C" {
    fn CMIOObjectGetPropertyDataSize(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> i32;
    fn CMIOObjectGetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: u32,
        used: *mut u32,
        data: *mut c_void,
    ) -> i32;
    fn CMIOObjectAddPropertyListener(
        object: u32,
        address: *const Address,
        listener: Listener,
        client: *mut c_void,
    ) -> i32;
    fn CMIOObjectRemovePropertyListener(
        object: u32,
        address: *const Address,
        listener: Listener,
        client: *mut c_void,
    ) -> i32;
}

pub fn spawn(events: Sender<PlatformEvent>) {
    std::thread::spawn(move || {
        notify_on_hal_thread();
        let (sender, wakes) = channel();
        let mut audio = Watches::new(
            AudioObjectAddPropertyListener,
            AudioObjectRemovePropertyListener,
            sender.clone(),
        );
        let mut video = Watches::new(
            CMIOObjectAddPropertyListener,
            CMIOObjectRemovePropertyListener,
            sender,
        );
        // Device lists are watched before they are first read, so that an
        // arrival in between is not missed.
        audio.set(HashSet::from([(SYSTEM, DEVICES), (SYSTEM, PROCESSES)]));
        video.set(HashSet::from([(SYSTEM, DEVICES)]));
        let mut last = None;
        loop {
            let privacy = Privacy {
                microphone: microphone(&mut audio),
                camera: camera(&mut video),
            };
            if last != Some(privacy) {
                if events.send(PlatformEvent::Privacy(privacy)).is_err() {
                    break;
                }
                last = Some(privacy);
            }
            if wakes.recv().is_err() {
                break;
            }
            while wakes.try_recv().is_ok() {}
        }
        audio.set(HashSet::new());
        video.set(HashSet::new());
    });
}

/// Listens first and reads second, so that no change slips between the two.
/// The same holds in `camera`.
fn microphone(watches: &mut Watches) -> bool {
    let inputs: Vec<u32> = list(SYSTEM, DEVICES)
        .into_iter()
        .filter(|&device| has_streams(device, INPUT))
        .collect();
    let processes = has(SYSTEM, PROCESSES).then(|| list(SYSTEM, PROCESSES));

    let running = address(RUNNING_SOMEWHERE, INPUT, MAIN);
    let mut wanted = HashSet::from([(SYSTEM, DEVICES)]);
    wanted.extend(inputs.iter().map(|&device| (device, running)));
    if let Some(processes) = &processes {
        wanted.insert((SYSTEM, PROCESSES));
        for &process in processes {
            wanted.insert((process, PROCESS_RUNNING));
            wanted.insert((process, PROCESS_RUNNING_INPUT));
        }
    }
    watches.set(wanted);

    let on = |object, target| get::<u32>(object, target).is_some_and(|v| v != 0);
    match processes {
        Some(processes) => processes
            .into_iter()
            .any(|process| on(process, PROCESS_RUNNING_INPUT)),
        // A device that also plays reports running for playback alone, whatever
        // the scope, so only pure inputs can be trusted here.
        None => inputs
            .into_iter()
            .filter(|&device| !has_streams(device, code(b"outp")))
            .any(|device| on(device, running)),
    }
}

fn has_streams(device: u32, scope: u32) -> bool {
    !list(device, address(STREAMS, scope, MAIN)).is_empty()
}

fn camera(watches: &mut Watches) -> bool {
    let running = address(RUNNING_SOMEWHERE, GLOBAL, MAIN);
    let mut wanted = HashSet::from([(SYSTEM, DEVICES)]);
    let cameras = cameras();
    wanted.extend(cameras.iter().map(|&device| (device, running)));
    watches.set(wanted);
    cameras.into_iter().any(is_running)
}

fn cameras() -> Vec<u32> {
    let mut size = 0;
    // SAFETY: `size` receives one u32.
    let status =
        unsafe { CMIOObjectGetPropertyDataSize(SYSTEM, &DEVICES, 0, ptr::null(), &mut size) };
    if status != 0 {
        return Vec::new();
    }
    let mut ids = vec![0u32; size as usize / size_of::<u32>()];
    let mut used = 0;
    // SAFETY: `ids` holds the number of bytes passed, and `used` one u32.
    let status = unsafe {
        CMIOObjectGetPropertyData(
            SYSTEM,
            &DEVICES,
            0,
            ptr::null(),
            size_of_val(ids.as_slice()) as u32,
            &mut used,
            ids.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    ids.truncate(used as usize / size_of::<u32>());
    ids
}

fn is_running(camera: u32) -> bool {
    let target = address(RUNNING_SOMEWHERE, GLOBAL, MAIN);
    let mut value = 0u32;
    let mut used = 0;
    // SAFETY: the property is one u32, and both outputs hold one.
    let status = unsafe {
        CMIOObjectGetPropertyData(
            camera,
            &target,
            0,
            ptr::null(),
            size_of_val(&value) as u32,
            &mut used,
            (&raw mut value).cast(),
        )
    };
    status == 0 && value != 0
}
