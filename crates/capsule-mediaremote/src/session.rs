// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{Report, Request};
use base64::{engine::general_purpose::STANDARD, Engine};
use block2::{Block, RcBlock};
use dispatch2::{DispatchQueue, DispatchQueueGlobalPriority, GlobalQueueIdentifier};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSData, NSDate, NSDictionary, NSNumber, NSString};
use std::collections::hash_map::DefaultHasher;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::hash::{Hash, Hasher};
use std::sync::mpsc::channel;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Info = NSDictionary<NSString, AnyObject>;
type GetInfo = unsafe extern "C" fn(&DispatchQueue, &Block<dyn Fn(*const Info)>);
type GetPlaying = unsafe extern "C" fn(&DispatchQueue, &Block<dyn Fn(u8)>);
type GetClient = unsafe extern "C" fn(&DispatchQueue, &Block<dyn Fn(*const AnyObject)>);
type ClientName = unsafe extern "C" fn(*const AnyObject) -> *const NSString;
type SendCommand = unsafe extern "C" fn(c_int, *const AnyObject) -> u8;
type SetElapsed = unsafe extern "C" fn(f64);

const TOGGLE: c_int = 2;
const NEXT: c_int = 4;
const PREVIOUS: c_int = 5;
const REPLY_TIMEOUT: Duration = Duration::from_secs(1);

extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}
const RTLD_LAZY: c_int = 1;

/// The MediaRemote functions this app uses.
pub struct Session {
    get_info: GetInfo,
    get_playing: GetPlaying,
    send_command: SendCommand,
    set_elapsed: SetElapsed,
    client: Option<(GetClient, ClientName)>,
    queue: dispatch2::DispatchRetained<DispatchQueue>,
}

