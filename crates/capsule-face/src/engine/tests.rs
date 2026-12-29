// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The rules, against fakes and a clock that only moves when told to.

use super::*;
use crate::{
    store::Sample,
    vault::{Secret, VaultError},
    Embedding, Pose,
};
use capsule_core::{Enrolling, Rect};
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
};

const OWNER: [f32; 3] = [1.0, 0.0, 0.0];
const STRANGER: [f32; 3] = [0.0, 1.0, 0.0];
const MODEL: &str = "fake-1";
const DAY: u64 = 24 * 60 * 60;

mod sudo;

type Hook = Box<dyn FnOnce(&mut World) + Send>;
type Break = (&'static str, fn(&mut Rig));

/// Everything outside the engine.
struct World {
    now: Instant,
    wall: SystemTime,
    inbox: Sender<Message>,
    // The lock screen.
    locked: bool,
    needs_password: bool,
    readiness: Readiness,
    unlock_error: bool,
    /// Takes the password without a word and stays locked.
    unlock_ignored: bool,
    typed: Vec<Option<Vec<u8>>>,
    space_watched: Vec<bool>,
    // What `sudo` was told: `None` for a no. And which of them gave up.
    sudo_listening: bool,
    sudo_answers: Vec<(usize, Option<Vec<u8>>)>,
    sudo_gone: Vec<usize>,
    // The place.
    trusted: bool,
    says_so: bool,
    heard: Vec<LockEvent>,
    // The vault.
    open: bool,
    refuses: bool,
    /// How often the person was asked who they are.
    asked: usize,
    reopen_fails: bool,
    password: Option<Vec<u8>>,
    // The camera and who is in front of it.
    camera_unasked: bool,
    camera_answer: Access,
    camera_error: bool,
    frozen: bool,
    frame: u64,
    opened: usize,
    cameras_on: usize,
    asked_for: Option<String>,
    gray: u8,
    people: Vec<(Rect, [f32; 3])>,
    pose: Pose,
    model: &'static str,
    // Liveness: of the scan's first watcher, and of any after it.
    verdict: Verdict,
    later_verdict: Verdict,
    watchers: usize,
    // Run once, in the middle of what the engine is doing.
    on_open: Option<Hook>,
    on_embed: Option<Hook>,
    on_password: Option<Hook>,
}

impl World {
    fn say(&self, event: LockEvent) {
        self.inbox.send(Message::Lock(event)).unwrap();
    }

    fn ask(&self, command: Command) {
        self.inbox.send(Message::Command(command)).unwrap();
    }
}

#[derive(Clone)]
struct Fake(Arc<Mutex<World>>);

impl Fake {
    fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }

    fn hook(&self, take: impl Fn(&mut World) -> Option<Hook>) {
        let mut world = self.world();
        if let Some(hook) = take(&mut world) {
            hook(&mut world);
        }
    }
}

impl Lock for Fake {
    fn watch(&self, _: Sender<LockEvent>) {}
    fn watch_space(&self, on: bool) {
        self.world().space_watched.push(on);
    }
    fn is_locked(&self) -> bool {
        self.world().locked
    }
    fn needs_password(&self) -> bool {
        self.world().needs_password
    }
    fn readiness(&self) -> Readiness {
        self.world().readiness
    }
    fn set_up(&self) -> Result<(), String> {
        Ok(())
    }
    fn tear_down(&self) -> Result<(), String> {
        Ok(())
    }
    fn unlock(&self, password: Option<&Secret>) -> Result<(), String> {
        let mut world = self.world();
        assert!(world.locked, "unlock called on an open screen");
        assert_eq!(world.cameras_on, 0, "the camera is still on");
        world.typed.push(password.map(|p| p.bytes().to_vec()));
        if world.unlock_error {
            return Err("wrong password".into());
        }
        world.locked = world.unlock_ignored;
        Ok(())
    }
}

impl Places for Fake {
    fn allow(&self) -> bool {
        self.world().trusted
    }
    fn say_so(&self) -> bool {
        self.world().says_so
    }
    fn heard(&self, event: LockEvent) {
        self.world().heard.push(event);
    }
}

impl Vault for Fake {
    fn is_open(&self) -> bool {
        self.world().open
    }
    fn open(&self, _: &str) -> Result<(), VaultError> {
        let mut world = self.world();
        if world.open {
            return Ok(());
        }
        world.asked += 1;
        if world.refuses {
            return Err(VaultError::Refused);
        }
        world.open = true;
        Ok(())
    }
    fn reopen(&self) -> Result<(), VaultError> {
        let mut world = self.world();
        if world.reopen_fails {
            return Err(VaultError::Other("no keychain".into()));
        }
        world.open = true;
        Ok(())
    }
    fn close(&self) {
        self.world().open = false;
    }
    fn seal(&self, bytes: &[u8]) -> Result<Vec<u8>, VaultError> {
        if !self.world().open {
            return Err(VaultError::Closed);
        }
        Ok([b"sealed".as_slice(), bytes].concat())
    }
    fn unseal(&self, sealed: &[u8]) -> Result<Secret, VaultError> {
        if !self.world().open {
            return Err(VaultError::Closed);
        }
        let plain = sealed
            .strip_prefix(b"sealed")
            .ok_or(VaultError::Unreadable)?;
        Ok(Secret::new(plain.to_vec()))
    }
    fn ask_for_password(&self) -> Option<Secret> {
        Some(Secret::new(b"new".to_vec()))
    }
    fn has_password(&self) -> bool {
        self.world().password.is_some()
    }
    fn save_password(&self, password: &Secret) -> Result<(), VaultError> {
        self.world().password = Some(password.bytes().to_vec());
        Ok(())
    }
    fn password(&self) -> Result<Secret, VaultError> {
        self.hook(|w| w.on_password.take());
        let password = self.world().password.clone();
        password.map(Secret::new).ok_or(VaultError::Closed)
    }
    fn clear(&self) -> Result<(), VaultError> {
        let mut world = self.world();
        world.password = None;
        world.open = false;
        Ok(())
    }
}

