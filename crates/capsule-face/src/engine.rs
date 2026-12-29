// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Decides. Connects the camera, the models, the liveness cues, the lock, and
//! the vault, on a thread of its own. Nothing else calls [`Lock::unlock`].
//!
//! Everything happens in [`Core::step`], one frame at a time, with the inbox
//! read in between: whatever arrives while a camera opens or a face is compared
//! is heard before anything comes of it.

use crate::{
    camera::{self, Access, Camera},
    enroll::{self, Guide, Seen},
    light::{self, Decider},
    liveness::{Liveness, Verdict},
    lock::{self, Lock, LockEvent, Readiness},
    places::Monitor,
    store::Store,
    vault::{self, Vault, VaultError},
    vision::{self, Vision},
    Face, Frame, Point,
};
use capsule_core::{FaceLiveness, FaceMatch, FaceScan, FaceSettings, FaceStyle, PlatformEvent};
use std::{
    path::PathBuf,
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

/// The system's idea of "locked" can lag its own announcement.
const SETTLE: Duration = Duration::from_millis(300);
/// Lets the lock screen finish appearing.
const ARM_DELAY: Duration = Duration::from_millis(250);
/// One lid opening sends several wake signals. All within this are one.
const WAKE_BURST: Duration = Duration::from_secs(2);
/// People often wake a computer while still looking elsewhere.
const WRONG_FACE_GRACE: Duration = Duration::from_secs(2);
const SUCCESS_HOLD: Duration = Duration::from_millis(1700);
const FAILURE_HOLD: Duration = Duration::from_secs(5);
/// The time the pill takes to close.
const COLLAPSE: Duration = Duration::from_millis(700);
const HIDDEN_RETRY: Duration = Duration::from_secs(1);
/// How long the lock screen says that this is not a trusted place.
const AWAY_HOLD: Duration = Duration::from_secs(3);
/// Something allowed in the system's settings is noticed within this.
const RECHECK: Duration = Duration::from_secs(2);
/// A camera that shows nothing new for this long is gone.
const STALL: Duration = Duration::from_secs(3);
const ENROLL_STALL: Duration = Duration::from_secs(5);
/// Nobody is there: an enrollment does not leave the camera on for ever.
const ENROLL_GIVE_UP: Duration = Duration::from_secs(90);
const ENROLLED_HOLD: Duration = Duration::from_millis(1500);
/// How far a face may move between frames and still be the same one.
const SAME_PLACE: f32 = 0.3;
/// A face that was away longer has to prove again that it is alive.
const PROOF_GAP: Duration = Duration::from_millis(500);

const FRAME_POLL: Duration = Duration::from_millis(15);
const LOCK_POLL: Duration = Duration::from_millis(500);
const IDLE_POLL: Duration = Duration::from_secs(60);
/// How far in the future the last use may seem, after the clock was set back.
const CLOCK_DRIFT: Duration = Duration::from_secs(24 * 60 * 60);

mod sudo;
use sudo::Question;
pub use sudo::{Sudo, SudoCaller, SudoRequest};

/// How alike two faces must be, for each [`FaceMatch`].
#[derive(Debug, Clone, Copy)]
pub struct Thresholds {
    pub relaxed: f32,
    pub standard: f32,
    pub strict: f32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            relaxed: vision::threshold(FaceMatch::Relaxed),
            standard: vision::threshold(FaceMatch::Standard),
            strict: vision::threshold(FaceMatch::Strict),
        }
    }
}

impl Thresholds {
    fn of(&self, matching: FaceMatch) -> f32 {
        match matching {
            FaceMatch::Relaxed => self.relaxed,
            FaceMatch::Standard => self.standard,
            FaceMatch::Strict => self.strict,
        }
    }
}

/// What watches one scan for signs of a picture. [`Liveness`], or a fake.
pub trait Watch {
    fn observe(&mut self, frame: &Frame, face: &Face) -> Verdict;
}

impl Watch for Liveness {
    fn observe(&mut self, frame: &Frame, face: &Face) -> Verdict {
        Liveness::observe(self, frame, face)
    }
}

/// Where the face unlock may work. [`Monitor`], or a fake.
pub trait Places: Send + Sync {
    fn allow(&self) -> bool;
    /// Whether to say so on the lock screen when they do not.
    fn say_so(&self) -> bool;
    /// What the lock reports, so that an answer from before a sleep is not
    /// taken for one from after it.
    fn heard(&self, event: LockEvent);
}

impl Places for Monitor {
    fn allow(&self) -> bool {
        self.allows_unlock()
    }

    fn say_so(&self) -> bool {
        self.choices().is_some_and(|choices| choices.show_notice)
    }

    fn heard(&self, event: LockEvent) {
        match event {
            LockEvent::Sleeping => self.sleeping(),
            LockEvent::Woke => self.woke(),
            LockEvent::Locked => self.refresh(),
            LockEvent::Unlocked | LockEvent::Space => {}
        }
    }
}

/// Opens the camera with this id, or the best one.
pub type OpenCamera = Box<dyn FnMut(Option<&str>) -> Result<Box<dyn Camera>, String> + Send>;
pub type LoadVision = Box<dyn FnMut() -> Result<Arc<dyn Vision>, String> + Send>;

/// Everything the engine works with.
pub struct Parts {
    pub lock: Arc<dyn Lock>,
    pub vault: Arc<dyn Vault>,
    pub places: Arc<dyn Places>,
    /// Called on the engine's thread, the first time the models are needed.
    pub vision: LoadVision,
    pub camera: OpenCamera,
    /// Whether the system still has to ask the person for the camera, which it
    /// cannot do on the lock screen.
    pub camera_unasked: Box<dyn FnMut() -> bool + Send>,
    /// Asks for the camera if nobody has been asked. Never for a scan.
    pub camera_access: Box<dyn FnMut() -> Access + Send>,
    pub liveness: Box<dyn FnMut(bool) -> Box<dyn Watch> + Send>,
    pub thresholds: Thresholds,
    /// Where the enrolled faces are kept.
    pub folder: PathBuf,
    /// Where `sudo` asks to be let through.
    pub sudo: Arc<dyn Sudo>,
}

