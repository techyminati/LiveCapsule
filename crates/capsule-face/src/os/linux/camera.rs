// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Webcams, straight through V4L2.

use crate::camera::{Access, Camera, CameraInfo};
use crate::linux_pure::{
    abi,
    video::{self, Mode, Rgb},
};
use crate::Frame;
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, PoisonError,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

/// How long without a picture before the device is opened anew.
const STALL: Duration = Duration::from_secs(3);
const ATTEMPTS: u32 = 3;
/// A picture older than this by the wall clock is from before a sleep:
/// `Instant` stands still while the computer is suspended.
const STALE: Duration = Duration::from_secs(5);
const BUFFERS: u32 = 4;

struct Device {
    info: CameraInfo,
    node: PathBuf,
    virtual_camera: bool,
}

fn ioctl<T>(file: &File, request: u64, argument: &mut T) -> io::Result<()> {
    loop {
        // SAFETY: every request number carries the size of the struct it is
        // used with here, so the kernel stays inside `argument`.
        let result = unsafe {
            libc::ioctl(
                file.as_raw_fd(),
                request as _,
                ptr::from_mut(argument).cast::<libc::c_void>(),
            )
        };
        if result != -1 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// The kernel's structs are integers and byte arrays, valid when all zero.
fn zeroed<T: Copy>() -> T {
    // SAFETY: only used with the plain `repr(C)` structs of `abi`.
    unsafe { std::mem::zeroed() }
}

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn open_node(node: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(node)
}

/// The `/dev/videoN` nodes in order.
fn nodes() -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir("/dev") else {
        return Vec::new();
    };
    let mut found: Vec<(u32, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let number = entry.file_name().to_str()?.strip_prefix("video")?.parse();
            Some((number.ok()?, entry.path()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, path)| path).collect()
}

fn formats(file: &File) -> Vec<u32> {
    (0..64)
        .map_while(|index| {
            let mut desc: abi::FmtDesc = zeroed();
            desc.index = index;
            desc.kind = abi::BUF_TYPE_CAPTURE;
            ioctl(file, abi::ENUM_FMT, &mut desc).ok()?;
            Some(desc.pixelformat)
        })
        .collect()
}

/// The capability, if the node captures colour pictures. Metadata nodes,
/// outputs, and infrared cameras give `None`.
fn capture_capability(file: &File) -> Option<abi::Capability> {
    let mut cap: abi::Capability = zeroed();
    ioctl(file, abi::QUERYCAP, &mut cap).ok()?;
    let caps = if cap.capabilities & abi::CAP_DEVICE_CAPS != 0 {
        cap.device_caps
    } else {
        cap.capabilities
    };
    let wanted = abi::CAP_VIDEO_CAPTURE | abi::CAP_STREAMING;
    (caps & wanted == wanted
        && !video::infrared(&text(&cap.card))
        && formats(file).into_iter().any(video::supported))
    .then_some(cap)
}

/// The name under `/dev/v4l/<folder>` that leads to `node`.
fn link_to(folder: &str, node: &Path) -> Option<String> {
    let mut names: Vec<String> = fs::read_dir(Path::new("/dev/v4l").join(folder))
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| fs::canonicalize(entry.path()).is_ok_and(|target| target == node))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names.into_iter().next()
}

fn built_in(node: &Path, bus: &str, name: &str) -> bool {
    if !bus.starts_with("usb-") {
        // Cameras wired to the board, not virtual ones.
        return !bus.contains("v4l2loopback");
    }
    let removable = node
        .file_name()
        .map(|n| Path::new("/sys/class/video4linux").join(n))
        .and_then(|dir| fs::read_to_string(dir.join("device/../removable")).ok());
    match removable.as_deref().map(str::trim) {
        Some("fixed") => true,
        Some("removable") => false,
        _ => name.to_ascii_lowercase().contains("integrated"),
    }
}

fn devices() -> Vec<Device> {
    let mut found: Vec<Device> = nodes()
        .into_iter()
        .filter_map(|node| {
            let file = open_node(&node).ok()?;
            let cap = capture_capability(&file)?;
            let (name, bus) = (text(&cap.card), text(&cap.bus_info));
            let id = link_to("by-id", &node)
                .map(|link| format!("id:{link}"))
                .or_else(|| link_to("by-path", &node).map(|link| format!("path:{link}")))
                .unwrap_or_else(|| format!("bus:{bus}:{name}"));
            Some(Device {
                virtual_camera: bus.contains("v4l2loopback")
                    || text(&cap.driver).contains("loopback"),
                info: CameraInfo {
                    id,
                    built_in: built_in(&node, &bus, &name),
                    name,
                },
                node,
            })
        })
        .collect();
    // The default first: a real camera, built in if there is one.
    found.sort_by_key(|d| (d.virtual_camera, !d.info.built_in));
    found
}

pub fn list() -> Vec<CameraInfo> {
    devices().into_iter().map(|d| d.info).collect()
}

/// Only devices that could be opened are listed. Without one there is either no
/// camera or none this account may open, and nothing to ask for either way.
pub fn access() -> Access {
    if devices().is_empty() {
        Access::Denied
    } else {
        Access::Granted
    }
}

pub fn ask_for_access() -> Access {
    access()
}

struct Mapping {
    start: *mut libc::c_void,
    len: usize,
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: `start` and `len` are what `mmap` returned and was given,
        // and no slice of it outlives the `Stream` that owns this.
        unsafe { libc::munmap(self.start, self.len) };
    }
}