impl Vision for Fake {
    fn model(&self) -> &'static str {
        self.world().model
    }
    fn faces(&self, _: &Frame) -> Vec<Face> {
        let world = self.world();
        let face = |bounds: &Rect| Face {
            bounds: *bounds,
            score: 1.0,
            points: [(0.0, 0.0); 5],
            landmarks: None,
            pose: Some(world.pose),
            quality: Some(0.9),
        };
        world.people.iter().map(|p| face(&p.0)).collect()
    }
    fn embed(&self, _: &Frame, face: &Face) -> Option<Embedding> {
        self.hook(|w| w.on_embed.take());
        let world = self.world();
        let person = world.people.iter().find(|p| p.0 == face.bounds)?;
        Some(Embedding(person.1.to_vec()))
    }
}

struct FakeCamera(Fake);

impl Camera for FakeCamera {
    fn latest(&self) -> Option<Arc<Frame>> {
        let world = self.0.world();
        Some(Arc::new(Frame {
            id: world.frame,
            at: world.now,
            width: 640,
            height: 480,
            rgb: vec![world.gray; 640 * 480 * 3],
        }))
    }
}

impl Drop for FakeCamera {
    fn drop(&mut self) {
        self.0.world().cameras_on -= 1;
    }
}

struct FakeWatch(Fake, bool);

impl Watch for FakeWatch {
    fn observe(&mut self, _: &Frame, _: &Face) -> Verdict {
        let world = self.0.world();
        if self.1 {
            world.verdict
        } else {
            world.later_verdict
        }
    }
}

impl Clock for Fake {
    fn now(&self) -> Instant {
        self.world().now
    }
    fn wall(&self) -> SystemTime {
        self.world().wall
    }
}

/// A folder of its own, gone with the test.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("capsule-face-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn near(x: f32) -> Rect {
    Rect::new(x, 100.0, 200.0, 240.0)
}

fn settings() -> FaceSettings {
    FaceSettings {
        enabled: true,
        ..FaceSettings::default()
    }
}

/// An engine over the fakes, as one start of the app has it.
fn core(
    fake: &Fake,
    folder: &std::path::Path,
    events: Sender<PlatformEvent>,
    messages: Receiver<Message>,
) -> Core {
    let (vision, camera, watch) = (fake.clone(), fake.clone(), fake.clone());
    let (unasked, asks) = (fake.clone(), fake.clone());
    let parts = Parts {
        lock: Arc::new(fake.clone()),
        vault: Arc::new(fake.clone()),
        places: Arc::new(fake.clone()),
        vision: Box::new(move || Ok(Arc::new(vision.clone()))),
        camera: Box::new(move |id| {
            camera.hook(|w| w.on_open.take());
            let mut world = camera.world();
            world.asked_for = id.map(Into::into);
            if world.camera_error {
                return Err("no camera".into());
            }
            world.opened += 1;
            world.cameras_on += 1;
            world.watchers = 0;
            Ok(Box::new(FakeCamera(camera.clone())))
        }),
        camera_unasked: Box::new(move || unasked.world().camera_unasked),
        camera_access: Box::new(move || {
            let mut world = asks.world();
            world.camera_unasked = false;
            world.camera_answer
        }),
        liveness: Box::new(move |_| {
            let mut world = watch.world();
            world.watchers += 1;
            let first = world.watchers == 1;
            drop(world);
            Box::new(FakeWatch(watch.clone(), first))
        }),
        thresholds: Thresholds::default(),
        folder: folder.to_path_buf(),
        sudo: Arc::new(fake.clone()),
    };
    Core::new(
        parts,
        events,
        messages,
        Arc::default(),
        Box::new(fake.clone()),
    )
}

struct Rig {
    core: Core,
    fake: Fake,
    events: Receiver<PlatformEvent>,
    folder: Folder,
}

fn enroll_owner(folder: &Folder, fake: &Fake, model: &str) {
    let mut store = Store::new(&folder.0);
    store.load(fake);
    let sample = Sample {
        embedding: OWNER.to_vec(),
        pose: "center".into(),
        quality: None,
        at_ms: 0,
    };
    store
        .commit(fake, None, "Owner", model, vec![sample])
        .unwrap();
}

impl Rig {
    /// Set up, switched on, at an unlocked screen with the owner in view.
    fn new() -> Self {
        Self::with(settings())
    }

    fn with(settings: FaceSettings) -> Self {
        let (inbox, messages) = mpsc::channel();
        let (events, seen) = mpsc::channel();
        let fake = Fake(Arc::new(Mutex::new(World {
            now: Instant::now(),
            wall: SystemTime::now(),
            inbox,
            locked: false,
            needs_password: true,
            readiness: Readiness::Ready,
            unlock_error: false,
            unlock_ignored: false,
            typed: Vec::new(),
            space_watched: Vec::new(),
            sudo_listening: false,
            sudo_answers: Vec::new(),
            sudo_gone: Vec::new(),
            trusted: true,
            says_so: false,
            heard: Vec::new(),
            open: true,
            refuses: false,
            asked: 0,
            reopen_fails: false,
            password: Some(b"secret".to_vec()),
            camera_unasked: false,
            camera_answer: Access::Granted,
            camera_error: false,
            frozen: false,
            frame: 0,
            opened: 0,
            cameras_on: 0,
            asked_for: None,
            gray: 128,
            people: vec![(near(220.0), OWNER)],
            pose: Pose::default(),
            model: MODEL,
            verdict: Verdict::Confirmed(None),
            later_verdict: Verdict::Confirmed(None),
            watchers: 0,
            on_open: None,
            on_embed: None,
            on_password: None,
        })));
        let folder = Folder::new();
        enroll_owner(&folder, &fake, MODEL);
        let core = core(&fake, &folder.0, events, messages);
        let mut rig = Self {
            core,
            fake,
            events: seen,
            folder,
        };
        rig.send(Command::Settings(settings));
        rig
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.fake.world()
    }

