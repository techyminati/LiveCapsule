// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Volume and the current output device, from the CoreAudio HAL.

use crate::battery::{Outputs, Target};
use crate::macos_profiler;
use capsule_core::{AudioOutput, OutputKind, PlatformEvent, Volume};
use objc2_foundation::NSString;
use std::collections::HashSet;
use std::ffi::c_void;
use std::process::{Command, Stdio};
use std::ptr;
use std::sync::mpsc::{channel, Sender};

pub(super) const SYSTEM: u32 = 1;
pub(super) const GLOBAL: u32 = code(b"glob");
pub(super) const INPUT: u32 = code(b"inpt");
const OUTPUT: u32 = code(b"outp");
const MAIN: u32 = 0;

const DEFAULT_OUTPUT: u32 = code(b"dOut");
const RUN_LOOP: u32 = code(b"rnlp");
const NAME: u32 = code(b"lnam");
const UID: u32 = code(b"uid ");
const TRANSPORT: u32 = code(b"tran");
const DATA_SOURCE: u32 = code(b"ssrc");
const VIRTUAL_VOLUME: u32 = code(b"vmvc");
const VOLUME: u32 = code(b"volm");
const MUTE: u32 = code(b"mute");

const BUILT_IN: u32 = code(b"bltn");
const BLUETOOTH: u32 = code(b"blue");
const BLUETOOTH_LE: u32 = code(b"blea");
const AIRPLAY: u32 = code(b"airp");
const INTERNAL_SPEAKER: u32 = code(b"ispk");
const HEADPHONES: u32 = code(b"hdpn");

pub(super) const fn code(name: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*name)
}

/// `AudioObjectPropertyAddress`, which CoreMediaIO lays out the same way.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Address {
    pub selector: u32,
    pub scope: u32,
    pub element: u32,
}

pub(super) const fn address(selector: u32, scope: u32, element: u32) -> Address {
    Address {
        selector,
        scope,
        element,
    }
}

pub(super) type Listener = unsafe extern "C" fn(u32, u32, *const Address, *mut c_void) -> i32;
/// The shape of both HALs' functions that add and remove a listener.
pub(super) type Register = unsafe extern "C" fn(u32, *const Address, Listener, *mut c_void) -> i32;

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectHasProperty(object: u32, address: *const Address) -> u8;
    fn AudioObjectGetPropertyDataSize(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
    fn AudioObjectIsPropertySettable(
        object: u32,
        address: *const Address,
        settable: *mut u8,
    ) -> i32;
    fn AudioObjectSetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: u32,
        data: *const c_void,
    ) -> i32;
    pub(super) fn AudioObjectAddPropertyListener(
        object: u32,
        address: *const Address,
        listener: Listener,
        client: *mut c_void,
    ) -> i32;
    pub(super) fn AudioObjectRemovePropertyListener(
        object: u32,
        address: *const Address,
        listener: Listener,
        client: *mut c_void,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(object: *const c_void);
}

/// Runs on a HAL thread, so it only wakes the worker.
unsafe extern "C" fn wake(_: u32, _: u32, _: *const Address, client: *mut c_void) -> i32 {
    // SAFETY: `client` is the sender leaked by `Watches::new`.
    if let Some(sender) = unsafe { client.cast::<Sender<()>>().as_ref() } {
        let _ = sender.send(());
    }
    0
}

/// The listeners one worker has registered with a HAL.
pub(super) struct Watches {
    add: Register,
    remove: Register,
    client: *mut c_void,
    active: HashSet<(u32, Address)>,
}

impl Watches {
    pub(super) fn new(add: Register, remove: Register, sender: Sender<()>) -> Self {
        Self {
            add,
            remove,
            // Leaked because a callback may still be running after removal.
            client: Box::into_raw(Box::new(sender)).cast(),
            active: HashSet::new(),
        }
    }

    /// Listens to exactly `wanted`.
    pub(super) fn set(&mut self, wanted: HashSet<(u32, Address)>) {
        let (add, remove, client) = (self.add, self.remove, self.client);
        self.active.retain(|key| {
            let keep = wanted.contains(key);
            if !keep {
                // SAFETY: the same arguments that added it. It fails harmlessly
                // when the object is already gone.
                unsafe { remove(key.0, &key.1, wake, client) };
            }
            keep
        });
        for key in wanted {
            // SAFETY: `client` lives for the rest of the process.
            if !self.active.contains(&key) && unsafe { add(key.0, &key.1, wake, client) } == 0 {
                self.active.insert(key);
            }
        }
    }
}

/// Without this, the HAL may wait for a run loop that this process never turns.
pub(super) fn notify_on_hal_thread() {
    let run_loop: *const c_void = ptr::null();
    let target = address(RUN_LOOP, GLOBAL, MAIN);
    // SAFETY: the property takes one CFRunLoopRef, and null is documented.
    let status = unsafe {
        AudioObjectSetPropertyData(
            SYSTEM,
            &target,
            0,
            ptr::null(),
            size_of_val(&run_loop) as u32,
            (&raw const run_loop).cast(),
        )
    };
    if status != 0 {
        log::debug!("CoreAudio kept its notification run loop: {status}");
    }
}

