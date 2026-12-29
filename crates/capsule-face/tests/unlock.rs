// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! From the lock screen to the password, with the models and the liveness check
//! that ship. Only the camera, the lock, and the vault are stand-ins.

use capsule_core::{FaceLiveness, FaceScan, FaceSettings, PlatformEvent};
use capsule_face::{
    camera::{Access, Camera},
    engine::{Command, Engine, Parts, Places, Sudo, SudoRequest, Thresholds},
    liveness::Liveness,
    lock::{Lock, LockEvent, Readiness},
    store::{Sample, Store},
    vault::{Secret, Vault, VaultError},
    vision::{self, Vision},
    Frame,
};
use image::{imageops, Rgb, RgbImage};
use std::{
    path::PathBuf,
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 480;
/// Longer than a scan, with the time to load the models.
const WAIT: Duration = Duration::from_secs(12);

/// The middle of each head, as shares of the photo's width and height.
const HEADS: [(&str, f32, f32); 2] = [("armstrong_1969", 0.62, 0.26), ("aldrin_1969", 0.59, 0.3)];

fn photo(name: &str) -> RgbImage {
    let path = format!("{}/tests/faces/{name}.jpg", env!("CARGO_MANIFEST_DIR"));
    image::open(path).unwrap().into_rgb8()
}

fn center(room: &mut RgbImage, picture: &RgbImage) {
    let x = (WIDTH - picture.width()) / 2;
    let y = (HEIGHT - picture.height()) / 2;
    imageops::overlay(room, picture, x.into(), y.into());
}

fn empty_room() -> RgbImage {
    RgbImage::from_fn(WIDTH, HEIGHT, |_, y| Rgb([150 - (y / 12) as u8; 3]))
}

/// The part of the photo around the head, `share` of it wide.
fn head(name: &str, share: f32, width: u32, height: u32) -> RgbImage {
    let photo = photo(name);
    let (w, h) = photo.dimensions();
    let (_, x, y) = HEADS.into_iter().find(|head| head.0 == name).unwrap();
    let wide = (w as f32 * share) as u32;
    let high = wide * height / width;
    let x = ((w as f32 * x) as u32)
        .saturating_sub(wide / 2)
        .min(w - wide);
    let y = ((h as f32 * y) as u32)
        .saturating_sub(high / 2)
        .min(h - high);
    let crop = imageops::crop_imm(&photo, x, y, wide, high).to_image();
    imageops::resize(&crop, width, height, imageops::FilterType::Triangle)
}

/// Someone in front of the computer, as far as one picture can tell.
fn person(name: &str) -> RgbImage {
    head(name, 0.56, WIDTH, HEIGHT)
}

/// The same photo on a phone that is held up to the camera.
fn phone(name: &str) -> RgbImage {
    let photo = head(name, 0.42, 300, 300);
    let edge = 14;
    let (width, height) = (photo.width() + 2 * edge, photo.height() + 2 * edge);
    let mut room = empty_room();
    center(
        &mut room,
        &RgbImage::from_pixel(width, height, Rgb([8, 8, 10])),
    );
    center(&mut room, &photo);
    room
}

struct World {
    locked: bool,
    typed: Vec<Vec<u8>>,
    events: Option<Sender<LockEvent>>,
}

/// Both the lock and the vault.
#[derive(Clone)]
struct Fake(Arc<Mutex<World>>);

impl Lock for Fake {
    fn watch(&self, events: Sender<LockEvent>) {
        self.0.lock().unwrap().events = Some(events);
    }
    fn watch_space(&self, _: bool) {}
    fn is_locked(&self) -> bool {
        self.0.lock().unwrap().locked
    }
    fn needs_password(&self) -> bool {
        true
    }
    fn readiness(&self) -> Readiness {
        Readiness::Ready
    }
    fn set_up(&self) -> Result<(), String> {
        Ok(())
    }
    fn tear_down(&self) -> Result<(), String> {
        Ok(())
    }
    fn unlock(&self, password: Option<&Secret>) -> Result<(), String> {
        let mut world = self.0.lock().unwrap();
        world.typed.push(password.unwrap().bytes().to_vec());
        world.locked = false;
        Ok(())
    }
}

impl Vault for Fake {
    fn is_open(&self) -> bool {
        true
    }
    fn open(&self, _: &str) -> Result<(), VaultError> {
        Ok(())
    }
    fn reopen(&self) -> Result<(), VaultError> {
        Ok(())
    }
    fn close(&self) {}
    fn seal(&self, bytes: &[u8]) -> Result<Vec<u8>, VaultError> {
        Ok(bytes.to_vec())
    }
    fn unseal(&self, sealed: &[u8]) -> Result<Secret, VaultError> {
        Ok(Secret::new(sealed.to_vec()))
    }
    fn ask_for_password(&self) -> Option<Secret> {
        None
    }
    fn has_password(&self) -> bool {
        true
    }
    fn save_password(&self, _: &Secret) -> Result<(), VaultError> {
        Ok(())
    }
    fn password(&self) -> Result<Secret, VaultError> {
        Ok(Secret::new(b"open sesame".to_vec()))
    }
    fn clear(&self) -> Result<(), VaultError> {
        Ok(())
    }
}

struct Anywhere;

impl Places for Anywhere {
    fn allow(&self) -> bool {
        true
    }
    fn say_so(&self) -> bool {
        false
    }
    fn heard(&self, _: LockEvent) {}
}

/// 30 pictures a second of a scene that is never quite still.
struct Webcam {
    scene: Arc<RgbImage>,
    since: Instant,
}

impl Camera for Webcam {
    fn latest(&self) -> Option<Arc<Frame>> {
        let id = (self.since.elapsed().as_millis() / 33) as u32;
        let time = id as f32 / 30.0;
        let dx = 8 + ((time * 2.1).sin() * 6.0) as u32;
        let dy = 8 + ((time * 1.3).cos() * 4.0) as u32;
        let mut rgb = Vec::with_capacity((WIDTH * HEIGHT * 3) as usize);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let from = (
                    (x + dx).saturating_sub(8).min(WIDTH - 1),
                    (y + dy).saturating_sub(8).min(HEIGHT - 1),
                );
                // As from a sensor, never the same twice.
                let noise = ((x * 31 + y * 17 + id * 7) % 5) as u8;
                let pixel = self.scene.get_pixel(from.0, from.1);
                rgb.extend(pixel.0.map(|v| v.saturating_add(noise)));
            }
        }
        Some(Arc::new(Frame {
            id: id.into(),
            at: Instant::now(),
            width: WIDTH,
            height: HEIGHT,
            rgb,
        }))
    }
}

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Outcome {
    typed: Vec<Vec<u8>>,
    shown: Vec<FaceScan>,
}