    /// The app quits and starts again, with the vault closed.
    fn restart(&mut self, settings: FaceSettings) {
        let (inbox, messages) = mpsc::channel();
        let (events, seen) = mpsc::channel();
        {
            let mut world = self.world();
            world.inbox = inbox;
            world.open = false;
            world.asked = 0;
        }
        self.core = core(&self.fake, &self.folder.0, events, messages);
        self.events = seen;
        self.send(Command::Settings(settings));
        self.send(Command::Resume);
    }

    /// Set up by someone who was asked who they are.
    fn set_up() -> Self {
        let mut rig = Self::new();
        rig.send(Command::CloseVault);
        rig.send(Command::OpenVault);
        rig
    }

    fn used_file(&self) -> PathBuf {
        self.folder.0.join("used.sealed")
    }

    fn pass_days(&mut self, days: u64) {
        self.world().wall += Duration::from_secs(days * DAY);
        self.core.step();
    }

    fn send(&mut self, command: Command) {
        self.world().ask(command);
        self.core.step();
    }

    fn event(&mut self, event: LockEvent) {
        self.world().say(event);
        self.core.step();
    }

    /// Time passes, with a new picture every 50 ms.
    fn pass(&mut self, ms: u64) {
        for _ in 0..ms / 50 {
            {
                let mut world = self.world();
                world.now += Duration::from_millis(50);
                world.wall += Duration::from_millis(50);
                if !world.frozen {
                    world.frame += 1;
                }
            }
            self.core.step();
        }
    }

    fn lock(&mut self) {
        self.world().locked = true;
        self.event(LockEvent::Locked);
    }

    /// Locks, and waits until the camera is on.
    fn lock_and_look(&mut self) {
        self.lock();
        self.pass(650);
    }

    fn unlock_by_hand(&mut self) {
        self.world().locked = false;
        self.event(LockEvent::Unlocked);
        self.pass(400);
    }

    fn faces(&self) -> Vec<FaceScan> {
        self.events
            .try_iter()
            .filter_map(|e| match e {
                PlatformEvent::Face(face) => Some(face),
                _ => None,
            })
            .collect()
    }

    fn enrolling(&self) -> Vec<Option<Enrolling>> {
        self.events
            .try_iter()
            .filter_map(|e| match e {
                PlatformEvent::Enrolling(state) => Some(state),
                _ => None,
            })
            .collect()
    }

    fn typed(&self) -> usize {
        self.world().typed.len()
    }

    fn on(&self) -> bool {
        self.world().cameras_on == 1
    }

    fn status(&self) -> Status {
        lock_status(&self.core.status).clone()
    }

    /// Nobody to recognize yet, so a scan stays open.
    fn empty_room(&mut self) {
        self.world().people.clear();
    }

    fn owner_arrives(&mut self) {
        self.world().people = vec![(near(220.0), OWNER)];
    }

    fn file(&self) -> Vec<u8> {
        fs::read(self.folder.0.join("faces.sealed")).unwrap_or_default()
    }
}

#[test]
fn the_owner_is_let_in() {
    let mut rig = Rig::new();
    rig.lock_and_look();
    assert_eq!(rig.world().typed, [Some(b"secret".to_vec())]);
    assert!(!rig.on());
    rig.pass(2000);
    use FaceScan::*;
    assert_eq!(rig.faces(), [Waiting, Scanning, Unlocked, Hidden]);
}

#[test]
fn nobody_is_asked_who_they_are_behind_the_lock_screen() {
    let mut rig = Rig::new();
    rig.send(Command::CloseVault);
    rig.world().locked = true;
    rig.event(LockEvent::Locked);
    rig.send(Command::OpenVault);
    rig.pass(5000);
    assert!(!rig.status().vault_open);
    rig.world().locked = false;
    rig.event(LockEvent::Unlocked);
    rig.pass(1000);
    assert!(rig.status().vault_open);
}

#[test]
fn every_command_is_counted_and_saying_no_is_no_error() {
    let mut rig = Rig::new();
    let before = rig.status().answered;
    rig.send(Command::CloseVault);
    rig.world().refuses = true;
    rig.send(Command::OpenVault);
    rig.pass(20);
    let status = rig.status();
    assert_eq!(status.answered, before + 2);
    assert_eq!((status.vault_open, status.error), (false, None));
}

#[test]
fn a_password_that_the_lock_ignores_is_said_to_be_wrong() {
    let mut rig = Rig::new();
    rig.world().unlock_ignored = true;
    rig.lock_and_look();
    rig.pass(300);
    assert_eq!(rig.typed(), 1);
    rig.pass(2000);
    let faces = rig.faces();
    assert_eq!(faces.last(), Some(&FaceScan::Failed), "{faces:?}");
    assert!(rig.status().error.is_some());
    // Not typed again, however often someone looks.
    rig.event(LockEvent::Woke);
    rig.send(Command::ScanNow);
    rig.pass(10_000);
    assert_eq!(rig.typed(), 1);
}

#[test]
fn a_lock_that_needs_no_password_gets_none() {
    let mut rig = Rig::new();
    rig.world().needs_password = false;
    rig.world().password = None;
    rig.lock_and_look();
    assert_eq!(rig.world().typed, [None]);
}