/// A device that is streaming. Dropping it stops it.
struct Stream {
    // Dropped in this order: the buffers are unmapped before the file closes.
    buffers: Vec<Mapping>,
    file: File,
    format: abi::PixFormat,
}

// SAFETY: the mappings are only reached through the one `Stream` that owns
// them, so moving it to another thread moves the only access.
unsafe impl Send for Stream {}

impl Drop for Stream {
    fn drop(&mut self) {
        let mut kind = abi::BUF_TYPE_CAPTURE as i32;
        // Fails when the device is gone, which stops it just as well.
        let _ = ioctl(&self.file, abi::STREAMOFF, &mut kind);
    }
}

fn modes(file: &File) -> Vec<Mode> {
    let mut modes = Vec::new();
    for format in formats(file).into_iter().filter(|&f| video::supported(f)) {
        for index in 0..128 {
            let mut sizes: abi::FrameSizes = zeroed();
            sizes.index = index;
            sizes.pixel_format = format;
            if ioctl(file, abi::ENUM_FRAMESIZES, &mut sizes).is_err() {
                break;
            }
            let discrete = sizes.kind == abi::TYPE_DISCRETE;
            let offered = if discrete {
                vec![(sizes.size[0], sizes.size[1])]
            } else {
                // A range: ask for the two sizes that are wanted, kept inside it.
                let [min_w, max_w, _, min_h, max_h, _] = sizes.size;
                [(1280, 720), (640, 480)]
                    .map(|(w, h): (u32, u32)| (w.max(min_w).min(max_w), h.max(min_h).min(max_h)))
                    .to_vec()
            };
            for (width, height) in offered {
                modes.push(Mode {
                    format,
                    width,
                    height,
                    fps: fastest(file, format, width, height),
                });
            }
            if !discrete {
                break;
            }
        }
    }
    modes
}

/// Frames a second, 30 when the driver will not say.
fn fastest(file: &File, format: u32, width: u32, height: u32) -> u32 {
    let mut best = 0;
    for index in 0..64 {
        let mut entry: abi::FrameIntervals = zeroed();
        entry.index = index;
        entry.pixel_format = format;
        entry.width = width;
        entry.height = height;
        if ioctl(file, abi::ENUM_FRAMEINTERVALS, &mut entry).is_err() {
            break;
        }
        // The shortest interval comes first in a range.
        let [numerator, denominator, ..] = entry.interval;
        best = best.max(denominator.checked_div(numerator).unwrap_or(0));
        if entry.kind != abi::TYPE_DISCRETE {
            break;
        }
    }
    if best == 0 {
        30
    } else {
        best
    }
}

fn describe(error: io::Error) -> String {
    match error.raw_os_error() {
        Some(libc::EBUSY) => "the camera is in use by another app".into(),
        Some(libc::EACCES | libc::EPERM) => "not allowed to open the camera".into(),
        Some(libc::ENOENT | libc::ENODEV | libc::ENXIO) => "the camera was unplugged".into(),
        _ => format!("camera: {error}"),
    }
}