pub(super) fn has(object: u32, target: Address) -> bool {
    // SAFETY: `target` outlives the call.
    unsafe { AudioObjectHasProperty(object, &target) != 0 }
}

/// Property types for which any bytes are a valid value.
pub(super) trait Plain: Copy + Default {}
impl Plain for u32 {}
impl Plain for f32 {}

pub(super) fn get<T: Plain>(object: u32, target: Address) -> Option<T> {
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: `value` holds `size` bytes, and every bit pattern is a `T`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &target,
            0,
            ptr::null(),
            &mut size,
            (&raw mut value).cast(),
        )
    };
    (status == 0 && size as usize == size_of::<T>()).then_some(value)
}

/// False also when the object has no such property.
pub(super) fn settable(object: u32, target: Address) -> bool {
    let mut settable = 0;
    // SAFETY: `settable` receives one Boolean.
    let status = unsafe { AudioObjectIsPropertySettable(object, &target, &mut settable) };
    status == 0 && settable != 0
}

pub(super) fn set<T: Plain>(object: u32, target: Address, value: T) -> bool {
    // SAFETY: `value` holds the number of bytes passed.
    let status = unsafe {
        AudioObjectSetPropertyData(
            object,
            &target,
            0,
            ptr::null(),
            size_of::<T>() as u32,
            (&raw const value).cast(),
        )
    };
    status == 0
}

/// A property holding object IDs.
pub(super) fn list(object: u32, target: Address) -> Vec<u32> {
    let mut size = 0;
    // SAFETY: `size` receives one u32.
    let status =
        unsafe { AudioObjectGetPropertyDataSize(object, &target, 0, ptr::null(), &mut size) };
    if status != 0 {
        return Vec::new();
    }
    let mut ids = vec![0u32; size as usize / size_of::<u32>()];
    size = size_of_val(ids.as_slice()) as u32;
    // SAFETY: `ids` holds `size` bytes, and the HAL writes no more than that.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &target,
            0,
            ptr::null(),
            &mut size,
            ids.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    ids.truncate(size as usize / size_of::<u32>());
    ids
}

/// A property that is a string.
pub(super) fn text(device: u32, selector: u32) -> Option<String> {
    let mut string: *const NSString = ptr::null();
    let mut size = size_of_val(&string) as u32;
    let target = address(selector, GLOBAL, MAIN);
    // SAFETY: the property is one CFStringRef, which is toll-free bridged to
    // NSString. The caller owns it, so it is released after copying.
    unsafe {
        let status = AudioObjectGetPropertyData(
            device,
            &target,
            0,
            ptr::null(),
            &mut size,
            (&raw mut string).cast(),
        );
        if status != 0 {
            return None;
        }
        let text = string.as_ref()?.to_string();
        CFRelease(string.cast());
        Some(text)
    }
}

pub fn spawn(events: Sender<PlatformEvent>) {
    std::thread::spawn(move || {
        notify_on_hal_thread();
        let (sender, wakes) = channel();
        let mut watches = Watches::new(
            AudioObjectAddPropertyListener,
            AudioObjectRemovePropertyListener,
            sender,
        );
        let outputs = Outputs::new(events.clone(), battery);
        let mut last_volume = None;
        // Listen before reading, here and below, so that no change slips
        // between the two.
        let default = address(DEFAULT_OUTPUT, GLOBAL, MAIN);
        watches.set(HashSet::from([(SYSTEM, default)]));
        loop {
            let mut wanted = HashSet::from([(SYSTEM, default)]);
            let device = get::<u32>(SYSTEM, default).filter(|&device| device != 0);
            if let Some(device) = device {
                wanted.extend(
                    [
                        address(VIRTUAL_VOLUME, OUTPUT, MAIN),
                        address(VOLUME, OUTPUT, MAIN),
                        address(VOLUME, OUTPUT, 1),
                        address(VOLUME, OUTPUT, 2),
                        address(MUTE, OUTPUT, MAIN),
                        address(DATA_SOURCE, OUTPUT, MAIN),
                    ]
                    .map(|target| (device, target)),
                );
            }
            watches.set(wanted);

            let output = device.and_then(output);
            // Only Bluetooth devices are listed with a battery.
            let uid = device
                .filter(|&device| bluetooth(transport(device)))
                .and_then(|device| text(device, UID));
            if !outputs.report(output, uid) {
                break;
            }
            let volume = device.and_then(volume);
            if last_volume != Some(volume) {
                if events.send(PlatformEvent::Volume(volume)).is_err() {
                    break;
                }
                last_volume = Some(volume);
            }

            if wakes.recv().is_err() {
                break;
            }
            // One change often raises several notifications.
            while wakes.try_recv().is_ok() {}
        }
        watches.set(HashSet::new());
    });
}

