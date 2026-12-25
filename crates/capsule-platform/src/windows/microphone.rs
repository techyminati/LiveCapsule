// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The mute of the default capture endpoints: the one calls use and the one
//! everything else does, which may differ. Core Audio callbacks only wake one
//! worker thread, which re-reads the state and owns every registration.

use crate::microphone::{all_muted, Report};
use capsule_core::PlatformEvent;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::Arc;
use std::thread;
use windows::core::{implement, Result, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, EDataFlow, ERole, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};

pub fn spawn(events: Sender<PlatformEvent>, requests: Receiver<bool>) {
    let (sender, inbox) = mpsc::sync_channel(1);
    let wake = Wake {
        sender,
        rebind: Arc::new(AtomicBool::new(false)),
    };
    let (pass, passed) = mpsc::channel();
    let waker = wake.clone();
    // The worker waits on one channel, which the callbacks wake too.
    thread::spawn(move || {
        for mute in requests {
            if pass.send(mute).is_err() {
                break;
            }
            waker.changed();
        }
    });
    let worker = thread::Builder::new()
        .name("capsule-microphone".into())
        .spawn(move || {
            let mut report = Report::new(events);
            if let Err(error) = run(&mut report, &wake, &inbox, &passed) {
                log::warn!("cannot watch the microphone: {error}");
                report.send(None);
            }
        });
    if let Err(error) = worker {
        log::warn!("cannot watch the microphone: {error}");
    }
}

/// What callbacks share with the worker. The channel holds one wake, so a burst
/// of notifications collapses and none is lost while the worker is reading.
#[derive(Clone)]
struct Wake {
    sender: SyncSender<()>,
    /// A default microphone may have changed.
    rebind: Arc<AtomicBool>,
}

impl Wake {
    fn changed(&self) {
        // Full means a wake is already pending.
        let _ = self.sender.try_send(());
    }

    fn device(&self) {
        self.rebind.store(true, Ordering::SeqCst);
        self.changed();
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
        if flow == eCapture && (role == eConsole || role == eCommunications) {
            self.0.device();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct MuteWatcher(Wake);

impl IAudioEndpointVolumeCallback_Impl for MuteWatcher_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        self.0.changed();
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

    /// The default microphones. When both roles name one device it is here
    /// twice, which muting and reading do not mind.
    fn microphones(&self, wake: &Wake) -> Vec<Endpoint> {
        [eCommunications, eConsole]
            .into_iter()
            .filter_map(|role| {
                // SAFETY: plain COM call on a live enumerator.
                let device = unsafe { self.enumerator.GetDefaultAudioEndpoint(eCapture, role) }
                    .map_err(|error| log::debug!("no default microphone: {error}"))
                    .ok()?;
                // SAFETY: plain COM call on a live device. It opens no stream.
                unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
                    .and_then(|volume| Endpoint::new(volume, wake))
                    .map_err(|error| log::warn!("cannot open the microphone: {error}"))
                    .ok()
            })
            .collect()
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

/// One microphone with its mute subscription, removed on drop.
struct Endpoint {
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl Endpoint {
    fn new(volume: IAudioEndpointVolume, wake: &Wake) -> Result<Self> {
        let callback: IAudioEndpointVolumeCallback = MuteWatcher(wake.clone()).into();
        // SAFETY: `callback` is a live COM object, kept until it is unregistered.
        unsafe { volume.RegisterControlChangeNotify(&callback) }?;
        Ok(Self { volume, callback })
    }

    fn muted(&self) -> Result<bool> {
        // SAFETY: plain COM call on a live endpoint volume.
        unsafe { self.volume.GetMute() }.map(|muted| muted.as_bool())
    }

    fn set(&self, mute: bool) {
        // SAFETY: plain COM call; a null event context is allowed.
        if let Err(error) = unsafe { self.volume.SetMute(mute, std::ptr::null()) } {
            log::warn!("cannot change the microphone's mute: {error}");
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        // Failure only means the device is already gone.
        // SAFETY: unregisters the callback registered in `new`, outside callbacks.
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

fn run(
    report: &mut Report,
    wake: &Wake,
    inbox: &Receiver<()>,
    requests: &Receiver<bool>,
) -> Result<()> {
    // SAFETY: first COM call on a thread this module owns; it is never
    // uninitialized because the thread lives as long as the process needs it.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
    let devices = Devices::new(wake)?;
    let mut microphones = devices.microphones(wake);
    loop {
        // Only the latest request matters.
        let request = requests.try_iter().last();
        let rebind = wake.rebind.swap(false, Ordering::SeqCst);
        // A restarted audio service invalidates the objects without a new default.
        let stale = microphones.iter().any(|one| one.muted().is_err());
        // A request reopens too, so that it acts on the current microphones.
        if rebind || stale || request.is_some() {
            // The old subscriptions go before the new ones are made.
            microphones.clear();
            microphones = devices.microphones(wake);
        }
        if let Some(mute) = request {
            for one in &microphones {
                one.set(mute);
            }
        }
        let muted = all_muted(microphones.iter().filter_map(|one| one.muted().ok()));
        if !report.send(muted) || inbox.recv().is_err() {
            return Ok(());
        }
    }
}