impl Parts {
    pub fn system(folder: PathBuf, places: Arc<dyn Places>) -> Self {
        Self {
            lock: lock::system(),
            vault: vault::system(),
            places,
            vision: Box::new(vision::load),
            camera: Box::new(camera::open),
            camera_unasked: Box::new(|| camera::access() == Access::Unknown),
            camera_access: Box::new(|| match camera::access() {
                Access::Unknown => camera::ask_for_access(),
                access => access,
            }),
            liveness: Box::new(|thorough| Box::new(Liveness::new(thorough))),
            thresholds: Thresholds::default(),
            sudo: sudo::system(&folder),
            folder,
        }
    }
}

/// What the app asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// The first one too: until it arrives the feature is off.
    Settings(FaceSettings),
    /// The one to use from now on, by its id. `None` for the best one.
    Camera(Option<String>),
    /// The places may allow something else now.
    PlacesChanged,
    /// Something may have been installed or allowed.
    LookAgain,
    /// Someone pointed at the pill on the lock screen.
    ScanNow,
    /// Learns a face, or learns the one with `replace` again.
    Enroll {
        name: String,
        replace: Option<u64>,
    },
    CancelEnroll,
    /// Uses a face, or stops using it.
    Enable {
        id: u64,
        on: bool,
    },
    Rename {
        id: u64,
        name: String,
    },
    Delete(u64),
    DeleteAll,
    /// Deletes the faces, the password, and the vault's key.
    Reset,
    /// Asks for the login password with a dialog, and keeps it.
    SetPassword,
    /// Has the system ask for the camera.
    AskForCamera,
    /// At the start: opens the vault without a question if it was used lately,
    /// and does what [`Command::OpenVault`] does if not.
    Resume,
    /// Asks the person to prove who they are, once the screen is not locked.
    OpenVault,
    CloseVault,
    /// The person allowed what `sudo` asks: look for their face.
    AllowSudo,
    DeclineSudo,
}

/// Something between the face unlock and working.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// The models did not load.
    Models,
    /// Allow it in the system's settings.
    Permission,
    /// The system has not asked for the camera yet, or asks again because it
    /// takes the app for another one.
    Camera,
    /// The lock screen needs a part installed.
    Setup,
    /// This system cannot do it.
    Unsupported,
    /// The vault is closed: prove who you are.
    Vault,
    Password,
    /// The faces file is damaged. Only deleting it helps.
    Unreadable,
    /// No face that is switched on.
    Face,
    /// The faces were learned by another model: enroll again.
    NewEnrollment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enrolled {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    /// Made by another model, so it matches nothing until enrolled again.
    pub stale: bool,
}

/// What the app's menu shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// Empty when ready.
    pub missing: Vec<Missing>,
    /// Known only while the vault is open.
    pub faces: Vec<Enrolled>,
    pub vault_open: bool,
    /// Switched on, but not at a trusted place.
    pub paused: bool,
    pub enrolling: bool,
    /// What went wrong last, in words for a person.
    pub error: Option<String>,
    /// How many commands have been carried out, or for [`Command::Enroll`],
    /// begun.
    pub answered: u64,
}

enum Message {
    Command(Command),
    Lock(LockEvent),
    Sudo(SudoRequest),
    Shutdown,
}

pub struct Engine {
    inbox: Sender<Message>,
    status: Arc<Mutex<Status>>,
}

impl Engine {
    pub fn spawn(parts: Parts, events: Sender<PlatformEvent>) -> Engine {
        let (inbox, messages) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let (locks, lock_events) = mpsc::channel();
        parts.lock.watch(locks);
        let asked = inbox.clone();
        parts.sudo.watch(Box::new(move |request| {
            // When the thread is gone, dropping the request says no.
            let _ = asked.send(Message::Sudo(request));
        }));
        let forward = inbox.clone();
        let shared = status.clone();
        let spawned = thread::Builder::new()
            .name("face-lock-events".into())
            .spawn(move || {
                for event in lock_events {
                    if forward.send(Message::Lock(event)).is_err() {
                        break;
                    }
                }
            })
            .and_then(|_| {
                thread::Builder::new().name("face".into()).spawn(move || {
                    Core::new(parts, events, messages, shared, Box::new(SystemClock)).run();
                })
            });
        if let Err(e) = spawned {
            log::error!("cannot start the face unlock: {e}");
        }
        Engine { inbox, status }
    }

    pub fn send(&self, command: Command) {
        // Fails only when the thread is gone, and then nothing unlocks.
        let _ = self.inbox.send(Message::Command(command));
    }

    pub fn status(&self) -> Status {
        lock_status(&self.status).clone()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Not joined: a system dialog may be holding the thread.
        let _ = self.inbox.send(Message::Shutdown);
    }
}

fn lock_status(status: &Mutex<Status>) -> MutexGuard<'_, Status> {
    status.lock().unwrap_or_else(PoisonError::into_inner)
}

