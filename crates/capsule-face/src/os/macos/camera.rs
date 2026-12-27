// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! AVFoundation capture. Each camera has one thread that owns its session,
//! so that starting, restarting, and stopping never overlap.

use super::{frame, lock};
use crate::camera::{Access, Camera, CameraInfo};
use crate::Frame;
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession,
    AVCaptureDeviceFormat, AVCaptureDeviceInput, AVCaptureDevicePosition, AVCaptureOutput,
    AVCaptureSession, AVCaptureSessionPresetHigh, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaType, AVMediaTypeVideo,
};
use objc2_core_graphics::{CGDisplayIsBuiltin, CGMainDisplayID};
use objc2_core_media::{CMSampleBuffer, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::{
    kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{
    ns_string, NSArray, NSBundle, NSMutableDictionary, NSNumber, NSObject, NSString,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// `kCVPixelFormatType_32BGRA`.
const BGRA: u32 = u32::from_be_bytes(*b"BGRA");

const TICK: Duration = Duration::from_millis(500);
/// Covers the first picture, which takes about a second on some cameras.
const STALLED: Duration = Duration::from_secs(3);
const RESTARTS: u32 = 3;
/// A camera can still be coming back right after a wake.
const DEVICE_WAITS: u32 = 4;
/// Time awake after a sleep before restarting without the wake announcement.
const WAKE_WAIT: Duration = Duration::from_secs(10);

/// Cameras that gave nothing at the format picked for them.
static DISTRUSTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    BuiltIn,
    External,
    Continuity,
    Other,
}

fn kind(device: &AVCaptureDevice) -> Kind {
    // SAFETY: a property read.
    match unsafe { device.deviceType() }.to_string().as_str() {
        "AVCaptureDeviceTypeBuiltInWideAngleCamera" => Kind::BuiltIn,
        "AVCaptureDeviceTypeExternal" | "AVCaptureDeviceTypeExternalUnknown" => Kind::External,
        "AVCaptureDeviceTypeContinuityCamera" => Kind::Continuity,
        _ => Kind::Other,
    }
}

fn video() -> Option<&'static AVMediaType> {
    // SAFETY: a system constant.
    unsafe { AVMediaTypeVideo }
}

fn discover() -> Vec<Retained<AVCaptureDevice>> {
    // By value, since the newer constants are missing before macOS 14 and a
    // reference to them would keep the app from starting there.
    let types = NSArray::from_slice(&[
        ns_string!("AVCaptureDeviceTypeBuiltInWideAngleCamera"),
        ns_string!("AVCaptureDeviceTypeExternal"),
        ns_string!("AVCaptureDeviceTypeExternalUnknown"),
        ns_string!("AVCaptureDeviceTypeContinuityCamera"),
    ]);
    // SAFETY: device type names, a media type, and any position.
    unsafe {
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &types,
            video(),
            AVCaptureDevicePosition::Unspecified,
        )
        .devices()
    }
    .iter()
    .collect()
}

/// Whether the camera can deliver now. The built-in one stays listed while
/// the lid is shut, and an iPhone cannot be used while the Mac is locked:
/// opening it would only wake the phone after the unlock.
fn usable(device: &AVCaptureDevice) -> bool {
    // SAFETY: property reads.
    let there = unsafe { device.isConnected() && !device.isSuspended() };
    there && !(kind(device) == Kind::Continuity && lock::is_locked())
}

/// The camera that sits with the display in use, an iPhone last since it
/// comes and goes.
fn preferred(kinds: &[Kind], on_builtin_display: bool) -> Option<usize> {
    let order = if on_builtin_display {
        [Kind::BuiltIn, Kind::External, Kind::Continuity]
    } else {
        [Kind::External, Kind::BuiltIn, Kind::Continuity]
    };
    order
        .iter()
        .find_map(|wanted| kinds.iter().position(|kind| kind == wanted))
        .or((!kinds.is_empty()).then_some(0))
}