fn start(node: &Path) -> Result<Stream, String> {
    let file = open_node(node).map_err(describe)?;
    let mode = video::best_mode(&modes(&file)).ok_or("the camera offers no usable format")?;

    let mut format: abi::Format = zeroed();
    format.kind = abi::BUF_TYPE_CAPTURE;
    format.pix.width = mode.width;
    format.pix.height = mode.height;
    format.pix.pixelformat = mode.format;
    format.pix.field = abi::FIELD_NONE;
    ioctl(&file, abi::S_FMT, &mut format).map_err(describe)?;
    if !video::supported(format.pix.pixelformat) {
        return Err("the camera offers no usable format".into());
    }

    // Only a wish: not every driver can set the rate.
    let mut parm: abi::StreamParm = zeroed();
    parm.kind = abi::BUF_TYPE_CAPTURE;
    parm.numerator = 1;
    parm.denominator = mode.fps.min(30);
    let _ = ioctl(&file, abi::S_PARM, &mut parm);

    let mut request: abi::RequestBuffers = zeroed();
    request.count = BUFFERS;
    request.kind = abi::BUF_TYPE_CAPTURE;
    request.memory = abi::MEMORY_MMAP;
    ioctl(&file, abi::REQBUFS, &mut request).map_err(describe)?;

    let mut stream = Stream {
        buffers: Vec::new(),
        file,
        format: format.pix,
    };
    for index in 0..request.count {
        let mut buffer = buffer(index);
        ioctl(&stream.file, abi::QUERYBUF, &mut buffer).map_err(describe)?;
        let len = buffer.length as usize;
        // SAFETY: a fresh shared mapping of the length and offset the driver
        // just gave for this buffer. The result is checked before use.
        let start = unsafe {
            libc::mmap(
                ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                stream.file.as_raw_fd(),
                buffer.offset as u32 as libc::off_t,
            )
        };
        if start == libc::MAP_FAILED {
            return Err(describe(io::Error::last_os_error()));
        }
        stream.buffers.push(Mapping { start, len });
        ioctl(&stream.file, abi::QBUF, &mut buffer).map_err(describe)?;
    }
    let mut kind = abi::BUF_TYPE_CAPTURE as i32;
    ioctl(&stream.file, abi::STREAMON, &mut kind).map_err(describe)?;
    Ok(stream)
}

fn buffer(index: u32) -> abi::Buffer {
    let mut buffer: abi::Buffer = zeroed();
    buffer.index = index;
    buffer.kind = abi::BUF_TYPE_CAPTURE;
    buffer.memory = abi::MEMORY_MMAP;
    buffer
}

fn decode(data: &[u8], format: &abi::PixFormat) -> Option<Rgb> {
    let (w, h, stride) = (format.width, format.height, format.bytesperline);
    let picture = match format.pixelformat {
        video::YUYV => video::yuyv_to_rgb(data, w, h, stride)?,
        video::NV12 => video::nv12_to_rgb(data, w, h, stride)?,
        video::MJPG | video::JPEG => {
            let decoded = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg)
                .ok()?
                .into_rgb8();
            Rgb {
                width: decoded.width(),
                height: decoded.height(),
                pixels: decoded.into_raw(),
            }
        }
        _ => return None,
    };
    Some(video::shrink(picture))
}

impl Stream {
    /// Waits a moment, then returns the newest picture there is, if any. An
    /// error means the device has to be opened again.
    fn next(&self) -> io::Result<Option<Rgb>> {
        let mut wait = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid `pollfd`, and a count of one.
        if unsafe { libc::poll(&mut wait, 1, 100) } < 0 {
            let error = io::Error::last_os_error();
            return match error.kind() {
                io::ErrorKind::Interrupted => Ok(None),
                _ => Err(error),
            };
        }
        if wait.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(io::Error::from_raw_os_error(libc::ENODEV));
        }
        let mut newest: Option<abi::Buffer> = None;
        // No more turns than there are buffers, so a fast camera cannot keep us here.
        for _ in 0..self.buffers.len() {
            let mut done = buffer(0);
            match ioctl(&self.file, abi::DQBUF, &mut done) {
                Ok(()) => {
                    if let Some(mut older) = newest.replace(done) {
                        ioctl(&self.file, abi::QBUF, &mut older)?;
                    }
                }
                // EIO is a lost frame, which the driver recovers from.
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
                Err(e) => return Err(e),
            }
        }
        let Some(mut done) = newest else {
            return Ok(None);
        };
        let picture = self.buffers.get(done.index as usize).and_then(|mapping| {
            let len = (done.bytesused as usize).min(mapping.len);
            // SAFETY: the mapping is `mapping.len` long, and the driver does
            // not write to a buffer between DQBUF and QBUF.
            let data = unsafe { std::slice::from_raw_parts(mapping.start.cast::<u8>(), len) };
            (done.flags & abi::BUF_FLAG_ERROR == 0)
                .then(|| decode(data, &self.format))
                .flatten()
        });
        ioctl(&self.file, abi::QBUF, &mut done)?;
        Ok(picture)
    }
}

