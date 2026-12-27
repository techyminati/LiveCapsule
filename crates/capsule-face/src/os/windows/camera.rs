// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Webcam pictures from a Media Foundation source reader. One thread owns the
//! camera from opening it until it is turned off.

use super::logic::{self, Mode};
use super::{pcwstr, wide};
use crate::camera::{Access, Camera, CameraInfo};
use crate::Frame;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{Interface, GUID, HSTRING, PWSTR};
use windows::Devices::Enumeration::{DeviceInformation, Panel};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const CONSENT: &str =
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam";
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
/// Times a camera that stopped delivering is opened again before giving up,
/// as happens after sleep.
const REOPENS: u32 = 3;

/// COM and Media Foundation for the current thread.
struct Media;

impl Media {
    fn start() -> Result<Self, String> {
        // SAFETY: balanced by `drop` on this same thread.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|e| format!("cannot use the camera: {e}"))?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                CoUninitialize();
                return Err(format!("this Windows has no media support: {e}"));
            }
        }
        Ok(Self)
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: balances `start`, after every object of this thread is gone.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

/// Runs `body` on a thread of its own, so that the caller's apartment does not
/// matter.
fn on_media_thread<T: Send + 'static>(
    body: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    thread::spawn(move || {
        let _media = Media::start()?;
        body()
    })
    .join()
    .unwrap_or_else(|_| Err("the camera thread failed".into()))
}

fn text(device: &IMFActivate, key: &GUID) -> Option<String> {
    let mut value = PWSTR::null();
    let mut length = 0;
    // SAFETY: the string is allocated for us and freed here.
    unsafe {
        device
            .GetAllocatedString(key, &mut value, &mut length)
            .ok()?;
        let copy = value.to_string().ok();
        CoTaskMemFree(Some(value.0.cast_const().cast()));
        copy
    }
}

fn devices() -> Result<Vec<IMFActivate>, String> {
    let fail = |e: windows::core::Error| format!("cannot list the cameras: {e}");
    // SAFETY: the array returned belongs to us: each entry is taken out, then
    // the array itself is freed.
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1).map_err(fail)?;
        let attributes = attributes.ok_or("cannot list the cameras")?;
        attributes
            .SetGUID(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
            )
            .map_err(fail)?;
        let mut array: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        MFEnumDeviceSources(&attributes, &mut array, &mut count).map_err(fail)?;
        if array.is_null() {
            return Ok(Vec::new());
        }
        let found = (0..count as usize)
            .filter_map(|i| array.add(i).read())
            .collect();
        CoTaskMemFree(Some(array.cast_const().cast()));
        Ok(found)
    }
}

/// Windows knows where a built-in camera sits in the case, and nothing of the
/// kind about one on a cable.
fn panel_of(id: &str) -> Option<Panel> {
    let device = DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))
        .and_then(|request| request.get())
        .ok()?;
    device.EnclosureLocation().ok()?.Panel().ok()
}

fn describe(device: &IMFActivate) -> Option<(CameraInfo, Option<Panel>)> {
    let id = text(
        device,
        &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
    )?;
    let name = text(device, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME).unwrap_or_else(|| id.clone());
    let panel = panel_of(&id);
    let info = CameraInfo {
        id,
        name,
        built_in: panel.is_some(),
    };
    Some((info, panel))
}

/// Best first: the built-in camera facing the person, then the other cameras in
/// the order Windows gives them.
fn catalog() -> Result<Vec<(IMFActivate, CameraInfo)>, String> {
    let mut found: Vec<_> = devices()?
        .into_iter()
        .filter_map(|device| {
            let (info, panel) = describe(&device)?;
            Some((device, info, panel))
        })
        .collect();
    found.sort_by_key(|(_, _, panel)| match panel {
        Some(Panel::Front) => 0,
        Some(Panel::Back) => 2,
        _ => 1,
    });
    Ok(found
        .into_iter()
        .map(|(device, info, _)| (device, info))
        .collect())
}

pub fn list() -> Vec<CameraInfo> {
    on_media_thread(|| Ok(catalog()?.into_iter().map(|(_, info)| info).collect())).unwrap_or_else(
        |error| {
            log::warn!("{error}");
            Vec::new()
        },
    )
}

/// An open camera: the reader and what its pictures look like.
struct Source {
    source: IMFMediaSource,
    reader: IMFSourceReader,
    width: u32,
    height: u32,
    stride: i32,
    rotation: u32,
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: releases the device, and with it the camera's light.
        let _ = unsafe { self.source.Shutdown() };
    }
}