/// The wanted camera if it can deliver now, or else the best that can.
fn resolve(id: Option<&str>) -> Option<Retained<AVCaptureDevice>> {
    let mut devices = discover();
    devices.retain(|device| usable(device));
    let wanted = id.and_then(|id| {
        devices
            .iter()
            // SAFETY: a property read.
            .position(|device| unsafe { device.uniqueID() }.to_string() == id)
    });
    let at = wanted.or_else(|| {
        let kinds: Vec<_> = devices.iter().map(|device| kind(device)).collect();
        preferred(&kinds, CGDisplayIsBuiltin(CGMainDisplayID()))
    })?;
    Some(devices.swap_remove(at))
}

pub fn list() -> Vec<CameraInfo> {
    autoreleasepool(|_| {
        discover()
            .iter()
            .map(|device| {
                // SAFETY: property reads.
                let (id, name) = unsafe { (device.uniqueID(), device.localizedName()) };
                CameraInfo {
                    id: id.to_string(),
                    name: name.to_string(),
                    built_in: kind(device) == Kind::BuiltIn,
                }
            })
            .collect()
    })
}

pub fn access() -> Access {
    let Some(video) = video() else {
        return Access::Denied;
    };
    // SAFETY: reads the permission without asking for it.
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(video) } {
        AVAuthorizationStatus::Authorized => Access::Granted,
        AVAuthorizationStatus::NotDetermined => Access::Unknown,
        _ => Access::Denied,
    }
}

pub fn ask_for_access() -> Access {
    if access() != Access::Unknown {
        return access();
    }
    // macOS ends a process that asks without saying why.
    let key = ns_string!("NSCameraUsageDescription");
    if NSBundle::mainBundle()
        .objectForInfoDictionaryKey(key)
        .is_none()
    {
        log::warn!("camera access can only be asked for from the app bundle");
        return Access::Unknown;
    }
    let (answer, answered) = channel();
    let done = RcBlock::new(move |_: Bool| {
        let _ = answer.send(());
    });
    if let Some(video) = video() {
        // SAFETY: the block only sends on a channel, from any thread.
        unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &done) };
        let _ = answered.recv();
    }
    access()
}

/// A picture, with the sleeps and wakes seen when it was taken.
type Taken = (Arc<Frame>, (u64, u64));

/// What the capture's thread and the camera's holder both see.
#[derive(Default)]
struct Shared {
    latest: Mutex<Option<Taken>>,
    frames: AtomicU64,
}

impl Shared {
    fn latest(&self) -> std::sync::MutexGuard<'_, Option<Taken>> {
        self.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Ivars {
    shared: Arc<Shared>,
}

define_class!(
    // SAFETY: NSObject allows subclassing and this type has no Drop impl.
    #[unsafe(super(NSObject))]
    #[name = "LiveCapsuleFrames"]
    #[ivars = Ivars]
    struct Delegate;

    // SAFETY: NSObjectProtocol has no requirements of its own.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the signature is the protocol's.
    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Delegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn output(
            &self,
            _output: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            autoreleasepool(|_| {
                // SAFETY: the sample is live for the length of this call.
                let Some(buffer) = (unsafe { sample.image_buffer() }) else {
                    return;
                };
                let shared = &self.ivars().shared;
                let moment = lock::sleeps_and_wakes();
                let Some((width, height, rgb)) = convert(&buffer) else {
                    return;
                };
                let id = shared.frames.fetch_add(1, Ordering::SeqCst) + 1;
                let frame = Frame {
                    id,
                    at: Instant::now(),
                    width,
                    height,
                    rgb,
                };
                *shared.latest() = Some((Arc::new(frame), moment));
            });
        }
    }
);

fn convert(buffer: &CVPixelBuffer) -> Option<(u32, u32, Vec<u8>)> {
    if CVPixelBufferGetPixelFormatType(buffer) != BGRA {
        return None;
    }
    let flags = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: unlocked below with the same flags.
    if unsafe { CVPixelBufferLockBaseAddress(buffer, flags) } != 0 {
        return None;
    }
    let base = CVPixelBufferGetBaseAddress(buffer).cast::<u8>();
    let stride = CVPixelBufferGetBytesPerRow(buffer);
    let width = CVPixelBufferGetWidth(buffer);
    let height = CVPixelBufferGetHeight(buffer);
    let picture = (!base.is_null()).then(|| {
        // SAFETY: a locked packed buffer holds `height` rows of `stride`
        // bytes, and nothing writes them while it is locked.
        let bytes = unsafe { std::slice::from_raw_parts(base, stride * height) };
        frame::to_rgb(bytes, width as u32, height as u32, stride)
    });
    // SAFETY: locked above, and the slice is gone.
    unsafe { CVPixelBufferUnlockBaseAddress(buffer, flags) };
    picture.flatten()
}