#[test]
fn every_rule_alone_stops_an_unlock() {
    let breaks: [Break; 12] = [
        ("switched off", |r| {
            r.send(Command::Settings(FaceSettings::default()))
        }),
        ("vault closed", |r| r.world().open = false),
        ("identity off", |r| {
            let id = r.status().faces[0].id;
            r.send(Command::Enable { id, on: false });
        }),
        ("a stranger", |r| r.world().people[0].1 = STRANGER),
        ("too far away", |r| {
            r.world().people[0].0 = Rect::new(0.0, 0.0, 100.0, 120.0)
        }),
        ("not proven alive", |r| r.world().verdict = Verdict::Pending),
        ("a picture", |r| {
            r.world().verdict = Verdict::Denied(crate::liveness::Cue::Glare)
        }),
        ("no password", |r| r.world().password = None),
        ("no permission", |r| {
            r.world().readiness = Readiness::NeedsPermission
        }),
        ("nobody asked for the camera", |r| {
            r.world().camera_unasked = true
        }),
        ("another model", |r| r.world().model = "fake-2"),
        ("not a trusted place", |r| r.world().trusted = false),
    ];
    for (rule, break_it) in breaks {
        let mut rig = Rig::new();
        break_it(&mut rig);
        rig.lock_and_look();
        rig.pass(7000);
        assert_eq!(rig.typed(), 0, "{rule}");
        assert_eq!(rig.world().cameras_on, 0, "{rule}");
    }
}

#[test]
fn an_unlocked_screen_never_gets_a_camera() {
    let mut rig = Rig::new();
    for event in [LockEvent::Locked, LockEvent::Woke, LockEvent::Space] {
        rig.event(event);
        rig.pass(1000);
    }
    rig.send(Command::ScanNow);
    rig.pass(1000);
    assert_eq!(rig.world().opened, 0);
    assert_eq!(rig.faces(), []);
}

#[test]
fn the_screen_is_asked_again_during_the_scan_and_right_before() {
    // While the face is compared, and while the password is read.
    let hooks: [fn(&mut World); 2] = [
        |w| w.on_embed = Some(Box::new(|w| w.locked = false)),
        |w| w.on_password = Some(Box::new(|w| w.locked = false)),
    ];
    for hook in hooks {
        let mut rig = Rig::new();
        hook(&mut rig.world());
        rig.lock_and_look();
        rig.pass(1000);
        assert_eq!(rig.typed(), 0);
        assert!(!rig.on());
    }
}

#[test]
fn what_arrives_while_a_face_is_compared_is_heard_first() {
    let off = || Command::Settings(FaceSettings::default());
    let hooks: [Hook; 4] = [
        Box::new(move |w| w.ask(off())),
        Box::new(|w| w.ask(Command::CloseVault)),
        Box::new(|w| w.ask(Command::DeleteAll)),
        Box::new(|w| w.say(LockEvent::Unlocked)),
    ];
    for hook in hooks {
        let mut rig = Rig::new();
        rig.world().on_embed = Some(hook);
        rig.lock_and_look();
        assert_eq!(rig.typed(), 0);
        assert!(!rig.on());
    }
}

#[test]
fn an_overtaken_scan_does_nothing() {
    let mut rig = Rig::with(FaceSettings {
        on_space: true,
        ..settings()
    });
    // In the middle of comparing: the computer sleeps, and a new scan starts.
    rig.world().on_embed = Some(Box::new(|w| {
        w.say(LockEvent::Sleeping);
        w.say(LockEvent::Space);
    }));
    rig.lock();
    while rig.world().on_embed.is_some() {
        rig.pass(50);
    }
    assert_eq!(rig.typed(), 0);
    rig.pass(200);
    assert_eq!(rig.world().opened, 2);
    assert_eq!(rig.typed(), 1);
}

#[test]
fn a_camera_that_opens_too_late_is_dropped() {
    let mut rig = Rig::new();
    rig.world().on_open = Some(Box::new(|w| {
        w.locked = false;
        w.say(LockEvent::Unlocked);
    }));
    rig.lock_and_look();
    assert_eq!(rig.world().opened, 1);
    assert_eq!(rig.world().cameras_on, 0);
    assert_eq!(rig.typed(), 0);
}

#[test]
fn unlocking_and_locking_during_a_scan() {
    let mut rig = Rig::new();
    rig.empty_room();
    rig.lock_and_look();
    assert!(rig.on());
    rig.unlock_by_hand();
    assert!(!rig.on());
    assert_eq!(rig.faces().last(), Some(&FaceScan::Hidden));
    rig.owner_arrives();
    rig.pass(1000);
    assert_eq!(rig.typed(), 0);
    rig.lock_and_look();
    assert_eq!(rig.typed(), 1);
}

#[test]
fn the_screen_opening_without_a_word_turns_the_camera_off() {
    let mut rig = Rig::new();
    rig.empty_room();
    rig.lock_and_look();
    rig.world().locked = false;
    rig.pass(50);
    assert!(!rig.on());
}

#[test]
fn a_match_is_not_handed_to_the_next_face() {
    let mut rig = Rig::new();
    rig.world().verdict = Verdict::Pending;
    rig.lock_and_look();
    rig.pass(200);
    // The owner matched, someone else is proven alive.
    rig.world().people[0].1 = STRANGER;
    rig.world().verdict = Verdict::Confirmed(None);
    rig.pass(500);
    assert_eq!(rig.typed(), 0);
}

#[test]
fn proof_of_life_stays_with_the_face_that_gave_it() {
    // Elsewhere in the picture, or back after a while.
    for (from, to, gap) in [(0.0, 440.0, 0), (220.0, 220.0, 800)] {
        let mut rig = Rig::new();
        rig.world().people = vec![(near(from), STRANGER)];
        rig.world().later_verdict = Verdict::Pending;
        rig.lock_and_look();
        rig.empty_room();
        rig.pass(gap);
        rig.world().people = vec![(near(to), OWNER)];
        rig.pass(500);
        assert_eq!(rig.typed(), 0, "{to} {gap}");
        rig.world().later_verdict = Verdict::Confirmed(None);
        rig.pass(100);
        assert_eq!(rig.typed(), 1);
    }
}