fn mode_of(kind: &IMFMediaType) -> Option<Mode> {
    // SAFETY: reading attributes of a live media type.
    let (size, rate) = unsafe {
        (
            kind.GetUINT64(&MF_MT_FRAME_SIZE).ok()?,
            kind.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0),
        )
    };
    let (numerator, denominator) = ((rate >> 32) as u32, rate as u32);
    Some(Mode {
        width: (size >> 32) as u32,
        height: size as u32,
        rate: numerator as f32 / denominator.max(1) as f32,
    })
}

/// The camera's own format to run it in.
fn pick_native(reader: &IMFSourceReader) -> Option<(IMFMediaType, Mode)> {
    let mut kinds = Vec::new();
    let mut modes = Vec::new();
    for index in 0.. {
        // SAFETY: asks until the reader says there are no more.
        let Ok(kind) = (unsafe { reader.GetNativeMediaType(VIDEO, index) }) else {
            break;
        };
        if let Some(mode) = mode_of(&kind) {
            kinds.push(kind);
            modes.push(mode);
        }
    }
    let best = logic::choose_mode(&modes)?;
    Some((kinds.swap_remove(best), modes[best]))
}

fn start_source(id: Option<&str>) -> Result<Source, String> {
    let (device, info) = catalog()?
        .into_iter()
        .find(|(_, info)| id.is_none_or(|id| info.id == id))
        .ok_or("no camera found")?;
    let fail = |e: windows::core::Error| format!("cannot open {}: {e}", info.name);
    // SAFETY: plain Media Foundation calls on objects owned by this thread.
    unsafe {
        let source: IMFMediaSource = device.ActivateObject().map_err(fail)?;
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1).map_err(fail)?;
        let attributes = attributes.ok_or("cannot set up the camera")?;
        // Converts whatever the camera speaks, NV12, YUY2 or MJPG, to RGB32.
        attributes
            .SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)
            .map_err(fail)?;
        let reader = match MFCreateSourceReaderFromMediaSource(&source, &attributes) {
            Ok(reader) => reader,
            Err(error) => {
                let _ = source.Shutdown();
                return Err(fail(error));
            }
        };
        let mut open = Source {
            source,
            reader,
            width: 0,
            height: 0,
            stride: 0,
            rotation: 0,
        };
        let (native, mode) = pick_native(&open.reader).ok_or("the camera offers no picture")?;
        open.reader
            .SetCurrentMediaType(VIDEO, None, &native)
            .map_err(fail)?;
        let wanted = MFCreateMediaType().map_err(fail)?;
        wanted
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(fail)?;
        wanted
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(fail)?;
        wanted
            .SetUINT64(
                &MF_MT_FRAME_SIZE,
                u64::from(mode.width) << 32 | u64::from(mode.height),
            )
            .map_err(fail)?;
        open.reader
            .SetCurrentMediaType(VIDEO, None, &wanted)
            .map_err(fail)?;
        let current = open.reader.GetCurrentMediaType(VIDEO).map_err(fail)?;
        let size = mode_of(&current).ok_or("the camera gives no picture size")?;
        open.width = size.width;
        open.height = size.height;
        open.stride = current
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map_or(size.width as i32 * 4, |stride| stride as i32);
        open.rotation = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0);
        Ok(open)
    }
}

/// Upright RGB at an allowed width, from one sample.
fn picture(source: &Source, sample: &IMFSample) -> Option<(Vec<u8>, u32, u32)> {
    let (width, height) = (source.width as usize, source.height as usize);
    // SAFETY: each lock is released after the copy, and the slices stay within
    // what Media Foundation says the locked buffer holds.
    let rgb = unsafe {
        let buffer = sample.ConvertToContiguousBuffer().ok()?;
        if let Ok(flat) = buffer.cast::<IMF2DBuffer2>() {
            let (mut top, mut start) = (std::ptr::null_mut(), std::ptr::null_mut());
            let (mut pitch, mut length) = (0, 0);
            flat.Lock2DSize(
                MF2DBuffer_LockFlags_Read,
                &mut top,
                &mut pitch,
                &mut start,
                &mut length,
            )
            .ok()?;
            let data = std::slice::from_raw_parts(start, length as usize);
            let rgb = usize::try_from(top.offset_from(start))
                .ok()
                .and_then(|first| logic::to_rgb(data, width, height, first, pitch as isize));
            let _ = flat.Unlock2D();
            rgb
        } else {
            let mut start = std::ptr::null_mut();
            let mut length = 0;
            buffer.Lock(&mut start, None, Some(&mut length)).ok()?;
            let data = std::slice::from_raw_parts(start, length as usize);
            let stride = source.stride as isize;
            let first = if stride < 0 {
                stride.unsigned_abs() * height.saturating_sub(1)
            } else {
                0
            };
            let rgb = logic::to_rgb(data, width, height, first, stride);
            let _ = buffer.Unlock();
            rgb
        }
    }?;
    let (rgb, width, height) = logic::shrink(rgb, source.width, source.height);
    Some(logic::rotate(rgb, width, height, source.rotation))
}