/// The largest format that streams smoothly, without going past what a frame
/// keeps. `conservative` is for cameras whose first choice gave nothing.
fn best_format(formats: &[(i32, i32, f64)], conservative: bool) -> Option<usize> {
    let (longest, slowest) = if conservative {
        (1280, 24.0)
    } else {
        (1920, 15.0)
    };
    formats
        .iter()
        .enumerate()
        .filter(|(_, &(w, h, fps))| w.max(h) <= longest && fps >= slowest)
        .max_by_key(|(_, &(w, h, _))| i64::from(w) * i64::from(h))
        .map(|(at, _)| at)
}

fn describe(format: &AVCaptureDeviceFormat) -> (i32, i32, f64) {
    // SAFETY: property reads; a video device's format describes video.
    unsafe {
        let size = CMVideoFormatDescriptionGetDimensions(&format.formatDescription());
        let fps = format
            .videoSupportedFrameRateRanges()
            .iter()
            .map(|range| range.maxFrameRate())
            .fold(0.0, f64::max);
        (size.width, size.height, fps)
    }
}

/// One session, used from its camera's thread only.
struct Capture {
    session: Retained<AVCaptureSession>,
    output: Retained<AVCaptureVideoDataOutput>,
    /// Kept alive for the output, which does not.
    _delegate: Retained<Delegate>,
    device: Option<Retained<AVCaptureDevice>>,
    custom_format: bool,
    wanted: Option<String>,
    shared: Arc<Shared>,
}