#[test]
fn a_bystander_is_not_followed() {
    let mut rig = Rig::new();
    let bystander = (Rect::new(0.0, 0.0, 130.0, 150.0), STRANGER);
    rig.world().people.push(bystander);
    rig.lock_and_look();
    assert_eq!(rig.typed(), 1);
}

#[test]
fn a_wrong_face_has_two_seconds() {
    let mut rig = Rig::new();
    rig.world().people[0].1 = STRANGER;
    rig.lock_and_look();
    rig.pass(1500);
    assert!(rig.on());
    // Looking away starts the two seconds again.
    rig.empty_room();
    rig.pass(100);
    rig.world().people = vec![(near(220.0), STRANGER)];
    rig.pass(1900);
    assert!(rig.on());
    rig.faces();
    rig.pass(200);
    assert!(!rig.on());
    assert_eq!(rig.faces(), [FaceScan::Failed]);
    rig.pass(5000);
    assert_eq!(rig.faces(), [FaceScan::Waiting]);
    assert_eq!(rig.typed(), 0);
}

#[test]
fn a_picture_ends_the_scan_at_once() {
    let mut rig = Rig::new();
    rig.world().verdict = Verdict::Denied(crate::liveness::Cue::Device);
    rig.lock_and_look();
    assert!(!rig.on());
    assert_eq!(rig.faces().last(), Some(&FaceScan::Failed));
}

#[test]
fn liveness_switched_off_is_not_asked() {
    let mut rig = Rig::with(FaceSettings {
        liveness: FaceLiveness::Off,
        ..settings()
    });
    rig.world().verdict = Verdict::Denied(crate::liveness::Cue::Glare);
    rig.lock_and_look();
    assert_eq!(rig.typed(), 1);
}

#[test]
fn a_scan_is_as_long_as_the_settings_say_and_retries_once() {
    for retry_once in [false, true] {
        let mut rig = Rig::with(FaceSettings {
            retry_once,
            seconds: 3,
            ..settings()
        });
        rig.empty_room();
        rig.lock_and_look();
        rig.pass(2700);
        assert!(rig.on());
        rig.pass(300);
        assert!(!rig.on());
        rig.pass(20_000);
        assert!(!rig.on());
        assert_eq!(rig.world().opened, if retry_once { 2 } else { 1 });
    }
}

#[test]
fn a_failure_retries_once_after_it_has_been_shown() {
    let mut rig = Rig::with(FaceSettings {
        retry_once: true,
        ..settings()
    });
    rig.world().people[0].1 = STRANGER;
    rig.lock_and_look();
    rig.pass(2100);
    rig.pass(5400);
    assert_eq!(rig.world().opened, 1);
    rig.pass(600);
    assert_eq!(rig.world().opened, 2);
    rig.pass(20_000);
    assert_eq!(rig.world().opened, 2);
}

#[test]
fn a_camera_that_fails_or_is_unplugged() {
    let mut rig = Rig::new();
    rig.world().camera_error = true;
    rig.lock_and_look();
    assert_eq!(rig.faces(), [FaceScan::Waiting]);
    assert_eq!(rig.status().error.as_deref(), Some("no camera"));

    let mut rig = Rig::new();
    rig.empty_room();
    rig.lock_and_look();
    rig.world().frozen = true;
    rig.owner_arrives();
    rig.pass(3100);
    assert!(!rig.on());
    assert_eq!(rig.faces().last(), Some(&FaceScan::Waiting));
    assert_eq!(rig.typed(), 0);
}

#[test]
fn one_wake_is_one_scan() {
    let mut rig = Rig::new();
    rig.empty_room();
    rig.world().locked = true;
    for _ in 0..3 {
        rig.event(LockEvent::Woke);
        rig.pass(400);
    }
    assert_eq!(rig.world().opened, 1);
    // A second lock event on the same lock changes nothing.
    rig.event(LockEvent::Locked);
    rig.pass(1000);
    assert_eq!(rig.world().opened, 1);
    // Another wake, later, is another scan.
    rig.event(LockEvent::Woke);
    rig.pass(600);
    assert_eq!(rig.world().opened, 2);
}

#[test]
fn waking_from_sleep_scans_again_however_soon() {
    let mut rig = Rig::new();
    rig.empty_room();
    rig.lock_and_look();
    rig.event(LockEvent::Sleeping);
    assert!(!rig.on());
    rig.event(LockEvent::Locked);
    rig.pass(1000);
    assert!(!rig.on());
    rig.event(LockEvent::Woke);
    rig.pass(600);
    assert!(rig.on());
}

#[test]
fn a_trigger_that_is_off_leaves_the_pill_to_point_at() {
    let mut rig = Rig::with(FaceSettings {
        on_lock: false,
        ..settings()
    });
    rig.lock_and_look();
    assert_eq!(rig.world().opened, 0);
    assert_eq!(rig.faces(), [FaceScan::Waiting]);
    rig.send(Command::ScanNow);
    rig.pass(100);
    assert_eq!(rig.typed(), 1);
}

#[test]
fn pointing_does_nothing_when_switched_off_for_it() {
    let mut rig = Rig::with(FaceSettings {
        on_lock: false,
        retry_on_hover: false,
        ..settings()
    });
    rig.lock_and_look();
    rig.send(Command::ScanNow);
    rig.pass(500);
    assert_eq!(rig.world().opened, 0);
}

#[test]
fn space_scans_when_asked_for() {
    for on_space in [false, true] {
        let mut rig = Rig::with(FaceSettings {
            on_lock: false,
            on_space,
            ..settings()
        });
        rig.lock_and_look();
        rig.event(LockEvent::Space);
        rig.pass(100);
        assert_eq!(rig.typed(), usize::from(on_space));
    }
}