type Latest = Arc<Mutex<Option<(Arc<Frame>, SystemTime)>>>;

struct Running {
    latest: Latest,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Camera for Running {
    fn latest(&self) -> Option<Arc<Frame>> {
        let latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        latest
            .as_ref()
            .filter(|(_, at)| at.elapsed().is_ok_and(|age| age < STALE))
            .map(|(frame, _)| frame.clone())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Joined so that the camera's light is off when this returns.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn set(latest: &Latest, value: Option<(Arc<Frame>, SystemTime)>) {
    *latest.lock().unwrap_or_else(PoisonError::into_inner) = value;
}

fn capture(mut stream: Option<Stream>, id: String, latest: Latest, stop: Arc<AtomicBool>) {
    let mut number = 0;
    let mut failures = 0;
    let mut heard = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let result = match &stream {
            Some(open) => open.next(),
            None => {
                thread::sleep(Duration::from_millis(100));
                Ok(None)
            }
        };
        let lost = match result {
            Ok(Some(picture)) => {
                number += 1;
                let frame = Frame {
                    id: number,
                    at: Instant::now(),
                    width: picture.width,
                    height: picture.height,
                    rgb: picture.pixels,
                };
                set(&latest, Some((Arc::new(frame), SystemTime::now())));
                heard = Instant::now();
                failures = 0;
                false
            }
            Ok(None) => heard.elapsed() >= STALL,
            Err(error) => {
                log::warn!("{}", describe(error));
                true
            }
        };
        if !lost {
            continue;
        }
        set(&latest, None);
        // Closed first: the old stream still holds the device.
        drop(stream.take());
        if failures >= ATTEMPTS {
            log::warn!("the camera stopped responding");
            return;
        }
        failures += 1;
        thread::sleep(Duration::from_millis(500));
        // Looked up again, since an unplugged camera may come back as another node.
        stream = devices()
            .into_iter()
            .find(|d| d.info.id == id)
            .and_then(|d| start(&d.node).map_err(|e| log::warn!("{e}")).ok());
        heard = Instant::now();
    }
}

pub fn open(id: Option<&str>) -> Result<Box<dyn Camera>, String> {
    let mut devices = devices();
    // A chosen camera that is not there falls back to the default.
    devices.sort_by_key(|d| Some(d.info.id.as_str()) != id);
    let mut failed = "no camera found".to_owned();
    for device in devices {
        match start(&device.node) {
            Ok(stream) => {
                let latest = Latest::default();
                let stop = Arc::new(AtomicBool::new(false));
                let (seen, halt) = (latest.clone(), stop.clone());
                let thread = thread::Builder::new()
                    .name("camera".into())
                    .spawn(move || capture(Some(stream), device.info.id, seen, halt))
                    .map_err(|e| format!("camera thread: {e}"))?;
                return Ok(Box::new(Running {
                    latest,
                    stop,
                    thread: Some(thread),
                }));
            }
            Err(error) => failed = error,
        }
    }
    Err(failed)
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "turns the camera on"]
    fn takes_a_picture() {
        for info in super::list() {
            println!("{info:?}");
        }
        let camera = super::open(None).expect("a camera");
        std::thread::sleep(std::time::Duration::from_secs(3));
        let frame = camera.latest().expect("a picture");
        println!("{}x{} after {} frames", frame.width, frame.height, frame.id);
    }
}