fn transport(device: u32) -> u32 {
    get(device, address(TRANSPORT, GLOBAL, MAIN)).unwrap_or(0)
}

fn bluetooth(transport: u32) -> bool {
    matches!(transport, BLUETOOTH | BLUETOOTH_LE)
}

/// Asks `system_profiler`, as no public framework tells the battery.
fn battery(target: &Target) -> Option<u8> {
    let report = Command::new("/usr/sbin/system_profiler")
        // The time limit, in seconds, keeps a hung Bluetooth daemon from
        // holding up later lookups.
        .args(["-json", "-timeout", "10", "SPBluetoothDataType"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| log::debug!("cannot run system_profiler: {error}"))
        .ok()?;
    macos_profiler::battery(&report.stdout, &target.id, &target.name)
}

fn output(device: u32) -> Option<AudioOutput> {
    let name = text(device, NAME)?;
    let transport = transport(device);
    let source = get(device, address(DATA_SOURCE, OUTPUT, MAIN));
    let (kind, wireless) = classify(transport, source, &name);
    Some(AudioOutput {
        name,
        kind,
        wireless,
        battery: None,
    })
}

fn volume(device: u32) -> Option<Volume> {
    let scalar = |selector, element| get::<f32>(device, address(selector, OUTPUT, element));
    let level = scalar(VIRTUAL_VOLUME, MAIN)
        .or_else(|| scalar(VOLUME, MAIN))
        .or_else(|| Some((scalar(VOLUME, 1)? + scalar(VOLUME, 2)?) / 2.0))?;
    Some(Volume {
        percent: percent(level),
        muted: get::<u32>(device, address(MUTE, OUTPUT, MAIN)).is_some_and(|m| m != 0),
    })
}

fn percent(level: f32) -> u8 {
    (level * 100.0).round().clamp(0.0, 100.0) as u8
}

/// The kind of an output, and whether it is wireless.
fn classify(transport: u32, source: Option<u32>, name: &str) -> (OutputKind, bool) {
    match transport {
        BUILT_IN => {
            let kind = match source {
                Some(INTERNAL_SPEAKER) => OutputKind::BuiltIn,
                Some(HEADPHONES) => OutputKind::Headphones,
                None if worn(name) => OutputKind::Headphones,
                None => OutputKind::BuiltIn,
                Some(_) => OutputKind::Other,
            };
            (kind, false)
        }
        BLUETOOTH | BLUETOOTH_LE => {
            let kind = if worn(name) {
                OutputKind::Headphones
            } else {
                OutputKind::Other
            };
            (kind, true)
        }
        AIRPLAY => (OutputKind::Other, true),
        _ => (OutputKind::Other, false),
    }
}

/// Bluetooth does not say what a device is, so only clear names count.
fn worn(name: &str) -> bool {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    // "Beats Pill" is a speaker.
    !has(&["speaker", "pill"])
        && has(&[
            "airpods",
            "buds",
            "headphone",
            "headset",
            "earphone",
            "beats",
        ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_output_follows_the_data_source() {
        let kind = |source| classify(BUILT_IN, source, "MacBook Air Speakers");
        assert_eq!(kind(Some(INTERNAL_SPEAKER)), (OutputKind::BuiltIn, false));
        assert_eq!(kind(Some(HEADPHONES)), (OutputKind::Headphones, false));
        assert_eq!(kind(None), (OutputKind::BuiltIn, false));
        assert_eq!(
            classify(BUILT_IN, None, "External Headphones"),
            (OutputKind::Headphones, false)
        );
    }

    #[test]
    fn bluetooth_is_headphones_only_by_a_clear_name() {
        for name in ["AirPods Pro", "Galaxy Buds2", "Beats Studio", "BT Headset"] {
            assert_eq!(
                classify(BLUETOOTH, None, name),
                (OutputKind::Headphones, true),
                "{name}"
            );
        }
        for name in ["JBL Flip 6", "Beats Pill", "Headphone Speaker"] {
            assert_eq!(
                classify(BLUETOOTH_LE, None, name),
                (OutputKind::Other, true),
                "{name}"
            );
        }
    }

    #[test]
    fn airplay_is_wireless_and_wired_devices_are_not() {
        assert_eq!(
            classify(AIRPLAY, None, "Living Room"),
            (OutputKind::Other, true)
        );
        assert_eq!(
            classify(code(b"usb "), None, "Dock"),
            (OutputKind::Other, false)
        );
    }

    #[test]
    fn levels_round_to_percent() {
        assert_eq!(percent(0.0), 0);
        assert_eq!(percent(0.4375), 44);
        assert_eq!(percent(1.2), 100);
    }
}