#[test]
fn the_space_bar_is_watched_only_while_it_is_of_use() {
    let on = FaceSettings {
        on_space: true,
        ..settings()
    };
    let mut rig = Rig::new();
    let last = |r: &Rig| r.world().space_watched.last().copied();
    assert_eq!(last(&rig), Some(false));
    rig.send(Command::Settings(on));
    assert_eq!(last(&rig), Some(true));
    let id = rig.status().faces[0].id;
    rig.send(Command::Enable { id, on: false });
    assert_eq!(last(&rig), Some(false));
    rig.send(Command::Enable { id, on: true });
    assert_eq!(last(&rig), Some(true));
    rig.send(Command::Delete(id));
    assert_eq!(last(&rig), Some(false));
    rig.send(Command::Settings(FaceSettings {
        enabled: false,
        ..on
    }));
    assert_eq!(last(&rig), Some(false));
}

#[test]
fn a_hidden_style_unlocks_without_a_word() {
    let mut rig = Rig::with(FaceSettings {
        style: FaceStyle::Hidden,
        ..settings()
    });
    rig.lock_and_look();
    rig.pass(3000);
    assert_eq!(rig.typed(), 1);
    assert_eq!(rig.faces(), []);
}

#[test]
fn a_password_is_typed_only_once() {
    let mut rig = Rig::with(FaceSettings {
        retry_once: true,
        on_space: true,
        ..settings()
    });
    rig.world().unlock_error = true;
    rig.lock_and_look();
    assert_eq!(rig.faces().last(), Some(&FaceScan::Failed));
    rig.pass(6000);
    for event in [LockEvent::Woke, LockEvent::Locked, LockEvent::Space] {
        rig.event(event);
        rig.pass(3000);
        rig.send(Command::ScanNow);
        rig.pass(500);
    }
    assert_eq!(rig.typed(), 1);
    rig.unlock_by_hand();
    rig.lock_and_look();
    assert_eq!(rig.typed(), 2);
}

#[test]
fn an_unused_vault_closes() {
    let mut rig = Rig::new();
    rig.world().wall += Duration::from_secs(31 * 24 * 60 * 60);
    rig.lock_and_look();
    assert!(!rig.world().open);
    assert_eq!(rig.world().opened, 0);

    let mut rig = Rig::with(FaceSettings {
        idle_days: 0,
        ..settings()
    });
    rig.world().wall += Duration::from_secs(365 * 24 * 60 * 60);
    rig.lock_and_look();
    assert_eq!(rig.typed(), 1);
}

#[test]
fn an_unreadable_file_is_left_alone() {
    let mut rig = Rig::new();
    fs::write(rig.folder.0.join("faces.sealed"), b"garbage").unwrap();
    rig.send(Command::CloseVault);
    rig.send(Command::OpenVault);
    assert_eq!(rig.status().missing, [Missing::Unreadable]);
    rig.send(Command::Enroll {
        name: "Other".into(),
        replace: None,
    });
    rig.send(Command::Delete(1));
    rig.lock_and_look();
    assert_eq!(rig.world().opened, 0);
    assert_eq!(rig.file(), b"garbage");
    // Deleting everything is the way out.
    rig.unlock_by_hand();
    rig.send(Command::DeleteAll);
    assert_eq!(rig.status().missing, [Missing::Face]);
}

#[test]
fn status_names_the_faces_only_while_the_vault_is_open() {
    let mut rig = Rig::new();
    assert_eq!(rig.status().missing, []);
    assert_eq!(rig.status().faces[0].name, "Owner");
    rig.send(Command::CloseVault);
    assert_eq!(rig.status().missing, [Missing::Vault]);
    assert_eq!(rig.status().faces, []);
    rig.send(Command::Reset);
    assert_eq!(rig.status().missing, [Missing::Vault, Missing::Password]);
    assert_eq!(rig.file(), b"");
    rig.send(Command::SetPassword);
    assert_eq!(rig.status().missing, [Missing::Face]);
}

#[test]
fn strictness_picks_the_threshold() {
    // 0.64 from the owner's face.
    let like = [0.64, (1.0f32 - 0.64 * 0.64).sqrt(), 0.0];
    for (matching, lets_in) in [(FaceMatch::Standard, 1), (FaceMatch::Strict, 0)] {
        let mut rig = Rig::with(FaceSettings {
            matching,
            ..settings()
        });
        rig.world().people[0].1 = like;
        rig.lock_and_look();
        assert_eq!(rig.typed(), lets_in);
    }
}

/// Holds the head still where the ring's `direction` is.
fn turn(rig: &mut Rig, direction: Option<usize>) {
    rig.world().pose = direction.map_or_else(Pose::default, |d| {
        let angle = d as f32 * std::f32::consts::FRAC_PI_4;
        Pose {
            yaw: -angle.sin() * 0.4,
            pitch: -angle.cos() * 0.35,
            roll: 0.0,
        }
    });
    rig.pass(2000);
}

#[test]
fn a_whole_enrollment() {
    let mut rig = Rig::new();
    rig.send(Command::Enroll {
        name: " Sam ".into(),
        replace: None,
    });
    assert!(rig.on());
    assert!(rig.status().enrolling);
    turn(&mut rig, None);
    turn(&mut rig, None);
    for direction in 0..8 {
        turn(&mut rig, Some(direction));
    }
    assert!(!rig.on());
    rig.pass(2000);
    let states = rig.enrolling();
    let last = states[states.len() - 2].as_ref().unwrap();
    assert_eq!(last.hint, capsule_core::FaceHint::Done);
    assert_eq!(last.directions, [true; 8]);
    assert!(states.last().unwrap().is_none());
    let names: Vec<_> = rig.status().faces.iter().map(|f| f.name.clone()).collect();
    assert_eq!(names, ["Owner", "Sam"]);

    // Learning a face again replaces it, under a new name if wanted.
    let id = rig.status().faces[1].id;
    rig.send(Command::Enroll {
        name: "owner".into(),
        replace: Some(id),
    });
    assert!(!rig.on(), "the name is taken");
    rig.send(Command::Enroll {
        name: "Sam B".into(),
        replace: Some(id),
    });
    turn(&mut rig, None);
    turn(&mut rig, None);
    for direction in 0..8 {
        turn(&mut rig, Some(direction));
    }
    assert_eq!(rig.status().faces.len(), 2);
    assert_eq!(rig.status().faces[1].name, "Sam B");
}

