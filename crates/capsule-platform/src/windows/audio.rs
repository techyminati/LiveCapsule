// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Volume and the current output device. Core Audio callbacks only wake one
//! worker thread, which re-reads the state and owns every registration.

use super::battery;
use crate::battery::Outputs;
use capsule_core::{AudioOutput, OutputKind, PlatformEvent, Volume};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::Arc;
use std::thread;
use windows::core::{implement, Result, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_DeviceInterface_FriendlyName, PKEY_Device_ContainerId, PKEY_Device_DeviceDesc,
    PKEY_Device_EnumeratorName, PKEY_Device_FriendlyName,
};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eConsole, eRender, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, PKEY_AudioEndpoint_FormFactor,
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

pub fn spawn(events: Sender<PlatformEvent>) {
    let fallback = events.clone();
    let worker = thread::Builder::new()
        .name("capsule-audio".into())
        .spawn(move || {
            if let Err(error) = run(&events) {
                log::warn!("cannot watch the audio output: {error}");
                let _ = events.send(PlatformEvent::Output(None));
                let _ = events.send(PlatformEvent::Volume(None));
            }
        });
    if let Err(error) = worker {
        log::warn!("cannot watch the audio output: {error}");
        let _ = fallback.send(PlatformEvent::Output(None));
        let _ = fallback.send(PlatformEvent::Volume(None));
    }
}

/// What callbacks share with the worker. The channel holds one wake, so a burst
/// of notifications collapses and none is lost while the worker is reading.
#[derive(Clone)]
struct Wake {
    sender: SyncSender<()>,
    /// The default device or its description may have changed.
    rebind: Arc<AtomicBool>,
}

impl Wake {
    fn volume(&self) {
        // Full means a wake is already pending.
        let _ = self.sender.try_send(());
    }

    fn device(&self) {
        self.rebind.store(true, Ordering::SeqCst);
        self.volume();
    }
}

#[implement(IMMNotificationClient)]
struct DeviceWatcher(Wake);

impl IMMNotificationClient_Impl for DeviceWatcher_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.0.device();
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eConsole {
            self.0.device();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, key: &PROPERTYKEY) -> Result<()> {
        // Some drivers rewrite unrelated properties continually.
        let shown = [
            PKEY_Device_DeviceDesc,
            PKEY_DeviceInterface_FriendlyName,
            PKEY_Device_FriendlyName,
            PKEY_AudioEndpoint_FormFactor,
        ];
        if shown.contains(key) {
            self.0.device();
        }
        Ok(())
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeWatcher(Wake);

impl IAudioEndpointVolumeCallback_Impl for VolumeWatcher_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        self.0.volume();
        Ok(())
    }
}

/// The enumerator with its notification registration, removed on drop.
struct Devices {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl Devices {
    fn new(wake: &Wake) -> Result<Self> {
        // SAFETY: COM is initialized on this thread, and the class implements
        // the requested interface.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
        let client: IMMNotificationClient = DeviceWatcher(wake.clone()).into();
        // SAFETY: `client` is a live COM object, kept until it is unregistered.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }?;
        Ok(Self { enumerator, client })
    }

    /// The default output, or `None` when there is none.
    fn default_output(&self, wake: &Wake) -> Option<Endpoint> {
        // SAFETY: plain COM call on a live enumerator.
        let device = unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map_err(|error| log::debug!("no default audio output: {error}"))
            .ok()?;
        Endpoint::new(&device, wake)
            .map_err(|error| log::warn!("cannot open the audio output: {error}"))
            .ok()
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: unregisters the client registered in `new`, outside callbacks.
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}

/// One output device with its volume subscription, removed on drop.
struct Endpoint {
    output: AudioOutput,
    /// Groups the device nodes of one physical device, where its battery is.
    container: Option<String>,
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl Endpoint {
    fn new(device: &IMMDevice, wake: &Wake) -> Result<Self> {
        // SAFETY: plain COM calls on a live device.
        let (volume, properties) = unsafe {
            (
                device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)?,
                device.OpenPropertyStore(STGM_READ)?,
            )
        };
        let callback: IAudioEndpointVolumeCallback = VolumeWatcher(wake.clone()).into();
        // SAFETY: `callback` is a live COM object, kept until it is unregistered.
        unsafe { volume.RegisterControlChangeNotify(&callback) }?;
        Ok(Self {
            output: describe(&properties),
            container: Some(text(&properties, &PKEY_Device_ContainerId))
                .filter(|container| !container.is_empty()),
            volume,
            callback,
        })
    }