/// Learns Armstrong as he was in 1969.
struct NoSudo;

impl Sudo for NoSudo {
    fn watch(&self, _: Box<dyn Fn(SudoRequest) + Send>) {}
    fn listen(&self, _: bool) {}
}

fn learn(vision: &dyn Vision, vault: &Fake, folder: &Folder) {
    let frame = Frame {
        id: 1,
        at: Instant::now(),
        width: WIDTH,
        height: HEIGHT,
        rgb: person("armstrong_1969").into_raw(),
    };
    let faces = vision.faces(&frame);
    let sample = Sample {
        embedding: vision.embed(&frame, &faces[0]).unwrap().0,
        pose: "center".into(),
        quality: faces[0].quality,
        at_ms: 0,
    };
    let mut store = Store::new(&folder.0);
    store.load(vault);
    store
        .commit(vault, None, "Neil", vision.model(), vec![sample])
        .unwrap();
}

/// Locks the screen and shows `scene` to the camera.
fn look(name: &str, scene: RgbImage, liveness: FaceLiveness) -> Outcome {
    let folder = format!("livecapsule-look-{name}-{}", std::process::id());
    let folder = Folder(std::env::temp_dir().join(folder));
    let vision = vision::load().unwrap();
    let world = Fake(Arc::new(Mutex::new(World {
        locked: false,
        typed: Vec::new(),
        events: None,
    })));
    learn(&*vision, &world, &folder);

    let scene = Arc::new(scene);
    let parts = Parts {
        lock: Arc::new(world.clone()),
        vault: Arc::new(world.clone()),
        places: Arc::new(Anywhere),
        vision: Box::new(move || Ok(vision.clone())),
        camera: Box::new(move |_| {
            Ok(Box::new(Webcam {
                scene: scene.clone(),
                since: Instant::now(),
            }))
        }),
        camera_unasked: Box::new(|| false),
        camera_access: Box::new(|| Access::Granted),
        liveness: Box::new(|thorough| Box::new(Liveness::new(thorough))),
        thresholds: Thresholds::default(),
        folder: folder.0.clone(),
        sudo: Arc::new(NoSudo),
    };
    let (events, seen) = channel();
    let engine = Engine::spawn(parts, events);
    engine.send(Command::Settings(FaceSettings {
        enabled: true,
        liveness,
        ..FaceSettings::default()
    }));
    {
        let mut world = world.0.lock().unwrap();
        world.locked = true;
        let events = world.events.as_ref().unwrap();
        events.send(LockEvent::Locked).unwrap();
    }
    let shown = follow(&seen);
    drop(engine);
    let typed = world.0.lock().unwrap().typed.clone();
    Outcome { typed, shown }
}