#[test]
fn an_enrollment_that_ends_early_saves_nothing() {
    let ends: [fn(&mut Rig); 4] = [
        |r| r.send(Command::CancelEnroll),
        |r| {
            r.lock();
        },
        |r| r.event(LockEvent::Sleeping),
        |r| {
            r.world().frozen = true;
            r.pass(5100);
        },
    ];
    for end in ends {
        let mut rig = Rig::new();
        rig.send(Command::Enroll {
            name: "Sam".into(),
            replace: None,
        });
        let before = rig.file();
        turn(&mut rig, None);
        end(&mut rig);
        assert_eq!(rig.world().cameras_on, 0);
        assert_eq!(rig.enrolling().last(), Some(&None));
        assert_eq!(rig.file(), before);
    }
}

#[test]
fn nobody_enrolls_without_proving_who_they_are() {
    let mut rig = Rig::new();
    rig.world().open = false;
    rig.world().refuses = true;
    rig.send(Command::Enroll {
        name: "Sam".into(),
        replace: None,
    });
    assert_eq!(rig.world().opened, 0);
}

#[test]
fn a_locked_screen_does_not_enroll() {
    let mut rig = Rig::new();
    rig.world().locked = true;
    rig.send(Command::Enroll {
        name: "Sam".into(),
        replace: None,
    });
    assert_eq!(rig.world().opened, 0);
}

#[test]
fn leaving_a_trusted_place_during_a_scan_ends_it() {
    let mut rig = Rig::new();
    // While the face is compared, and nobody said that the place changed.
    rig.world().on_embed = Some(Box::new(|w| w.trusted = false));
    rig.lock_and_look();
    rig.pass(2000);
    assert_eq!(rig.typed(), 0);
    assert!(!rig.on());

    let mut rig = Rig::new();
    rig.empty_room();
    rig.lock_and_look();
    assert!(rig.on());
    rig.world().trusted = false;
    rig.send(Command::PlacesChanged);
    assert!(!rig.on());
    assert_eq!(rig.faces().last(), Some(&FaceScan::Hidden));
    assert!(rig.status().paused);
}

#[test]
fn coming_to_a_trusted_place_while_locked_scans() {
    let mut rig = Rig::new();
    rig.world().trusted = false;
    rig.send(Command::PlacesChanged);
    rig.lock();
    rig.pass(2000);
    assert_eq!(rig.world().opened, 0);
    assert_eq!(rig.faces(), []);
    rig.world().trusted = true;
    rig.send(Command::PlacesChanged);
    rig.pass(1000);
    assert_eq!(rig.typed(), 1);
    assert!(!rig.status().paused);
}

#[test]
fn an_untrusted_place_is_shown_only_when_asked_for() {
    let mut rig = Rig::new();
    rig.world().trusted = false;
    rig.world().says_so = true;
    rig.send(Command::PlacesChanged);
    rig.lock();
    rig.pass(700);
    assert_eq!(rig.faces(), [FaceScan::Away]);
    rig.pass(3000);
    assert_eq!(rig.faces(), [FaceScan::Waiting]);
    // Pointing at it says it again, and never scans.
    rig.send(Command::ScanNow);
    assert_eq!(rig.faces(), [FaceScan::Away]);
    assert_eq!(rig.world().opened, 0);
    rig.unlock_by_hand();
    assert_eq!(rig.faces(), [FaceScan::Hidden]);
}

#[test]
fn the_place_hears_about_locking_and_sleep() {
    let mut rig = Rig::new();
    rig.lock();
    rig.event(LockEvent::Sleeping);
    rig.event(LockEvent::Woke);
    assert_eq!(
        rig.world().heard,
        [LockEvent::Locked, LockEvent::Sleeping, LockEvent::Woke]
    );
}

fn lights(rig: &Rig) -> Vec<bool> {
    let light = |e| match e {
        PlatformEvent::EdgeLight(on) => Some(on),
        _ => None,
    };
    rig.events.try_iter().filter_map(light).collect()
}

#[test]
fn a_dark_room_lights_the_screen_until_the_scan_ends() {
    let mut rig = Rig::new();
    rig.empty_room();
    rig.lock_and_look();
    rig.pass(2000);
    assert!(lights(&rig).is_empty(), "bright enough");
    rig.unlock_by_hand();

    rig.world().gray = 10;
    rig.lock_and_look();
    rig.pass(1000);
    assert!(lights(&rig).is_empty());
    rig.pass(700);
    assert_eq!(lights(&rig), [true]);
    // Too bright now, and still on.
    rig.world().gray = 200;
    rig.pass(1000);
    assert!(lights(&rig).is_empty());
    rig.owner_arrives();
    rig.pass(300);
    assert_eq!(rig.typed(), 1);
    assert_eq!(lights(&rig), [false]);
}

#[test]
fn the_screen_stays_dark_when_the_edge_light_is_off() {
    let mut rig = Rig::with(FaceSettings {
        edge_light: false,
        ..settings()
    });
    rig.world().gray = 0;
    rig.empty_room();
    rig.lock_and_look();
    rig.pass(3000);
    assert!(lights(&rig).is_empty());
}

#[test]
fn the_chosen_camera_is_the_one_that_opens() {
    let mut rig = Rig::new();
    rig.send(Command::Camera(Some("desk".into())));
    rig.lock_and_look();
    assert_eq!(rig.world().asked_for.as_deref(), Some("desk"));
}