    fn read(&self) -> Result<Volume> {
        // SAFETY: plain COM calls on a live endpoint volume.
        let (scalar, muted) = unsafe {
            (
                self.volume.GetMasterVolumeLevelScalar()?,
                self.volume.GetMute()?,
            )
        };
        Ok(Volume {
            percent: percent(scalar),
            muted: muted.as_bool(),
        })
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        // Failure only means the device is already gone.
        // SAFETY: unregisters the callback registered in `new`, outside callbacks.
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

fn text(properties: &IPropertyStore, key: &PROPERTYKEY) -> String {
    // SAFETY: `key` points to a valid PROPERTYKEY for the call.
    unsafe { properties.GetValue(key) }
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn describe(properties: &IPropertyStore) -> AudioOutput {
    // SAFETY: the key is a valid constant.
    let form_factor = unsafe { properties.GetValue(&PKEY_AudioEndpoint_FormFactor) }
        .and_then(|value| u32::try_from(&value))
        .ok();
    let bus = text(properties, &PKEY_Device_EnumeratorName);
    let kind = output_kind(form_factor, &bus);
    let name = display_name(
        &text(properties, &PKEY_Device_DeviceDesc),
        &text(properties, &PKEY_DeviceInterface_FriendlyName),
        &text(properties, &PKEY_Device_FriendlyName),
        &bus,
    );
    AudioOutput {
        name,
        kind,
        wireless: is_bluetooth(&bus),
        battery: None,
    }
}

/// Nobody is listening for events any more.
struct Closed;

/// Sends only what differs from the last value sent.
struct Report<'a> {
    events: &'a Sender<PlatformEvent>,
    outputs: Outputs,
    volume: Option<Option<Volume>>,
}

impl Report<'_> {
    fn send(
        &mut self,
        endpoint: Option<&Endpoint>,
        volume: Option<Volume>,
    ) -> std::result::Result<(), Closed> {
        let output = endpoint.map(|endpoint| endpoint.output.clone());
        let container = endpoint.and_then(|endpoint| endpoint.container.clone());
        if !self.outputs.report(output, container) {
            return Err(Closed);
        }
        if self.volume != Some(volume) {
            self.events
                .send(PlatformEvent::Volume(volume))
                .map_err(|_| Closed)?;
            self.volume = Some(volume);
        }
        Ok(())
    }
}

fn run(events: &Sender<PlatformEvent>) -> Result<()> {
    // SAFETY: first COM call on a thread this module owns; it is never
    // uninitialized because the thread lives as long as the process needs it.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
    let (sender, inbox) = mpsc::sync_channel(1);
    let wake = Wake {
        sender,
        rebind: Arc::new(AtomicBool::new(false)),
    };
    let devices = Devices::new(&wake)?;
    follow(&devices, &wake, &inbox, events);
    Ok(())
}

fn follow(devices: &Devices, wake: &Wake, inbox: &Receiver<()>, events: &Sender<PlatformEvent>) {
    let mut report = Report {
        events,
        outputs: Outputs::new(events.clone(), battery::read),
        volume: None,
    };
    let mut endpoint = devices.default_output(wake);
    loop {
        let mut volume = endpoint.as_ref().map(Endpoint::read);
        // A restarted audio service invalidates the object without a new default.
        if matches!(volume, Some(Err(_))) {
            endpoint = devices.default_output(wake);
            volume = endpoint.as_ref().map(Endpoint::read);
        }
        let volume = volume.and_then(|read| {
            read.map_err(|error| log::debug!("cannot read the volume: {error}"))
                .ok()
        });
        if report.send(endpoint.as_ref(), volume).is_err() || inbox.recv().is_err() {
            return;
        }
        if wake.rebind.swap(false, Ordering::SeqCst) {
            // The old subscription goes before the new one is made.
            drop(endpoint.take());
            endpoint = devices.default_output(wake);
        }
    }
}

// Everything below is free of Windows types.

/// `EndpointFormFactor` values.
const SPEAKERS: u32 = 1;
const HEADPHONES: u32 = 3;
const HEADSET: u32 = 5;

fn percent(scalar: f32) -> u8 {
    (scalar * 100.0).round().clamp(0.0, 100.0) as u8
}

fn is_bluetooth(bus: &str) -> bool {
    // BTHENUM, BTHHFENUM, and BTHLEDEVICE.
    bus.get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("BTH"))
}

fn output_kind(form_factor: Option<u32>, bus: &str) -> OutputKind {
    let built_in = ["HDAUDIO", "INTELAUDIO", "SOUNDWIRE", "ACPI"]
        .iter()
        .any(|name| bus.eq_ignore_ascii_case(name));
    match form_factor {
        Some(HEADPHONES | HEADSET) => OutputKind::Headphones,
        Some(SPEAKERS) if built_in => OutputKind::BuiltIn,
        _ => OutputKind::Other,
    }
}

/// Removes what Windows adds around a product name.
fn clean(name: &str) -> &str {
    let mut name = name.trim();
    // A second device of the same model is listed as "2- Name".
    if let Some((number, rest)) = name.split_once("- ") {
        if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
            name = rest.trim_start();
        }
    }
    // Bluetooth audio profiles.
    for suffix in [" Hands-Free AG Audio", " Hands-Free", " Stereo"] {
        if let Some(stem) = name.strip_suffix(suffix) {
            return stem.trim_end();
        }
    }
    name
}

/// Picks the name a person would recognize. `description` is the endpoint's own
/// label ("Speakers", or a monitor's model), `interface` the adapter's name, and
/// `friendly` both combined.
fn display_name(description: &str, interface: &str, friendly: &str, bus: &str) -> String {
    let description = clean(description);
    let interface = clean(interface);
    // For Bluetooth and USB the adapter is the product itself; elsewhere it is
    // a sound chip or graphics card.
    let product = (is_bluetooth(bus) || bus.eq_ignore_ascii_case("USB"))
        && !interface.is_empty()
        && !["USB Audio", "USB PnP Sound", "Generic USB"]
            .iter()
            .any(|generic| interface.contains(generic));
    let choices = if product {
        [interface, description, friendly.trim()]
    } else {
        [description, friendly.trim(), interface]
    };
    choices
        .into_iter()
        .find(|name| !name.is_empty())
        .unwrap_or("Audio output")
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_rounds_and_clamps() {
        assert_eq!(percent(0.0), 0);
        assert_eq!(percent(0.499_999), 50);
        assert_eq!(percent(1.5), 100);
        assert_eq!(percent(-1.0), 0);
        assert_eq!(percent(f32::NAN), 0);
    }

    #[test]
    fn classifies_outputs() {
        assert_eq!(output_kind(Some(1), "HDAUDIO"), OutputKind::BuiltIn);
        assert_eq!(output_kind(Some(1), "IntelAudio"), OutputKind::BuiltIn);
        assert_eq!(output_kind(Some(1), "USB"), OutputKind::Other);
        assert_eq!(output_kind(Some(3), "HDAUDIO"), OutputKind::Headphones);
        assert_eq!(output_kind(Some(5), "BTHHFENUM"), OutputKind::Headphones);
        assert_eq!(output_kind(Some(9), "HDAUDIO"), OutputKind::Other);
        assert_eq!(output_kind(None, ""), OutputKind::Other);
    }

    #[test]
    fn spots_bluetooth() {
        for bus in ["BTHENUM", "BTHHFENUM", "BTHLEDEVICE", "bthenum"] {
            assert!(is_bluetooth(bus), "{bus}");
        }
        for bus in ["", "BT", "USB", "HDAUDIO", "é.é"] {
            assert!(!is_bluetooth(bus), "{bus}");
        }
    }

    #[test]
    fn prefers_product_names() {
        for (description, interface, bus, name) in [
            ("Headphones", "AirPods Pro Stereo", "BTHENUM", "AirPods Pro"),
            (
                "Headset",
                "WH-1000XM4 Hands-Free AG Audio",
                "BTHHFENUM",
                "WH-1000XM4",
            ),
            ("Speakers", "2- Jabra Link 380", "USB", "Jabra Link 380"),
            ("Speakers", "USB Audio Device", "USB", "Speakers"),
            ("Speakers", "Realtek(R) Audio", "HDAUDIO", "Speakers"),
            (
                "DELL U2720Q",
                "NVIDIA High Definition Audio",
                "HDAUDIO",
                "DELL U2720Q",
            ),
        ] {
            assert_eq!(display_name(description, interface, "", bus), name);
        }
    }

    #[test]
    fn missing_names_fall_back() {
        assert_eq!(display_name("", "", "Line (Box)", "USB"), "Line (Box)");
        assert_eq!(display_name("", "Box", "", "HDAUDIO"), "Box");
        assert_eq!(display_name(" ", "", "", ""), "Audio output");
    }
}