trait Clock {
    fn now(&self) -> Instant;
    /// Counts the time asleep too, which `Instant` does not everywhere.
    fn wall(&self) -> SystemTime;
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// What a match is for.
#[derive(Clone, Copy, PartialEq)]
enum Purpose {
    /// Unlocking the lock screen.
    Lock,
    /// Answering `sudo`, on an unlocked screen.
    Sudo,
}

struct Scan {
    purpose: Purpose,
    /// Tells this scan from any that replaced it.
    generation: u64,
    /// `None` until it has been opened. Dropping the scan turns it off.
    camera: Option<Box<dyn Camera>>,
    deadline: Instant,
    frame: Option<u64>,
    framed: Instant,
    /// Where the face was, as shares of the frame.
    place: Option<Point>,
    placed: Instant,
    wrong_since: Option<Instant>,
    /// Sees every frame of the scan, so evidence of a fake adds up.
    deny: Option<Box<dyn Watch>>,
    /// Watches only the face that is there now, once the first one left.
    proof: Option<Box<dyn Watch>>,
    alive: bool,
    light: Option<Decider>,
}

impl Scan {
    /// Only asks for a scan: the camera opens on the next step.
    fn new(purpose: Purpose, generation: u64, now: Instant) -> Self {
        Self {
            purpose,
            generation,
            camera: None,
            deadline: now,
            frame: None,
            framed: now,
            place: None,
            placed: now,
            wrong_since: None,
            deny: None,
            proof: None,
            alive: false,
            light: None,
        }
    }
}

struct Enrollment {
    generation: u64,
    camera: Option<Box<dyn Camera>>,
    guide: Guide,
    name: String,
    replace: Option<u64>,
    frame: Option<u64>,
    framed: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum Failure {
    WrongFace,
    Fake,
    NobodyFound,
}

/// What to bring onto the lock screen.
#[derive(Clone, Copy, PartialEq)]
enum Arm {
    Scan,
    /// A closed pill that waits to be pointed at.
    Closed,
    /// That this is not a trusted place.
    Away,
}

struct Core {
    parts: Parts,
    events: Sender<PlatformEvent>,
    inbox: Receiver<Message>,
    status: Arc<Mutex<Status>>,
    clock: Box<dyn Clock>,
    settings: FaceSettings,
    camera: Option<String>,
    vision: Option<Arc<dyn Vision>>,
    store: Store,
    /// What the island is doing, whether or not it is told.
    phase: FaceScan,
    sent: FaceScan,
    /// The pill is on the lock screen.
    armed: bool,
    /// And only there to say that this is not a trusted place.
    away: bool,
    /// What the places said last.
    allowed: bool,
    /// This lock, or this wake, has had its turn.
    handled: bool,
    retried: bool,
    /// The password has been typed: not again until the screen was unlocked.
    spent: bool,
    sleeping: bool,
    /// What the lock was last told about the space bar.
    space_watched: Option<bool>,
    last_armed: Option<Instant>,
    settle: Option<(Instant, LockEvent)>,
    /// The last reason there was to scan.
    trigger: Option<LockEvent>,
    arm_at: Option<(Instant, Arm)>,
    hold_until: Option<Instant>,
    retry_at: Option<Instant>,
    enrolled_until: Option<Instant>,
    recheck_at: Option<Instant>,
    scan: Option<Scan>,
    /// What `sudo` is asking, or how it was just answered.
    question: Option<Question>,
    /// When a question was last taken back unanswered.
    withdrawn: Option<Instant>,
    /// The edges of the screen are lit.
    lit: bool,
    enrollment: Option<Enrollment>,
    generation: u64,
    /// When the vault was last put to use.
    used: Option<SystemTime>,
    /// To ask for the vault when the screen is unlocked.
    open_later: bool,
    error: Option<String>,
    answered: u64,
    changed: bool,
    stopped: bool,
}

impl Core {
    fn new(
        parts: Parts,
        events: Sender<PlatformEvent>,
        inbox: Receiver<Message>,
        status: Arc<Mutex<Status>>,
        clock: Box<dyn Clock>,
    ) -> Self {
        let store = Store::new(&parts.folder);
        let allowed = parts.places.allow();
        Self {
            parts,
            events,
            inbox,
            status,
            clock,
            settings: FaceSettings::default(),
            camera: None,
            vision: None,
            store,
            phase: FaceScan::Hidden,
            sent: FaceScan::Hidden,
            armed: false,
            away: false,
            allowed,
            handled: false,
            retried: false,
            spent: false,
            sleeping: false,
            space_watched: None,
            last_armed: None,
            settle: None,
            trigger: None,
            arm_at: None,
            hold_until: None,
            retry_at: None,
            enrolled_until: None,
            recheck_at: None,
            scan: None,
            question: None,
            withdrawn: None,
            lit: false,
            enrollment: None,
            generation: 0,
            used: None,
            open_later: false,
            error: None,
            answered: 0,
            changed: true,
            stopped: false,
        }
    }