impl Capture {
    fn new(wanted: Option<String>, shared: Arc<Shared>) -> Result<Self, String> {
        let delegate = Delegate::alloc().set_ivars(Ivars {
            shared: shared.clone(),
        });
        // SAFETY: plain NSObject initializer.
        let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
        let queue = DispatchQueue::new("com.techyminati.livecapsule.camera", None);
        // SAFETY: plain initializers; the delegate implements the protocol and
        // is called on a serial queue.
        let (session, output) = unsafe {
            let session = AVCaptureSession::new();
            let output = AVCaptureVideoDataOutput::new();
            session.beginConfiguration();
            session.setSessionPreset(AVCaptureSessionPresetHigh);
            output.setAlwaysDiscardsLateVideoFrames(true);
            output.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&queue),
            );
            let added = session.canAddOutput(&output);
            if added {
                session.addOutput(&output);
            }
            session.commitConfiguration();
            if !added {
                return Err("the camera's pictures cannot be read".into());
            }
            (session, output)
        };
        Ok(Self {
            session,
            output,
            _delegate: delegate,
            device: None,
            custom_format: false,
            wanted,
            shared,
        })
    }

    /// Puts a fresh input into the stopped session. The old one is dead after
    /// a sleep even though it looks the same.
    fn attach(&mut self) -> Result<(), String> {
        self.device = None;
        self.custom_format = false;
        let device = resolve(self.wanted.as_deref()).ok_or("no camera was found")?;
        // SAFETY: a session that this thread alone configures, and an input
        // that it accepts before it is added.
        unsafe {
            self.session.beginConfiguration();
            for input in self.session.inputs().iter() {
                self.session.removeInput(&input);
            }
            let added = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
                .map_err(|error| error.localizedDescription().to_string())
                .and_then(|input| {
                    if !self.session.canAddInput(&input) {
                        return Err("the camera is in use".into());
                    }
                    self.session.addInput(&input);
                    Ok(())
                });
            if added.is_ok() {
                self.choose_format(&device);
            }
            self.session.commitConfiguration();
            added?;
        }
        self.device = Some(device);
        Ok(())
    }

    fn choose_format(&mut self, device: &AVCaptureDevice) {
        // SAFETY: property reads.
        let (id, formats) = unsafe { (device.uniqueID().to_string(), device.formats()) };
        let conservative = DISTRUSTED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&id);
        let described: Vec<_> = formats.iter().map(|format| describe(&format)).collect();
        let mut size = None;
        if let Some(at) = best_format(&described, conservative) {
            let format = formats.objectAtIndex(at);
            // SAFETY: one of the device's own formats, set under its lock.
            unsafe {
                match device.lockForConfiguration() {
                    Ok(()) => {
                        device.setActiveFormat(&format);
                        device.unlockForConfiguration();
                        self.custom_format = !conservative;
                        let (w, h, _) = described[at];
                        size = Some(frame::target_size(w.max(0) as u32, h.max(0) as u32));
                    }
                    Err(error) => log::warn!("camera format: {}", error.localizedDescription()),
                }
            }
        }
        self.settings(size);
    }

    fn settings(&self, size: Option<(u32, u32)>) {
        let settings = NSMutableDictionary::<NSString, AnyObject>::new();
        // SAFETY: Core Video's key constants, toll-free bridged to NSString.
        let [format_key, width_key, height_key] = unsafe {
            [
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferWidthKey,
                kCVPixelBufferHeightKey,
            ]
            .map(|key| &*std::ptr::from_ref(key).cast::<NSString>())
        };
        settings.insert(format_key, &NSNumber::new_u32(BGRA));
        if let Some((width, height)) = size {
            // The system scales better and cheaper than `frame` would.
            settings.insert(width_key, &NSNumber::new_u32(width));
            settings.insert(height_key, &NSNumber::new_u32(height));
        }
        // SAFETY: documented keys with numbers for values.
        unsafe { self.output.setVideoSettings(Some(&settings)) };
    }

    fn start(&self) {
        // SAFETY: the connection, if any, is asked before it is changed, and
        // starting blocks this thread only.
        unsafe {
            if let Some(connection) = video().and_then(|v| self.output.connectionWithMediaType(v)) {
                if connection.isVideoMirroringSupported() {
                    connection.setAutomaticallyAdjustsVideoMirroring(false);
                    connection.setVideoMirrored(false);
                }
            }
            self.session.startRunning();
        }
    }

    fn stop(&self) {
        // SAFETY: stopping a stopped session does nothing.
        unsafe { self.session.stopRunning() };
        *self.shared.latest() = None;
    }

    fn connected(&self) -> bool {
        // SAFETY: a property read.
        self.device
            .as_ref()
            .is_some_and(|device| unsafe { device.isConnected() })
    }

    /// A webcam that never delivered at its picked format may not manage it
    /// over its cable.
    fn distrust_format(&self) {
        let Some(device) = self.device.as_deref() else {
            return;
        };
        if self.custom_format && kind(device) != Kind::BuiltIn {
            // SAFETY: a property read.
            let id = unsafe { device.uniqueID() }.to_string();
            DISTRUSTED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(id);
        }
    }

    /// Keeps pictures coming until the camera is dropped. Arriving pictures
    /// are the only proof that it works: a session can claim to run and give
    /// nothing.
    fn watch(&mut self, stop: &Receiver<()>) {
        let mut seen = 0;
        let mut since = Instant::now();
        let mut restarts = 0;
        let mut moment = lock::sleeps_and_wakes();
        let mut asleep = None;
        while wait(stop, TICK) {
            let now = lock::sleeps_and_wakes();
            let slept = now.0 != moment.0;
            let woke = now.1 != moment.1;
            moment = now;
            if slept && !woke {
                self.stop();
                asleep = Some(Instant::now());
                continue;
            }
            if let Some(at) = asleep {
                if !woke && at.elapsed() < WAKE_WAIT {
                    continue;
                }
            }
            let frames = self.shared.frames.load(Ordering::SeqCst);
            if woke || asleep.take().is_some() {
                asleep = None;
                restarts = 0;
            } else if !self.connected() {
                log::info!("the camera was disconnected");
            } else if frames != seen {
                seen = frames;
                since = Instant::now();
                restarts = 0;
                continue;
            } else if since.elapsed() < STALLED {
                continue;
            } else if frames == 0 {
                self.distrust_format();
            }
            if restarts >= RESTARTS {
                log::warn!("the camera stopped responding");
                return;
            }
            restarts += 1;
            self.stop();
            let mut waits = 0;
            autoreleasepool(|_| loop {
                match self.attach() {
                    Ok(()) => break,
                    Err(why) => log::info!("camera restart: {why}"),
                }
                waits += 1;
                if waits >= DEVICE_WAITS || !wait(stop, TICK) {
                    break;
                }
            });
            if !running(stop) {
                return;
            }
            if self.device.is_some() {
                self.start();
            }
            since = Instant::now();
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop();
        // SAFETY: no more calls to the delegate.
        unsafe { self.output.setSampleBufferDelegate_queue(None, None) };
    }
}