impl Session {
    /// `None` when the framework or a required function is missing.
    pub fn open() -> Option<Self> {
        let path = c"/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote";
        // SAFETY: a valid C string; dlopen reports failure as null.
        let handle = unsafe { dlopen(path.as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        let symbol = |name: &CStr| {
            // SAFETY: a live handle and a valid C string.
            let address = unsafe { dlsym(handle, name.as_ptr()) };
            (!address.is_null()).then_some(address)
        };
        // SAFETY: each symbol is cast to the signature MediaRemote has exported
        // for it since macOS 10.12.
        unsafe {
            use std::mem::transmute as cast;
            let client = symbol(c"MRMediaRemoteGetNowPlayingClient")
                .zip(symbol(c"MRNowPlayingClientGetDisplayName"))
                .map(|(get, name)| {
                    (
                        cast::<*mut c_void, GetClient>(get),
                        cast::<*mut c_void, ClientName>(name),
                    )
                });
            Some(Self {
                get_info: cast::<*mut c_void, GetInfo>(symbol(c"MRMediaRemoteGetNowPlayingInfo")?),
                get_playing: cast::<*mut c_void, GetPlaying>(symbol(
                    c"MRMediaRemoteGetNowPlayingApplicationIsPlaying",
                )?),
                send_command: cast::<*mut c_void, SendCommand>(symbol(
                    c"MRMediaRemoteSendCommand",
                )?),
                set_elapsed: cast::<*mut c_void, SetElapsed>(symbol(
                    c"MRMediaRemoteSetElapsedTime",
                )?),
                client,
                queue: DispatchQueue::global_queue(GlobalQueueIdentifier::Priority(
                    DispatchQueueGlobalPriority::Default,
                )),
            })
        }
    }

    /// Asks what is playing. Artwork bytes are left out when their key equals
    /// `known_artwork`. Blocks for a moment; call it off the main thread.
    pub fn read(&self, known_artwork: Option<&str>) -> Option<Report> {
        let (sender, receiver) = channel();
        let known = known_artwork.map(str::to_owned);
        let block = RcBlock::new(move |info: *const Info| {
            // SAFETY: MediaRemote passes null or a dictionary valid for this call.
            let report = unsafe { info.as_ref() }.and_then(|i| report(i, known.as_deref()));
            let _ = sender.send(report);
        });
        // SAFETY: MediaRemote copies the block, which owns everything it uses.
        unsafe { (self.get_info)(&self.queue, &block) };
        let mut report = receiver.recv_timeout(REPLY_TIMEOUT).ok()??;

        let (sender, receiver) = channel();
        let block = RcBlock::new(move |playing: u8| {
            let _ = sender.send(playing != 0);
        });
        // SAFETY: as above.
        unsafe { (self.get_playing)(&self.queue, &block) };
        if let Ok(playing) = receiver.recv_timeout(REPLY_TIMEOUT) {
            report.playing = playing;
        }
        report.source = self.source().unwrap_or_default();
        Some(report)
    }

    fn source(&self) -> Option<String> {
        let (get_client, name) = self.client?;
        let (sender, receiver) = channel();
        let block = RcBlock::new(move |client: *const AnyObject| {
            // SAFETY: the client is valid for this call and its name is a
            // borrowed string or null.
            let name = (!client.is_null())
                .then(|| unsafe { name(client).as_ref() }.map(|n| n.to_string()))
                .flatten();
            let _ = sender.send(name);
        });
        // SAFETY: MediaRemote copies the block, which owns everything it uses.
        unsafe { get_client(&self.queue, &block) };
        receiver.recv_timeout(REPLY_TIMEOUT).ok()?
    }

    pub fn send(&self, request: Request) -> bool {
        let command = match request {
            Request::Toggle => TOGGLE,
            Request::Next => NEXT,
            Request::Previous => PREVIOUS,
            Request::Seek(seconds) => {
                // SAFETY: takes a plain number.
                unsafe { (self.set_elapsed)(seconds) };
                return true;
            }
        };
        // SAFETY: the options dictionary may be null.
        unsafe { (self.send_command)(command, std::ptr::null()) != 0 }
    }
}

fn report(info: &Info, known_artwork: Option<&str>) -> Option<Report> {
    let title = text(info, "Title").unwrap_or_default();
    let artist = text(info, "Artist").unwrap_or_default();
    if title.is_empty() && artist.is_empty() {
        return None;
    }
    let artwork = value(info, "ArtworkData").and_then(|v| v.downcast::<NSData>().ok());
    let artwork_key = artwork.as_ref().map(|data| {
        let mut hasher = DefaultHasher::new();
        // SAFETY: nothing mutates the data while it is borrowed here.
        unsafe { data.as_bytes_unchecked() }.hash(&mut hasher);
        format!("{:x}", hasher.finish())
    });
    let artwork = artwork
        .filter(|_| artwork_key.as_deref() != known_artwork)
        .map(|data| STANDARD.encode(data.to_vec()));
    let rate = number(info, "PlaybackRate").unwrap_or(0.0);
    let timestamp = value(info, "Timestamp")
        .and_then(|v| v.downcast::<NSDate>().ok())
        .map_or_else(unix_now, |date| date.timeIntervalSince1970());
    Some(Report {
        title,
        artist,
        album: text(info, "Album").unwrap_or_default(),
        source: String::new(),
        duration: number(info, "Duration").filter(|d| d.is_finite() && *d > 0.0),
        elapsed: number(info, "ElapsedTime")
            .filter(|e| e.is_finite())
            .unwrap_or(0.0)
            .max(0.0),
        timestamp,
        playing: rate > 0.0,
        rate: if rate > 0.0 { rate } else { 1.0 },
        artwork_key,
        artwork,
    })
}

fn value(info: &Info, key: &str) -> Option<Retained<AnyObject>> {
    info.objectForKey(&NSString::from_str(&format!(
        "kMRMediaRemoteNowPlayingInfo{key}"
    )))
}

fn text(info: &Info, key: &str) -> Option<String> {
    Some(value(info, key)?.downcast::<NSString>().ok()?.to_string())
}

fn number(info: &Info, key: &str) -> Option<f64> {
    Some(value(info, key)?.downcast::<NSNumber>().ok()?.doubleValue())
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}