    fn run(mut self) {
        while !self.stopped {
            self.step();
            let message = match self.wait() {
                Some(wait) => self.inbox.recv_timeout(wait),
                None => self
                    .inbox
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
            };
            match message {
                Ok(message) => self.handle(message),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn step(&mut self) {
        self.drain();
        self.check_sudo();
        self.timers();
        self.advance_scan();
        self.advance_enrollment();
        // One scan may take over from another without a flicker.
        if self.scan.is_none() {
            self.light(false);
        }
        self.publish();
    }

    fn light(&mut self, on: bool) {
        if self.lit != on {
            self.lit = on;
            let _ = self.events.send(PlatformEvent::EdgeLight(on));
        }
    }

    fn drain(&mut self) {
        while let Ok(message) = self.inbox.try_recv() {
            self.handle(message);
        }
    }

    /// How long nothing can happen unless a message arrives.
    fn wait(&self) -> Option<Duration> {
        if self.stopped {
            return Some(Duration::ZERO);
        }
        if self.scan.is_some() || self.enrollment.is_some() {
            return Some(FRAME_POLL);
        }
        let now = self.clock.now();
        let timers = [
            self.settle.map(|s| s.0),
            self.arm_at.map(|a| a.0),
            self.hold_until,
            self.retry_at,
            self.enrolled_until,
            self.recheck_at,
        ];
        let next = timers
            .into_iter()
            .flatten()
            .map(|at| at.saturating_duration_since(now))
            .min();
        let poll = if self.question.is_some() {
            Some(sudo::POLL)
        } else if self.watching_lock() {
            Some(LOCK_POLL)
        } else {
            self.parts.vault.is_open().then_some(IDLE_POLL)
        };
        next.into_iter().chain(poll).min()
    }

    fn handle(&mut self, message: Message) {
        self.changed = true;
        match message {
            Message::Command(command) => {
                self.command(command);
                self.answered += 1;
            }
            Message::Lock(event) => self.lock_event(event),
            Message::Sudo(request) => self.sudo_asked(request),
            Message::Shutdown => {
                self.put_away_sudo();
                self.parts.sudo.listen(false);
                self.scan = None;
                self.light(false);
                self.enrollment = None;
                self.stopped = true;
            }
        }
    }

    fn command(&mut self, command: Command) {
        if self.stopped {
            return;
        }
        if !matches!(
            command,
            Command::Settings(_)
                | Command::Camera(_)
                | Command::PlacesChanged
                | Command::LookAgain
                | Command::ScanNow
        ) {
            self.error = None;
        }
        match command {
            Command::Settings(settings) => self.configure(settings),
            Command::Camera(id) => self.camera = id,
            Command::PlacesChanged => self.places_changed(),
            // Every message has it look at what is missing.
            Command::LookAgain => {}
            Command::ScanNow => self.pointed_at(),
            Command::Enroll { name, replace } => self.enroll(name, replace),
            Command::CancelEnroll => self.end_enrollment(),
            Command::Enable { id, on } => {
                self.sync();
                let result = self.store.set_enabled(&*self.parts.vault, id, on);
                self.report(result);
            }
            Command::Rename { id, name } => {
                self.sync();
                let result = self.store.rename(&*self.parts.vault, id, &name);
                self.report(result);
            }
            Command::Delete(id) => {
                self.sync();
                let result = self.store.delete(&*self.parts.vault, id);
                self.report(result);
            }
            Command::DeleteAll => {
                self.end_enrollment();
                self.end_scan();
                let result = self.store.delete_all();
                self.report(result);
            }
            Command::Reset => {
                self.close_vault();
                let result = self.store.delete_all();
                self.report(result);
                if let Err(e) = self.parts.vault.clear() {
                    self.fail(format!("the password could not be deleted: {e}"));
                }
            }
            Command::SetPassword => self.set_password(),
            Command::AskForCamera => {
                if (self.parts.camera_access)() != Access::Granted {
                    self.fail("the camera is not allowed".into());
                }
            }
            Command::Resume => {
                if self.reopen_vault() {
                    self.load_vision();
                    self.sync();
                } else {
                    self.command(Command::OpenVault);
                }
            }
            // Nobody can answer behind the lock screen.
            Command::OpenVault if self.parts.lock.is_locked() => self.open_later = true,
            Command::OpenVault => {
                self.load_vision();
                self.open_vault("use face unlock");
            }
            Command::CloseVault => self.close_vault(),
            Command::AllowSudo => self.allow_sudo(),
            Command::DeclineSudo => self.withdraw_sudo(),
        }
    }

    fn report<E: std::fmt::Display>(&mut self, result: Result<(), E>) {
        if let Err(e) = result {
            self.fail(e.to_string());
        }
    }

    fn fail(&mut self, error: String) {
        log::warn!("face unlock: {error}");
        self.error = Some(error);
        self.changed = true;
    }

    fn configure(&mut self, settings: FaceSettings) {
        self.settings = settings;
        if !settings.enabled {
            self.disarm();
        } else {
            self.load_vision();
            if self.hidden() {
                self.armed = false;
            }
        }
        self.space_watched = None;
        self.parts.sudo.listen(settings.enabled && settings.sudo);
        // Tells the island if its style changed under it.
        self.show(self.phase);
    }

    fn load_vision(&mut self) {
        if self.vision.is_none() {
            match (self.parts.vision)() {
                Ok(vision) => self.vision = Some(vision),
                Err(e) => self.fail(e),
            }
        }
    }

    fn open_vault(&mut self, reason: &str) -> bool {
        // One left unused too long is closed first, so that it asks.
        self.sync();
        match self.parts.vault.open(reason) {
            Ok(()) => {}
            // Whoever canceled knows.
            Err(VaultError::Refused) => {
                log::info!("face unlock: the vault stays closed");
                return false;
            }
            Err(e) => {
                self.fail(e.to_string());
                return false;
            }
        }
        self.touch();
        self.sync();
        true
    }

    /// Without asking, which may happen behind the lock screen too.
    fn reopen_vault(&mut self) -> bool {
        // With nothing kept, the key is not even read.
        if !self.store.has_used() {
            return false;
        }
        if let Err(e) = self.parts.vault.reopen() {
            log::warn!("face unlock: {e}");
            return false;
        }
        let now = self.clock.wall();
        if let Some(used) = self.store.used(&*self.parts.vault) {
            if used.duration_since(now).unwrap_or_default() <= CLOCK_DRIFT {
                if !self.unused_too_long(used, now) {
                    self.used = Some(used);
                    return true;
                }
                self.store.forget_used();
            }
        }
        self.parts.vault.close();
        false
    }

    /// The vault is put to use. Kept on disk, so that a restart goes on counting.
    fn touch(&mut self) {
        let now = self.clock.wall();
        self.used = Some(now);
        if let Err(e) = self.store.set_used(&*self.parts.vault, now) {
            log::warn!("face unlock: cannot keep when it was last used: {e}");
        }
    }

    fn unused_too_long(&self, used: SystemTime, now: SystemTime) -> bool {
        let limit = Duration::from_secs(u64::from(self.settings.idle_days) * 24 * 60 * 60);
        !limit.is_zero() && now.duration_since(used).unwrap_or_default() >= limit
    }

    fn close_vault(&mut self) {
        self.withdraw_sudo();
        self.end_enrollment();
        self.disarm();
        self.parts.vault.close();
        self.store.forget();
        self.store.forget_used();
        self.used = None;
    }

    fn set_password(&mut self) {
        if !self.open_vault("keep your password for face unlock") {
            return;
        }
        let Some(password) = self.parts.vault.ask_for_password() else {
            return;
        };
        if password.bytes().is_empty() {
            return self.fail("the password was empty".into());
        }
        match self.parts.vault.save_password(&password) {
            Ok(()) => {}
            Err(VaultError::Refused) => self.fail("that is not your login password".into()),
            Err(e) => self.fail(e.to_string()),
        }
    }

    /// Brings memory in line with the vault, which closes when left unused.
    fn sync(&mut self) {
        let mut open = self.parts.vault.is_open();
        if open {
            let now = self.clock.wall();
            let used = *self.used.get_or_insert(now);
            if self.unused_too_long(used, now) {
                log::info!("face unlock: closing the vault, unused for too long");
                self.parts.vault.close();
                self.store.forget_used();
                self.changed = true;
                open = false;
            }
        }
        if open {
            self.store.load(&*self.parts.vault);
        } else {
            self.used = None;
            self.store.forget();
        }
    }

    fn missing(&mut self) -> Vec<Missing> {
        self.sync();
        let lock = &self.parts.lock;
        let vault = &self.parts.vault;
        let mut missing = Vec::new();
        if self.vision.is_none() && self.settings.enabled {
            missing.push(Missing::Models);
        }
        match lock.readiness() {
            Readiness::Ready => {}
            Readiness::NeedsPermission => missing.push(Missing::Permission),
            Readiness::NeedsSetup => missing.push(Missing::Setup),
            Readiness::Unsupported => missing.push(Missing::Unsupported),
        }
        if self.settings.enabled && (self.parts.camera_unasked)() {
            missing.push(Missing::Camera);
        }
        if !vault.is_open() {
            missing.push(Missing::Vault);
        }
        if lock.needs_password() && !vault.has_password() {
            missing.push(Missing::Password);
        }
        if self.store.is_unreadable() {
            missing.push(Missing::Unreadable);
        } else if self.store.is_loaded() {
            let model = self.vision.as_ref().map(|v| v.model());
            let mut on = self.store.identities().iter().filter(|i| i.enabled);
            if on.clone().next().is_none() {
                missing.push(Missing::Face);
            } else if model.is_some_and(|model| !on.any(|i| i.model == model)) {
                missing.push(Missing::NewEnrollment);
            }
        }
        missing
    }

    /// Whether a scan could end in an unlock.
    fn ready(&mut self) -> bool {
        self.able() && self.parts.places.allow()
    }

    /// The same, at a trusted place.
    fn able(&mut self) -> bool {
        self.settings.enabled
            && self.vision.is_some()
            && self.missing().is_empty()
            && self.store.is_loaded()
    }

    fn publish(&mut self) {
        if !std::mem::take(&mut self.changed) {
            return;
        }
        let missing = self.missing();
        self.watch_space();
        let model = self.vision.as_ref().map(|v| v.model());
        let faces = self.store.identities().iter().map(|i| Enrolled {
            id: i.id,
            name: i.name.clone(),
            enabled: i.enabled,
            stale: model.is_some_and(|model| model != i.model),
        });
        let status = Status {
            faces: faces.collect(),
            vault_open: self.parts.vault.is_open(),
            paused: self.settings.enabled && !self.parts.places.allow(),
            enrolling: self.enrollment.is_some(),
            error: self.error.clone(),
            answered: self.answered,
            missing,
        };
        let outside = [Missing::Permission, Missing::Camera, Missing::Setup];
        let waits = status.missing.iter().any(|m| outside.contains(m));
        self.recheck_at = (self.settings.enabled && waits).then(|| self.clock.now() + RECHECK);
        let differs = {
            let mut shared = lock_status(&self.status);
            let differs = *shared != status;
            *shared = status;
            differs
        };
        if differs {
            let _ = self.events.send(PlatformEvent::FaceChanged);
        }
    }

    /// Listens for the space bar only while it could start a scan.
    fn watch_space(&mut self) {
        let enrolled = self.store.identities().iter().any(|i| i.enabled);
        let on = self.settings.enabled
            && self.settings.on_space
            && enrolled
            && self.parts.places.allow();
        if self.space_watched != Some(on) {
            self.space_watched = Some(on);
            self.parts.lock.watch_space(on);
        }
    }

    // The island.

    fn hidden(&self) -> bool {
        self.settings.style == FaceStyle::Hidden
    }

    fn show(&mut self, phase: FaceScan) {
        self.phase = phase;
        // Whoever asked to be told where it does not work is told, without an
        // animation too.
        let shown = if self.hidden() && !self.away {
            FaceScan::Hidden
        } else {
            phase
        };
        if shown != self.sent {
            self.sent = shown;
            let _ = self.events.send(PlatformEvent::Face(shown));
        }
    }

    fn rest(&self) -> FaceScan {
        if self.armed {
            FaceScan::Waiting
        } else {
            FaceScan::Hidden
        }
    }

    // Triggers.

    fn watching_lock(&self) -> bool {
        self.armed || self.handled || self.retried || self.spent || self.lock_scan()
    }

    fn lock_scan(&self) -> bool {
        matches!(&self.scan, Some(scan) if scan.purpose == Purpose::Lock)
    }

    fn lock_event(&mut self, event: LockEvent) {
        self.parts.places.heard(event);
        if matches!(event, LockEvent::Locked | LockEvent::Woke) {
            self.trigger = Some(event);
        }
        match event {
            LockEvent::Locked => {
                self.withdraw_sudo();
                self.end_enrollment();
            }
            LockEvent::Woke => self.sleeping = false,
            LockEvent::Sleeping => {
                self.sleeping = true;
                self.end_enrollment();
                self.end_scan();
                self.settle = None;
                self.arm_at = None;
                self.retry_at = None;
                // Waking after real sleep is a new wake, however soon.
                self.last_armed = None;
                return;
            }
            // A reason to stop, never one to start: anyone can send it.
            LockEvent::Unlocked => {
                self.end_scan();
                self.arm_at = None;
                self.retry_at = None;
            }
            LockEvent::Space => return self.space(),
        }
        let due = self.settle.map_or(self.clock.now() + SETTLE, |s| s.0);
        self.settle = Some((due, event));
    }

    fn evaluate(&mut self, event: LockEvent) {
        if !self.parts.lock.is_locked() {
            return self.released();
        }
        if self.sleeping {
            return;
        }
        let now = self.clock.now();
        let burst = self
            .last_armed
            .is_some_and(|at| now.duration_since(at) < WAKE_BURST);
        if event == LockEvent::Woke && !burst {
            self.handled = false;
        }
        let automatic = match event {
            LockEvent::Woke => self.settings.on_wake,
            LockEvent::Locked => self.settings.on_lock,
            _ => return,
        };
        if self.handled || self.spent || !self.able() {
            return;
        }
        let arm = if !self.parts.places.allow() {
            if !self.parts.places.say_so() {
                return;
            }
            Arm::Away
        } else if automatic {
            Arm::Scan
        } else if self.hidden() {
            // Without a pill, a trigger that is off has nothing to offer, and
            // must not use up the turn of one that is on.
            return;
        } else {
            Arm::Closed
        };
        self.handled = true;
        self.last_armed = Some(now);
        self.arm_at = Some((now + ARM_DELAY, arm));
    }

    fn arm(&mut self, arm: Arm) {
        if !self.parts.lock.is_locked() || !self.able() {
            return;
        }
        if (arm == Arm::Away) == self.parts.places.allow() {
            // The place changed meanwhile, and that starts over by itself.
            return;
        }
        self.scan = None;
        self.hold_until = None;
        self.away = arm == Arm::Away;
        if self.away {
            self.armed = true;
            return self.say_away();
        }
        if !self.hidden() {
            self.armed = true;
            self.show(FaceScan::Waiting);
        }
        if arm == Arm::Scan {
            self.start_scan();
        }
    }

    fn say_away(&mut self) {
        self.hold_until = Some(self.clock.now() + AWAY_HOLD);
        self.show(FaceScan::Away);
    }

    /// Coming to a trusted place while locked is a reason to scan, and leaving
    /// one a reason to stop.
    fn places_changed(&mut self) {
        let allowed = self.parts.places.allow();
        if self.allowed == allowed {
            return;
        }
        self.allowed = allowed;
        self.space_watched = None;
        if !self.parts.lock.is_locked() {
            return;
        }
        if !allowed || self.away {
            self.disarm();
        }
        self.handled = false;
        if let Some(event) = self.trigger {
            self.evaluate(event);
        }
    }

    fn pointed_at(&mut self) {
        if self.away && self.phase == FaceScan::Waiting {
            return self.say_away();
        }
        let idle = matches!(self.phase, FaceScan::Waiting | FaceScan::Failed);
        if self.settings.retry_on_hover && self.armed && idle && self.scan.is_none() {
            self.sleeping = false;
            self.start_scan();
        }
    }

    fn space(&mut self) {
        if !self.settings.on_space
            || self.scan.is_some()
            || self.phase == FaceScan::Unlocked
            || self.spent
            || !self.parts.lock.is_locked()
            || !self.ready()
        {
            return;
        }
        self.sleeping = false;
        self.arm_at = None;
        self.away = false;
        if !self.hidden() && !self.armed {
            self.armed = true;
            self.show(FaceScan::Waiting);
        }
        self.start_scan();
    }

    /// Only asks for a scan: the camera opens on the next step.
    fn start_scan(&mut self) {
        if self.spent || self.enrollment.is_some() || !self.parts.lock.is_locked() || !self.ready()
        {
            return;
        }
        self.generation += 1;
        let now = self.clock.now();
        self.scan = Some(Scan::new(Purpose::Lock, self.generation, now));
    }

    /// Stops any scan, and takes back what `sudo` has not been answered yet.
    fn end_scan(&mut self) {
        self.withdraw_sudo();
        self.scan = None;
        if self.phase == FaceScan::Scanning {
            self.show(self.rest());
        }
    }

    /// Everything off the lock screen. A success being shown may finish.
    fn disarm(&mut self) {
        // A scan for `sudo` has nothing to do with the lock screen.
        if self.lock_scan() {
            self.scan = None;
        }
        self.armed = false;
        self.handled = false;
        self.settle = None;
        self.arm_at = None;
        self.retry_at = None;
        if self.phase != FaceScan::Unlocked {
            self.hold_until = None;
            self.show(FaceScan::Hidden);
        }
        self.away = false;
    }

    /// The screen is not locked: the next lock starts from nothing.
    fn released(&mut self) {
        let settle = self.settle;
        self.disarm();
        self.settle = settle;
        self.retried = false;
        self.spent = false;
        self.trigger = None;
        self.changed = true;
        if std::mem::take(&mut self.open_later) && self.settings.enabled {
            self.command(Command::OpenVault);
        }
    }

    fn timers(&mut self) {
        let now = self.clock.now();
        let due = |at: Option<Instant>| at.is_some_and(|at| now >= at);
        if self.watching_lock() && !self.parts.lock.is_locked() {
            self.released();
        }
        if self.parts.vault.is_open() {
            self.sync();
        }
        if due(self.settle.map(|s| s.0)) {
            if let Some((_, event)) = self.settle.take() {
                self.evaluate(event);
            }
        }
        if due(self.arm_at.map(|a| a.0)) {
            if let Some((_, arm)) = self.arm_at.take() {
                self.arm(arm);
            }
        }
        if due(self.hold_until) {
            self.hold_until = None;
            if self.phase == FaceScan::Unlocked && self.spent && self.parts.lock.is_locked() {
                // The lock took the password and stayed, so it was a wrong one.
                self.fail("the lock screen did not accept the password".into());
                self.hold_until = Some(now + FAILURE_HOLD);
                self.show(FaceScan::Failed);
            } else {
                self.show(self.rest());
            }
        }
        if due(self.retry_at) {
            self.retry_at = None;
            // Not underneath what the last scan is still showing.
            let free = self.scan.is_none() && (self.hidden() || self.phase == FaceScan::Waiting);
            if free && !self.sleeping {
                self.start_scan();
            }
        }
        if due(self.recheck_at) {
            self.recheck_at = None;
            self.changed = true;
        }
        if due(self.enrolled_until) {
            self.enrolled_until = None;
            let _ = self.events.send(PlatformEvent::Enrolling(None));
        }
    }

    // Scanning.

    fn advance_scan(&mut self) {
        let Some(mut scan) = self.scan.take() else {
            return;
        };
        let purpose = scan.purpose;
        if !self.settings.enabled || !self.parts.vault.is_open() {
            return self.abandoned(purpose);
        }
        // Again on every step: the camera is for the screen it was opened for.
        match (purpose, self.parts.lock.is_locked()) {
            (Purpose::Lock, false) => return self.released(),
            (Purpose::Sudo, true) => return self.put_away_sudo(),
            _ => {}
        }
        let now = self.clock.now();
        let Some(camera) = &scan.camera else {
            match (self.parts.camera)(self.camera.as_deref()) {
                Ok(camera) => {
                    let now = self.clock.now();
                    let seconds = self.settings.seconds.clamp(3, 10);
                    scan.deadline = now + Duration::from_secs(seconds.into());
                    scan.framed = now;
                    // The edge light is for the lock screen.
                    scan.light = (purpose == Purpose::Lock && self.settings.edge_light)
                        .then(|| Decider::new(self.settings.darkness.threshold(), self.lit, now));
                    scan.camera = Some(camera);
                    self.scan = Some(scan);
                    // The next step reads the inbox before any frame.
                    if purpose == Purpose::Lock {
                        self.hold_until = None;
                        self.show(FaceScan::Scanning);
                    }
                }
                Err(e) => {
                    self.fail(e);
                    self.abandoned(purpose);
                }
            }
            return;
        };
        if now >= scan.deadline {
            return self.failed(purpose, Failure::NobodyFound);
        }
        let frame = camera.latest().filter(|f| Some(f.id) != scan.frame);
        let Some(frame) = frame else {
            if now.duration_since(scan.framed) >= STALL {
                self.fail("the camera stopped responding".into());
                self.abandoned(purpose);
            } else {
                self.scan = Some(scan);
            }
            return;
        };
        scan.frame = Some(frame.id);
        scan.framed = now;
        let dark = scan
            .light
            .as_mut()
            .is_some_and(|l| l.wants_sample(now) && l.record(light::luma(&frame), now));
        if dark {
            self.light(true);
        }
        let generation = scan.generation;
        self.scan = Some(scan);
        self.look(&frame, generation);
    }

    /// One new frame of the current scan.
    fn look(&mut self, frame: &Frame, generation: u64) {
        let Some(vision) = self.vision.clone() else {
            return self.end_scan();
        };
        let Some(scan) = &mut self.scan else {
            return;
        };
        let purpose = scan.purpose;
        let now = self.clock.now();
        let faces = vision.faces(frame);
        let least = self.settings.distance.min_width();
        let Some((face, place)) = dominant(&faces, frame, scan.place, least) else {
            scan.wrong_since = None;
            return;
        };

        let thorough = self.settings.liveness == FaceLiveness::Heavy;
        if self.settings.liveness != FaceLiveness::Off {
            let moved = scan.place.is_some_and(|p| distance(p, place) >= SAME_PLACE)
                || (scan.place.is_some() && now.duration_since(scan.placed) > PROOF_GAP);
            if moved {
                // Whoever proved to be alive has left.
                scan.alive = false;
                scan.proof = Some((self.parts.liveness)(thorough));
            }
            let liveness = &mut self.parts.liveness;
            let deny = scan.deny.get_or_insert_with(|| liveness(thorough));
            let whole = deny.observe(frame, face);
            let current = scan.proof.as_mut().map(|p| p.observe(frame, face));
            if matches!(whole, Verdict::Denied(_)) || matches!(current, Some(Verdict::Denied(_))) {
                return self.failed(purpose, Failure::Fake);
            }
            if matches!(current.unwrap_or(whole), Verdict::Confirmed(_)) {
                scan.alive = true;
            }
        } else {
            scan.alive = true;
        }
        scan.place = Some(place);
        scan.placed = now;

        let Some(embedding) = vision.embed(frame, face) else {
            scan.wrong_since = None;
            return;
        };
        let threshold = self.parts.thresholds.of(self.settings.matching);
        let matched = self
            .store
            .matching(&embedding, vision.model(), threshold)
            .map(|i| i.id);
        let Some(id) = matched else {
            // Nothing is kept of an earlier match: this frame is someone else.
            let since = *scan.wrong_since.get_or_insert(now);
            if now.duration_since(since) >= WRONG_FACE_GRACE {
                self.failed(purpose, Failure::WrongFace);
            }
            return;
        };
        scan.wrong_since = None;
        if !scan.alive {
            return;
        }

        // Comparing took a while. Hear what happened meanwhile, then ask
        // everything again.
        self.drain();
        if self.scan.as_ref().map(|s| s.generation) != Some(generation) {
            return;
        }
        let threshold = self.parts.thresholds.of(self.settings.matching);
        let still = self
            .store
            .matching(&embedding, vision.model(), threshold)
            .is_some_and(|i| i.id == id);
        let spent = purpose == Purpose::Lock && self.spent;
        if !self.ready() || !still || spent {
            return self.end_scan();
        }
        match purpose {
            Purpose::Lock => self.unlock(),
            Purpose::Sudo => self.let_sudo_through(),
        }
    }

    /// A scan that cannot go on, without having seen anybody wrong.
    fn abandoned(&mut self, purpose: Purpose) {
        match purpose {
            Purpose::Lock => self.show(self.rest()),
            Purpose::Sudo => self.sudo_failed(),
        }
    }

    fn unlock(&mut self) {
        // The camera goes off first.
        self.scan = None;
        let password = if self.parts.lock.needs_password() {
            match self.parts.vault.password() {
                Ok(password) if !password.bytes().is_empty() => Some(password),
                _ => {
                    self.fail("the password could not be read".into());
                    return self.show(self.rest());
                }
            }
        } else {
            None
        };
        if !self.parts.lock.is_locked() {
            return self.released();
        }
        // Spent before the attempt: a password that is wrong must not be typed
        // twice, or the account may be locked out.
        self.spent = true;
        self.armed = false;
        self.retry_at = None;
        self.changed = true;
        let result = self.parts.lock.unlock(password.as_ref());
        let now = self.clock.now();
        match result {
            Ok(()) => {
                self.touch();
                self.error = None;
                self.hold_until = Some(now + SUCCESS_HOLD);
                let _ = self.events.send(PlatformEvent::FaceUnlocked);
                self.show(FaceScan::Unlocked);
            }
            Err(e) => {
                self.fail(e);
                self.hold_until = Some(now + FAILURE_HOLD);
                self.show(FaceScan::Failed);
            }
        }
    }

    fn failed(&mut self, purpose: Purpose, why: Failure) {
        self.scan = None;
        if purpose == Purpose::Sudo {
            return self.sudo_failed();
        }
        let now = self.clock.now();
        let delay = if why == Failure::NobodyFound {
            // Nobody to tell: the pill just closes.
            self.show(self.rest());
            COLLAPSE
        } else {
            self.hold_until = Some(now + FAILURE_HOLD);
            self.show(FaceScan::Failed);
            FAILURE_HOLD + COLLAPSE
        };
        if self.settings.retry_once && !self.retried {
            self.retried = true;
            let delay = if self.hidden() { HIDDEN_RETRY } else { delay };
            self.retry_at = Some(now + delay);
        }
    }

    // Enrolling.

    fn enroll(&mut self, name: String, replace: Option<u64>) {
        if self.parts.lock.is_locked() {
            return;
        }
        self.end_enrollment();
        self.end_scan();
        self.load_vision();
        if self.vision.is_none() || !self.open_vault("add a face") {
            return;
        }
        if !self.store.is_loaded() {
            return self.fail("the enrolled faces cannot be read".into());
        }
        let name = name.trim().to_string();
        if name.is_empty() {
            return self.fail("a face needs a name".into());
        }
        if self.store.name_taken(&name, replace) {
            return self.fail(format!("a face named {name} is already enrolled"));
        }
        if (self.parts.camera_access)() != Access::Granted {
            return self.fail("the camera is not allowed".into());
        }
        // The dialogs may have been up for long.
        if self.parts.lock.is_locked() {
            return;
        }
        let camera = match (self.parts.camera)(self.camera.as_deref()) {
            Ok(camera) => camera,
            Err(e) => return self.fail(e),
        };
        self.generation += 1;
        let now = self.clock.now();
        let guide = Guide::new(now);
        self.enrolled_until = None;
        let _ = self
            .events
            .send(PlatformEvent::Enrolling(Some(guide.state(None))));
        self.enrollment = Some(Enrollment {
            generation: self.generation,
            camera: Some(camera),
            guide,
            name,
            replace,
            frame: None,
            framed: now,
        });
    }

    fn end_enrollment(&mut self) {
        let was = self.enrollment.take().is_some();
        if was || self.enrolled_until.take().is_some() {
            self.changed = true;
            let _ = self.events.send(PlatformEvent::Enrolling(None));
        }
    }

    fn advance_enrollment(&mut self) {
        let Some(vision) = self.vision.clone() else {
            return;
        };
        if self.enrollment.is_none() {
            return;
        }
        if self.parts.lock.is_locked() || !self.parts.vault.is_open() {
            return self.end_enrollment();
        }
        let now = self.clock.now();
        let at_ms = self
            .clock
            .wall()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let Some(e) = &mut self.enrollment else {
            return;
        };
        let generation = e.generation;
        let frame = e.camera.as_ref().and_then(|c| c.latest());
        let Some(frame) = frame.filter(|f| Some(f.id) != e.frame) else {
            if now.duration_since(e.framed) >= ENROLL_STALL {
                self.end_enrollment();
                self.fail("the camera stopped responding".into());
            }
            return;
        };
        e.frame = Some(frame.id);
        e.framed = now;
        if now.duration_since(e.guide.progressed()) >= ENROLL_GIVE_UP {
            return self.end_enrollment();
        }

        // The largest face, however small, to tell "too far" from "nobody".
        let faces = vision.faces(&frame);
        let largest = faces.iter().max_by(|a, b| area(a).total_cmp(&area(b)));
        let seen = largest.map_or(Seen::Nothing, |face| {
            let width = face.bounds.width / frame.width.max(1) as f32;
            Seen::Face {
                width,
                pose: face.pose,
                quality: face.quality,
                embedding: (width >= e.guide.min_width())
                    .then(|| vision.embed(&frame, face))
                    .flatten(),
            }
        });
        e.guide.see(seen, now, at_ms);
        let state = e.guide.state(enroll::preview(&frame).map(Arc::new));
        let done = e.guide.done();
        let _ = self.events.send(PlatformEvent::Enrolling(Some(state)));
        if !done {
            return;
        }

        // A cancel that is already waiting wins.
        self.drain();
        if self.enrollment.as_ref().map(|e| e.generation) != Some(generation) {
            return;
        }
        let Some(e) = self.enrollment.take() else {
            return;
        };
        self.changed = true;
        let saved = self.store.commit(
            &*self.parts.vault,
            e.replace,
            &e.name,
            vision.model(),
            e.guide.samples(),
        );
        match saved {
            Ok(_) => self.enrolled_until = Some(self.clock.now() + ENROLLED_HOLD),
            Err(error) => {
                let _ = self.events.send(PlatformEvent::Enrolling(None));
                self.fail(error.to_string());
            }
        }
    }
}

fn area(face: &Face) -> f32 {
    face.bounds.width * face.bounds.height
}

fn distance(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The person at the camera, not a bystander: near enough, which is as wide as
/// this share of the frame, and the one from the last frame if it is still about
/// there, or else the largest.
fn dominant<'a>(
    faces: &'a [Face],
    frame: &Frame,
    before: Option<Point>,
    least: f32,
) -> Option<(&'a Face, Point)> {
    let (width, height) = (frame.width.max(1) as f32, frame.height.max(1) as f32);
    let near: Vec<(&Face, Point)> = faces
        .iter()
        .filter(|f| f.bounds.width / width >= least)
        .map(|f| {
            let (x, y) = f.bounds.center();
            (f, (x / width, y / height))
        })
        .collect();
    let same = before.and_then(|before| {
        near.iter()
            .min_by(|a, b| distance(a.1, before).total_cmp(&distance(b.1, before)))
            .filter(|f| distance(f.1, before) < SAME_PLACE)
    });
    same.or_else(|| near.iter().max_by(|a, b| area(a.0).total_cmp(&area(b.0))))
        .copied()
}

#[cfg(test)]
mod tests;