#[test]
fn how_near_someone_has_to_be_is_a_setting() {
    let far = Rect::new(280.0, 200.0, 90.0, 110.0);
    for (distance, typed) in [
        (capsule_core::FaceDistance::Standard, 0),
        (capsule_core::FaceDistance::Farther, 1),
    ] {
        let mut rig = Rig::with(FaceSettings {
            distance,
            ..settings()
        });
        rig.world().people = vec![(far, OWNER)];
        rig.lock_and_look();
        rig.pass(500);
        assert_eq!(rig.typed(), typed, "{distance:?}");
    }
}

#[test]
fn a_face_can_be_renamed_but_not_to_a_name_in_use() {
    let mut rig = Rig::new();
    let id = rig.status().faces[0].id;
    rig.send(Command::Rename {
        id,
        name: "  Sam ".into(),
    });
    assert_eq!(rig.status().faces[0].name, "Sam");
    rig.send(Command::Rename {
        id,
        name: " ".into(),
    });
    assert_eq!(rig.status().faces[0].name, "Sam");
    assert!(rig.status().error.is_some());
}

#[test]
fn the_camera_can_be_asked_for_without_learning_a_face() {
    for answer in [Access::Granted, Access::Denied] {
        let mut rig = Rig::new();
        rig.world().camera_unasked = true;
        rig.world().camera_answer = answer;
        rig.send(Command::Settings(settings()));
        assert_eq!(rig.status().missing, [Missing::Camera]);
        rig.send(Command::AskForCamera);
        assert!(rig.status().missing.is_empty());
        let refused = answer != Access::Granted;
        assert_eq!(rig.status().error.is_some(), refused);
        assert_eq!(rig.world().cameras_on, 0);
    }
}

#[test]
fn a_permission_given_in_the_settings_is_noticed() {
    let mut rig = Rig::new();
    rig.world().readiness = Readiness::NeedsPermission;
    rig.send(Command::Settings(settings()));
    assert!(rig.status().missing.contains(&Missing::Permission));
    let _ = rig.events.try_iter().count();
    rig.world().readiness = Readiness::Ready;
    rig.pass(2100);
    assert!(rig.status().missing.is_empty());
    assert_eq!(
        rig.events.try_iter().last(),
        Some(PlatformEvent::FaceChanged)
    );
}

#[test]
fn a_start_after_a_recent_use_asks_nothing() {
    let mut rig = Rig::set_up();
    rig.restart(settings());
    assert_eq!(rig.world().asked, 0);
    assert!(rig.status().vault_open);
    assert_eq!(rig.status().missing, []);
    rig.lock_and_look();
    assert_eq!(rig.typed(), 1);
}

#[test]
fn a_start_asks_without_a_time_it_can_trust() {
    let cases: [Break; 5] = [
        ("never kept", |r| fs::remove_file(r.used_file()).unwrap()),
        ("unreadable", |r| {
            fs::write(r.used_file(), b"garbage").unwrap()
        }),
        ("too old", |r| {
            r.world().wall += Duration::from_secs(30 * DAY)
        }),
        ("from the future", |r| {
            r.world().wall -= Duration::from_secs(2 * DAY)
        }),
        ("the key does not load", |r| r.world().reopen_fails = true),
    ];
    for (case, break_it) in cases {
        let mut rig = Rig::set_up();
        break_it(&mut rig);
        rig.world().refuses = true;
        rig.restart(settings());
        assert_eq!(rig.world().asked, 1, "{case}");
        assert!(!rig.status().vault_open, "{case}");
    }
}

#[test]
fn a_clock_set_back_a_little_is_forgiven() {
    let mut rig = Rig::set_up();
    rig.world().wall -= Duration::from_secs(DAY / 2);
    rig.restart(settings());
    assert_eq!(rig.world().asked, 0);
    assert!(rig.status().vault_open);
}

#[test]
fn days_without_an_unlock_count_across_starts() {
    let mut rig = Rig::set_up();
    rig.pass_days(29);
    rig.restart(settings());
    assert_eq!(rig.world().asked, 0);
    rig.pass_days(2);
    assert!(!rig.world().open);
    assert!(!rig.used_file().exists());
}

#[test]
fn an_unlock_starts_the_count_again() {
    let mut rig = Rig::set_up();
    rig.pass_days(20);
    rig.lock_and_look();
    assert_eq!(rig.typed(), 1);
    rig.unlock_by_hand();
    rig.pass_days(20);
    rig.restart(settings());
    assert_eq!(rig.world().asked, 0);
    assert!(rig.status().vault_open);
}

#[test]
fn with_no_limit_only_the_file_must_be_there() {
    let forever = FaceSettings {
        idle_days: 0,
        ..settings()
    };
    let mut rig = Rig::set_up();
    rig.world().wall += Duration::from_secs(365 * DAY);
    rig.restart(forever);
    assert_eq!(rig.world().asked, 0);
    assert!(rig.status().vault_open);
    fs::remove_file(rig.used_file()).unwrap();
    rig.restart(forever);
    assert_eq!(rig.world().asked, 1);
}

#[test]
fn switching_off_and_resetting_forget_the_last_use() {
    for command in [Command::CloseVault, Command::Reset] {
        let mut rig = Rig::set_up();
        assert!(rig.used_file().exists());
        rig.send(command);
        assert!(!rig.used_file().exists());
        rig.restart(settings());
        assert_eq!(rig.world().asked, 1);
    }
}

#[test]
fn a_start_behind_the_lock_screen_opens_quietly_or_asks_afterwards() {
    let mut rig = Rig::set_up();
    rig.world().locked = true;
    rig.restart(settings());
    assert!(rig.status().vault_open);
    assert_eq!(rig.world().asked, 0);

    fs::remove_file(rig.used_file()).unwrap();
    rig.restart(settings());
    rig.pass(2000);
    assert_eq!(rig.world().asked, 0);
    assert!(!rig.status().vault_open);
    rig.unlock_by_hand();
    rig.pass(1000);
    assert_eq!(rig.world().asked, 1);
    assert!(rig.status().vault_open);
}