type Newest = Arc<Mutex<Option<Arc<Frame>>>>;

fn publish(newest: &Newest, frame: Option<Frame>) {
    *newest.lock().unwrap_or_else(PoisonError::into_inner) = frame.map(Arc::new);
}

/// Reads until told to stop. Returns false when the camera stopped working.
fn read(source: &Source, newest: &Newest, stop: &AtomicBool, id: &mut u64) -> bool {
    let ended = (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32;
    while !stop.load(Ordering::Relaxed) {
        let mut flags = 0;
        let mut sample = None;
        // SAFETY: a synchronous read with writable out values.
        let result = unsafe {
            source
                .reader
                .ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))
        };
        if result.is_err() || flags & ended != 0 {
            return false;
        }
        let Some((rgb, width, height)) = sample.and_then(|sample| picture(source, &sample)) else {
            continue;
        };
        *id += 1;
        let frame = Frame {
            id: *id,
            at: Instant::now(),
            width,
            height,
            rgb,
        };
        publish(newest, Some(frame));
    }
    true
}

fn run(
    id: Option<String>,
    newest: &Newest,
    stop: &AtomicBool,
    opened: &Sender<Result<(), String>>,
) {
    // Declared first, so that it outlives the source.
    let _media = match Media::start() {
        Ok(media) => media,
        Err(error) => {
            let _ = opened.send(Err(error));
            return;
        }
    };
    let mut source = match start_source(id.as_deref()) {
        Ok(source) => source,
        Err(error) => {
            let _ = opened.send(Err(error));
            return;
        }
    };
    let _ = opened.send(Ok(()));
    let mut frames = 0;
    let mut left = REOPENS;
    loop {
        if read(&source, newest, stop, &mut frames) {
            return;
        }
        // A picture from before the failure must not be scanned as a new one.
        publish(newest, None);
        drop(source);
        source = loop {
            if left == 0 || stop.load(Ordering::Relaxed) {
                log::warn!("the camera stopped responding");
                return;
            }
            left -= 1;
            thread::sleep(Duration::from_millis(500));
            if let Ok(source) = start_source(id.as_deref()) {
                break source;
            }
        };
    }
}

struct Running {
    newest: Newest,
    stop: Arc<AtomicBool>,
    done: Mutex<Receiver<()>>,
}

impl Camera for Running {
    fn latest(&self) -> Option<Arc<Frame>> {
        self.newest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wait for the light to go out, but not for a camera that hangs.
        let done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = done.recv_timeout(Duration::from_secs(2));
    }
}

pub fn open(id: Option<&str>) -> Result<Box<dyn Camera>, String> {
    let newest = Newest::default();
    let stop = Arc::new(AtomicBool::new(false));
    let (opened, result) = channel();
    let (finished, done) = channel();
    let (id, theirs, stopped) = (id.map(str::to_owned), newest.clone(), stop.clone());
    thread::Builder::new()
        .name("capsule-camera".into())
        .spawn(move || {
            run(id, &theirs, &stopped, &opened);
            let _ = finished.send(());
        })
        .map_err(|e| format!("cannot start the camera: {e}"))?;
    result
        .recv()
        .unwrap_or_else(|_| Err("the camera thread failed".into()))?;
    Ok(Box::new(Running {
        newest,
        stop,
        done: Mutex::new(done),
    }))
}

fn switch(root: HKEY, path: &str) -> Option<String> {
    let path = wide(path);
    let name = wide("Value");
    let mut data = [0u16; 32];
    let mut size = size_of_val(&data) as u32;
    // SAFETY: both strings are null terminated and `size` states the capacity.
    unsafe {
        RegGetValueW(
            root,
            pcwstr(&path),
            pcwstr(&name),
            RRF_RT_REG_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    let length = data.iter().position(|&c| c == 0).unwrap_or(data.len());
    Some(String::from_utf16_lossy(&data[..length]))
}

/// The switches under Settings, Privacy, Camera: for the device, for the user,
/// and for desktop apps. Windows asks no program by program.
pub fn access() -> Access {
    logic::access_from(&[
        switch(HKEY_LOCAL_MACHINE, CONSENT),
        switch(HKEY_CURRENT_USER, CONSENT),
        switch(HKEY_CURRENT_USER, &format!(r"{CONSENT}\NonPackaged")),
    ])
}

pub fn ask_for_access() -> Access {
    let access = access();
    if access == Access::Denied {
        let (verb, page) = (wide("open"), wide("ms-settings:privacy-webcam"));
        // SAFETY: two null terminated strings; opens a page of Settings.
        unsafe {
            ShellExecuteW(
                None,
                pcwstr(&verb),
                pcwstr(&page),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    }
    access
}