/// False once the camera has been dropped.
fn wait(stop: &Receiver<()>, time: Duration) -> bool {
    stop.recv_timeout(time) == Err(RecvTimeoutError::Timeout)
}

fn running(stop: &Receiver<()>) -> bool {
    stop.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty)
}

struct Handle {
    shared: Arc<Shared>,
    /// Hanging this up stops the camera's thread.
    _stop: Sender<()>,
}

impl Camera for Handle {
    fn latest(&self) -> Option<Arc<Frame>> {
        let now = lock::sleeps_and_wakes();
        // A picture from before a sleep shows whoever was there then.
        self.shared
            .latest()
            .as_ref()
            .filter(|(_, moment)| *moment == now)
            .map(|(frame, _)| frame.clone())
    }
}

fn run(
    wanted: Option<String>,
    shared: Arc<Shared>,
    stop: Receiver<()>,
    ready: Sender<Result<(), String>>,
) {
    let started = autoreleasepool(|_| {
        let mut capture = Capture::new(wanted, shared)?;
        capture.attach()?;
        capture.start();
        Ok::<_, String>(capture)
    });
    match started {
        Ok(mut capture) => {
            let _ = ready.send(Ok(()));
            // Dropping the capture turns the camera off, whatever ended this.
            if running(&stop) {
                capture.watch(&stop);
            }
        }
        Err(why) => {
            let _ = ready.send(Err(why));
        }
    }
}

pub fn open(id: Option<&str>) -> Result<Box<dyn Camera>, String> {
    // Starting a session without the permission would ask for it.
    if access() != Access::Granted {
        return Err("LiveCapsule is not allowed to use the camera".into());
    }
    lock::install();
    let shared = Arc::new(Shared::default());
    let (stop, stopped) = channel();
    let (ready, started) = channel();
    let wanted = id.map(str::to_owned);
    let theirs = shared.clone();
    std::thread::Builder::new()
        .name("camera".into())
        .spawn(move || run(wanted, theirs, stopped, ready))
        .map_err(|error| error.to_string())?;
    started
        .recv()
        .map_err(|_| "the camera could not be started".to_string())??;
    Ok(Box::new(Handle {
        shared,
        _stop: stop,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_by_the_screen_in_use_comes_first() {
        let kinds = [Kind::Continuity, Kind::External, Kind::BuiltIn];
        assert_eq!(preferred(&kinds, true), Some(2));
        assert_eq!(preferred(&kinds, false), Some(1));
        assert_eq!(preferred(&kinds[..1], true), Some(0));
        assert_eq!(preferred(&[Kind::Other], true), Some(0));
        assert_eq!(preferred(&[], true), None);
    }

    #[test]
    fn formats_stream_smoothly_and_are_not_needlessly_large() {
        let formats = [
            (640, 480, 30.0),
            (1920, 1080, 30.0),
            (3840, 2160, 30.0),
            (1920, 1440, 2.0),
            (1280, 720, 60.0),
        ];
        assert_eq!(best_format(&formats, false), Some(1));
        assert_eq!(best_format(&formats, true), Some(4));
        assert_eq!(best_format(&formats[2..3], false), None);
    }
}