/// What the pill is told, until the scan is over.
fn follow(events: &Receiver<PlatformEvent>) -> Vec<FaceScan> {
    let end = Instant::now() + WAIT;
    let mut shown = Vec::new();
    while let Ok(event) = events.recv_timeout(end.saturating_duration_since(Instant::now())) {
        let PlatformEvent::Face(scan) = event else {
            continue;
        };
        let scanned = shown.contains(&FaceScan::Scanning);
        shown.push(scan);
        if scanned && scan != FaceScan::Scanning {
            break;
        }
    }
    shown
}

#[test]
fn its_owner_unlocks_it_once() {
    // Later in the day than when it was learned.
    let evening = imageops::colorops::brighten(&person("armstrong_1969"), -45);
    let outcome = look("owner", evening, FaceLiveness::Light);
    assert_eq!(outcome.typed, [b"open sesame"], "{:?}", outcome.shown);
    assert_eq!(outcome.shown.last(), Some(&FaceScan::Unlocked));
}

#[test]
fn somebody_else_does_not() {
    let outcome = look("other", person("aldrin_1969"), FaceLiveness::Light);
    assert!(outcome.typed.is_empty());
    assert_eq!(outcome.shown.last(), Some(&FaceScan::Failed));
}

#[test]
fn an_empty_room_does_not() {
    let outcome = look("nobody", empty_room(), FaceLiveness::Light);
    assert!(outcome.typed.is_empty());
    // Nobody is there to be told.
    assert_eq!(outcome.shown.last(), Some(&FaceScan::Waiting));
}

#[test]
fn the_owner_on_a_phone_does_not() {
    let outcome = look("phone", phone("armstrong_1969"), FaceLiveness::Light);
    assert!(outcome.typed.is_empty(), "{:?}", outcome.shown);
    assert_ne!(outcome.shown.last(), Some(&FaceScan::Unlocked));
}

#[test]
fn a_flat_picture_shows_no_sign_of_life() {
    let outcome = look("flat", person("armstrong_1969"), FaceLiveness::Heavy);
    assert!(outcome.typed.is_empty(), "{:?}", outcome.shown);
}
