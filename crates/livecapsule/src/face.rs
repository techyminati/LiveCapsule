// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The app's side of the face unlock: its menu, the questions it asks, and the
//! way through its set-up.
//!
//! Nothing of it runs until someone switches it on or adds a face. Whatever can
//! take long happens elsewhere and comes back as an [`Answer`], announced by a
//! [`PlatformEvent::FaceChanged`].

use capsule_core::{FaceSettings, PlatformEvent};
#[cfg(target_os = "macos")]
use capsule_face::sudo;
use capsule_face::{
    camera::{self, CameraInfo},
    engine::{Command, Engine, Missing, Parts, Status},
    lock::Lock,
    places::{Choices, Gate, Monitor, PlaceError, State, DEFAULT_RADIUS},
};
use capsule_platform::chime;
use capsule_shell::{
    prompt::{self, Field, Question},
    settings,
    tray::{CameraEntry, FaceAction, FaceEntry, FaceState, PlacesState},
};
use std::{
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc, Mutex, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

/// How old the list of cameras may get while something goes on.
const LOOK: Duration = Duration::from_secs(30);

/// Held while the places are read and sent.
static NEWS: Mutex<()> = Mutex::new(());

enum Answer {
    /// Canceled, or not worth more.
    Nothing,
    /// For a new face.
    Name(String),
    Rename(u64, String),
    Remove(u64),
    RemoveAll,
    Reset,
    TrustLocation(String),
    /// The person agreed to it.
    Install,
    Installed(Result<(), String>),
    /// The person wants the face to answer `sudo`.
    Sudo,
    SudoInstalled(Result<Done, String>),
    SudoRemoved(Result<Done, String>),
    Cameras(Vec<CameraInfo>),
    Choices(Choices),
}

/// How a request to an administrator ended, unless it failed.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Done {
    Yes,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Canceled,
}

/// What there is once it is in use.
struct Running {
    engine: Engine,
    lock: Arc<dyn Lock>,
    places: Arc<Monitor>,
    /// As they were last looked at.
    state: State,
    vault_open: bool,
    /// How many commands the engine was sent.
    sent: u64,
}

pub struct FaceUnlock {
    events: Sender<PlatformEvent>,
    answers: Receiver<Answer>,
    answer: Sender<Answer>,
    running: Option<Running>,
    setup: Option<SetUp>,
    /// A dialog is open, or a part is being installed.
    asking: bool,
    /// The number of the command that the person waits for, to be told if it
    /// goes wrong.
    awaited: Option<u64>,
    choices: Choices,
    cameras: Vec<CameraInfo>,
    looked: Option<Instant>,
}

impl FaceUnlock {
    pub fn new(events: Sender<PlatformEvent>, settings: FaceSettings) -> Self {
        let (answer, answers) = channel();
        let mut face = Self {
            events,
            answers,
            answer,
            running: None,
            setup: None,
            asking: false,
            awaited: None,
            choices: Choices::default(),
            cameras: Vec::new(),
            looked: None,
        };
        if settings.enabled && face.start(settings) {
            // Asks who it is only if the face unlock was not used for long.
            face.send(Command::Resume);
            face.setup = Some(SetUp::after_start());
        }
        face
    }

    /// Whether it runs, or could be started.
    fn start(&mut self, settings: FaceSettings) -> bool {
        if self.running.is_some() {
            return true;
        }
        let path = settings::path();
        let Some(folder) = path.as_deref().and_then(|path| path.parent()) else {
            log::warn!("no folder to keep faces in");
            return false;
        };
        let folder = folder.join("face");
        let events = self.events.clone();
        let places = Arc::new(Monitor::start(folder.clone(), move |_| {
            let _ = events.send(PlatformEvent::FaceChanged);
        }));
        self.choices = places.choices().unwrap_or_default();
        let parts = Parts::system(folder, places.clone());
        self.running = Some(Running {
            lock: parts.lock.clone(),
            engine: Engine::spawn(parts, self.events.clone()),
            state: places.state(),
            places,
            vault_open: false,
            sent: 0,
        });
        self.send(Command::Camera(self.choices.camera.clone()));
        self.send(Command::Settings(settings));
        true
    }

    fn send(&mut self, command: Command) {
        if let Some(running) = &mut self.running {
            running.sent += 1;
            running.engine.send(command);
        }
    }

    /// Sends what the person should hear of if it fails.
    fn send_and_tell(&mut self, command: Command) {
        self.send(command);
        self.awaited = self.running.as_ref().map(|running| running.sent);
    }

    /// Brings an answer back to the window's thread.
    fn reply(&self) -> impl Fn(Answer) + Send + 'static {
        let (answer, events) = (self.answer.clone(), self.events.clone());
        move |value| {
            let _ = answer.send(value);
            let _ = events.send(PlatformEvent::FaceChanged);
        }
    }

    fn confirm(&mut self, question: Question, yes: Answer) {
        if self.asking {
            return;
        }
        self.asking = true;
        let reply = self.reply();
        prompt::confirm(question, move |agreed| {
            reply(if agreed { yes } else { Answer::Nothing });
        });
    }

    fn ask(&mut self, field: Field, then: impl FnOnce(String) -> Answer + Send + 'static) {
        if self.asking {
            return;
        }
        self.asking = true;
        let reply = self.reply();
        prompt::text(field, move |text| {
            reply(text.map_or(Answer::Nothing, then));
        });
    }

    fn ask_for_name(&mut self) {
        let first = self.status().is_none_or(|status| status.faces.is_empty());
        self.ask(
            Field {
                title: "Add a Face".into(),
                detail: "Whose face is this? Next, look at the camera and turn your head \
                         slowly until the ring is full."
                    .into(),
                button: "Continue".into(),
                text: if first { "My Face" } else { "Another Face" }.into(),
            },
            Answer::Name,
        );
    }

    fn status(&self) -> Option<Status> {
        self.running.as_ref().map(|running| running.engine.status())
    }

    fn name(&self, id: u64) -> Option<String> {
        let faces = self.status()?.faces;
        Some(faces.into_iter().find(|face| face.id == id)?.name)
    }

    /// Runs `job` elsewhere, says what went wrong, and brings the choices back.
    fn with_places(&self, job: impl FnOnce(&Monitor) -> Result<(), PlaceError> + Send + 'static) {
        let Some(running) = &self.running else {
            return;
        };
        let (places, reply) = (running.places.clone(), self.reply());
        apart("face-places", move || {
            if let Err(error) = job(&places) {
                prompt::tell("Trusted Places", &error.to_string());
            }
            // One at a time, so that the newest arrive last.
            let _turn = NEWS.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(choices) = places.choices() {
                reply(Answer::Choices(choices));
            }
        });
    }

    /// What someone chose in the menu. Changes `settings` as it says.
    pub fn act(&mut self, action: FaceAction, settings: &mut FaceSettings) {
        if !self.start(*settings) {
            return prompt::tell("Face Unlock", "There is no folder to keep your face in.");
        }
        let before = *settings;
        self.carry_out(action, settings);
        self.go_on(before, settings);
    }

    fn carry_out(&mut self, action: FaceAction, settings: &mut FaceSettings) {
        match action {
            FaceAction::Toggle if settings.enabled => self.switch_off(settings),
            FaceAction::Toggle => {
                settings.enabled = true;
                self.setup = Some(SetUp::default());
            }
            FaceAction::SetUp => self.setup = Some(SetUp::default()),
            // A dialog is open already.
            FaceAction::Sudo if self.asking => {}
            FaceAction::Sudo if settings.sudo => {
                // Off at once, whatever happens to the part.
                settings.sudo = false;
                prompt::come_forward();
                self.change_sudo(false, Answer::SudoRemoved);
            }
            FaceAction::Sudo => {
                let question = Question {
                    title: SUDO.0.into(),
                    detail: SUDO.1.into(),
                    button: "Continue".into(),
                    destructive: false,
                };
                prompt::come_forward();
                self.confirm(question, Answer::Sudo);
            }
            FaceAction::UnlockVault => self.send_and_tell(Command::OpenVault),
            FaceAction::SetPassword => self.send_and_tell(Command::SetPassword),
            FaceAction::AddFace => self.ask_for_name(),
            FaceAction::UseFace(id) => {
                let faces = self.status().map(|status| status.faces);
                let face = faces.and_then(|faces| faces.into_iter().find(|face| face.id == id));
                if let Some(face) = face {
                    let on = !face.enabled;
                    self.send_and_tell(Command::Enable { id, on });
                }
            }
            FaceAction::LearnFace(id) => self.learn_again(id),
            FaceAction::RenameFace(id) => {
                if let Some(name) = self.name(id) {
                    let field = Field {
                        title: "Rename Face".into(),
                        detail: "What should this face be called?".into(),
                        button: "Rename".into(),
                        text: name,
                    };
                    self.ask(field, move |name| Answer::Rename(id, name));
                }
            }
            FaceAction::RemoveFace(id) => {
                if let Some(name) = self.name(id) {
                    let question = Question {
                        title: format!("Remove \u{201c}{name}\u{201d}?"),
                        detail: "This face will no longer unlock this computer.".into(),
                        button: "Remove".into(),
                        destructive: true,
                    };
                    self.confirm(question, Answer::Remove(id));
                }
            }
            FaceAction::RemoveAllFaces => {
                let question = Question {
                    title: "Remove All Faces?".into(),
                    detail: "Face unlock stops working until you add a face again.".into(),
                    button: "Remove All".into(),
                    destructive: true,
                };
                self.confirm(question, Answer::RemoveAll);
            }
            FaceAction::Reset => {
                let question = Question {
                    title: "Reset Face Unlock?".into(),
                    detail: "This turns face unlock off and deletes your faces, the saved \
                             password, the trusted places, and anything it installed."
                        .into(),
                    button: "Reset".into(),
                    destructive: true,
                };
                self.confirm(question, Answer::Reset);
            }
            FaceAction::OnWake => settings.on_wake = !settings.on_wake,
            FaceAction::OnLock => settings.on_lock = !settings.on_lock,
            FaceAction::OnSpace => {
                settings.on_space = !settings.on_space;
                #[cfg(target_os = "macos")]
                if settings.on_space && !capsule_face::input_monitoring::allowed() {
                    prompt::come_forward();
                    apart("face-keys", || {
                        capsule_face::input_monitoring::ask();
                    });
                }
            }
            FaceAction::Matching(matching) => settings.matching = matching,
            FaceAction::Liveness(liveness) => settings.liveness = liveness,
            FaceAction::Distance(distance) => settings.distance = distance,
            FaceAction::Style(style) => settings.style = style,
            FaceAction::Seconds(seconds) => settings.seconds = seconds,
            FaceAction::RetryOnce => settings.retry_once = !settings.retry_once,
            FaceAction::RetryOnHover => settings.retry_on_hover = !settings.retry_on_hover,
            FaceAction::EdgeLight => settings.edge_light = !settings.edge_light,
            FaceAction::Darkness(darkness) => settings.darkness = darkness,
            FaceAction::Sound => settings.sound = !settings.sound,
            FaceAction::Haptics => settings.haptics = !settings.haptics,
            FaceAction::IdleDays(days) => settings.idle_days = days,
            FaceAction::Camera(id) => {
                self.choices.camera.clone_from(&id);
                self.send(Command::Camera(id.clone()));
                self.with_places(move |places| places.change(|choices| choices.camera = id));
            }
            FaceAction::PlacesOnly if self.choices.on => self.with_places(Monitor::turn_off),
            FaceAction::PlacesOnly => {
                prompt::come_forward();
                self.with_places(|places| {
                    places.turn_on();
                    Ok(())
                });
            }
            FaceAction::TrustNetwork => self.with_places(Monitor::add_current_network),
            FaceAction::TrustLocation => {
                let field = Field {
                    title: "Trust This Location".into(),
                    detail: format!(
                        "Face unlock will work within {DEFAULT_RADIUS} m of where you are now. \
                         What is this place called?"
                    ),
                    button: "Trust".into(),
                    text: "Home".into(),
                };
                self.ask(field, Answer::TrustLocation);
            }
            FaceAction::ForgetNetwork(name) => {
                self.with_places(move |places| places.remove_network(&name));
            }
            FaceAction::ForgetLocation(name) => self.with_places(move |places| {
                let choices = places.choices().unwrap_or_default();
                match choices.locations.iter().position(|l| l.name == name) {
                    Some(index) => places.remove_location(index),
                    None => Ok(()),
                }
            }),
            FaceAction::PlacesNotice => self.with_places(|places| {
                places.change(|choices| choices.show_notice = !choices.show_notice)
            }),
        }
    }

    fn switch_off(&mut self, settings: &mut FaceSettings) {
        settings.enabled = false;
        self.setup = None;
        self.awaited = None;
        self.send(Command::CloseVault);
        self.with_places(|places| {
            places.cancel_turn_on();
            Ok(())
        });
    }

    fn learn_again(&mut self, id: u64) {
        if let Some(name) = self.name(id) {
            let replace = Some(id);
            self.send_and_tell(Command::Enroll { name, replace });
        }
    }

    /// After a [`PlatformEvent::FaceChanged`]. Can change `settings` too.
    pub fn follow(&mut self, settings: &mut FaceSettings) {
        let before = *settings;
        while let Ok(answer) = self.answers.try_recv() {
            self.answered(answer, settings);
        }
        self.go_on(before, settings);
    }

    fn answered(&mut self, answer: Answer, settings: &mut FaceSettings) {
        if !matches!(answer, Answer::Cameras(_) | Answer::Choices(_)) {
            self.asking = false;
        }
        match answer {
            Answer::Nothing => {}
            Answer::Name(name) => {
                let replace = None;
                self.send_and_tell(Command::Enroll { name, replace });
            }
            Answer::Rename(id, name) => self.send_and_tell(Command::Rename { id, name }),
            Answer::Remove(id) => self.send_and_tell(Command::Delete(id)),
            Answer::RemoveAll => self.send_and_tell(Command::DeleteAll),
            Answer::Reset => {
                self.switch_off(settings);
                *settings = FaceSettings::default();
                self.send_and_tell(Command::Reset);
                self.send(Command::Camera(None));
                self.with_places(|places| {
                    places.turn_off()?;
                    places.change(|choices| *choices = Choices::default())
                });
                self.install(|lock| {
                    let down = lock.tear_down();
                    if sudo_installed() && change_sudo(false) != Ok(Done::Yes) {
                        prompt::tell(SUDO_LEFT.0, SUDO_LEFT.1);
                    }
                    down
                });
            }
            Answer::TrustLocation(name) => {
                prompt::come_forward();
                self.with_places(move |places| places.add_location(&name, DEFAULT_RADIUS));
            }
            Answer::Install => {
                prompt::come_forward();
                self.install(|lock| lock.set_up());
            }
            Answer::Installed(Ok(())) => self.send(Command::LookAgain),
            Answer::Installed(Err(error)) => {
                self.setup = None;
                prompt::tell("Face Unlock", &sentence(&error));
            }
            Answer::Sudo => {
                prompt::come_forward();
                self.change_sudo(true, Answer::SudoInstalled);
            }
            Answer::SudoInstalled(Ok(Done::Yes)) => settings.sudo = true,
            Answer::SudoInstalled(Ok(Done::Canceled)) => {}
            Answer::SudoInstalled(Err(error)) => {
                prompt::tell("Face Unlock for sudo", &sentence(&error));
            }
            Answer::SudoRemoved(Ok(Done::Yes)) => {}
            Answer::SudoRemoved(result) => {
                if let Err(error) = result {
                    log::warn!("sudo is as before: {error}");
                }
                prompt::tell(SUDO_LEFT.0, SUDO_LEFT.1);
            }
            Answer::Cameras(cameras) => self.cameras = cameras,
            Answer::Choices(choices) => self.choices = choices,
        }
    }

    /// Runs what can ask for a password or an administrator.
    fn install(&mut self, job: impl FnOnce(&dyn Lock) -> Result<(), String> + Send + 'static) {
        let Some(running) = &self.running else {
            return;
        };
        self.asking = true;
        let (lock, reply) = (running.lock.clone(), self.reply());
        apart("face-install", move || {
            reply(Answer::Installed(job(&*lock)));
        });
    }

    /// Adds or removes the part of `sudo`, which asks for an administrator.
    fn change_sudo(&mut self, on: bool, then: fn(Result<Done, String>) -> Answer) {
        self.asking = true;
        let reply = self.reply();
        apart("face-sudo", move || reply(then(change_sudo(on))));
    }

    /// Looks at where things stand, and takes the next step of the set-up.
    fn go_on(&mut self, before: FaceSettings, settings: &mut FaceSettings) {
        let Some(status) = self.status() else {
            return;
        };
        self.follow_places();
        self.follow_vault(&status, settings);
        if self.awaited.is_some_and(|n| status.answered >= n) && !status.enrolling {
            self.awaited = None;
            if let Some(error) = &status.error {
                self.setup = None;
                prompt::tell("Face Unlock", &sentence(error));
            }
        }
        if *settings != before {
            self.send(Command::Settings(*settings));
        }
        let sent = self.running.as_ref().map_or(0, |running| running.sent);
        let waits = self.asking || status.enrolling || status.answered < sent;
        if let Some(setup) = self.setup.as_mut().filter(|_| !waits) {
            let step = setup.next(&status.missing);
            self.take(step, &status, settings);
        }
    }

    fn follow_places(&mut self) {
        let Some(running) = &mut self.running else {
            return;
        };
        let state = running.places.state();
        if state == running.state {
            return;
        }
        let gate = state.gate != running.state.gate;
        running.state = state;
        if gate {
            self.send(Command::PlacesChanged);
        }
        // Switching them on ends when the person has allowed it.
        self.with_places(|_| Ok(()));
    }

    /// Asks again who the person is once the vault was unused for too long.
    fn follow_vault(&mut self, status: &Status, settings: &FaceSettings) {
        let Some(running) = &mut self.running else {
            return;
        };
        let closed = running.vault_open && !status.vault_open;
        running.vault_open = status.vault_open;
        if closed && settings.enabled {
            self.send(Command::OpenVault);
        }
    }

    fn take(&mut self, step: Step, status: &Status, settings: &mut FaceSettings) {
        match step {
            Step::Wait => {}
            Step::Stop => self.setup = None,
            Step::Ready => {
                self.setup = None;
                prompt::tell(
                    "Face Unlock Is Ready",
                    "Lock the screen and look at your computer to try it.",
                );
            }
            Step::Cannot(why) => {
                self.setup = None;
                if why == Missing::Unsupported {
                    settings.enabled = false;
                    self.send(Command::Settings(*settings));
                }
                prompt::tell("Face Unlock", cannot(why));
            }
            Step::Confirm => self.send_and_tell(Command::OpenVault),
            Step::Learn => match status.faces.iter().find(|face| face.enabled) {
                Some(face) => self.learn_again(face.id),
                None => self.ask_for_name(),
            },
            Step::Password => self.send_and_tell(Command::SetPassword),
            Step::Camera => {
                prompt::come_forward();
                self.send_and_tell(Command::AskForCamera);
            }
            Step::Install => {
                let question = Question {
                    title: INSTALL.0.into(),
                    detail: INSTALL.1.into(),
                    button: "Continue".into(),
                    destructive: false,
                };
                self.confirm(question, Answer::Install);
            }
        }
    }

    /// Something that a restart would interrupt.
    pub fn is_busy(&self) -> bool {
        let setup = self.setup.as_ref().is_some_and(|setup| !setup.quiet);
        self.asking || setup || self.status().is_some_and(|status| status.enrolling)
    }

    pub fn unlocked(&self, settings: &FaceSettings) {
        if settings.sound {
            chime::play();
        }
        tap(settings, true);
    }

    /// Someone pointed at the pill on the lock screen.
    pub fn scan(&mut self, settings: &FaceSettings) {
        tap(settings, false);
        self.send(Command::ScanNow);
    }

    /// What the person said to `sudo` on the island.
    pub fn answer_sudo(&mut self, allow: bool) {
        self.send(if allow {
            Command::AllowSudo
        } else {
            Command::DeclineSudo
        });
    }

    pub fn cancel_enrolling(&mut self) {
        self.setup = None;
        self.send(Command::CancelEnroll);
    }

    /// Finds cameras that were plugged in since. Cheap enough to call after
    /// anything that happens.
    pub fn look_for_cameras(&mut self, settings: &FaceSettings, now: Instant) {
        let recent = |at: Instant| now.saturating_duration_since(at) < LOOK;
        if !settings.enabled || self.running.is_none() || self.looked.is_some_and(recent) {
            return;
        }
        self.looked = Some(now);
        let reply = self.reply();
        apart("face-cameras", move || {
            reply(Answer::Cameras(camera::list()));
        });
    }

    /// For the menu.
    pub fn state(&self, settings: &FaceSettings) -> FaceState {
        let (Some(running), Some(status)) = (&self.running, self.status()) else {
            return FaceState {
                supported: true,
                ..FaceState::default()
            };
        };
        let missing = |what: Missing| status.missing.contains(&what);
        let mut left = status.missing.iter().filter(|m| **m != Missing::Vault);
        FaceState {
            supported: !missing(Missing::Unsupported),
            vault_open: status.vault_open,
            needs_setup: settings.enabled && left.next().is_some(),
            note: note(&status, &running.state.gate, settings.enabled),
            damaged: missing(Missing::Unreadable),
            cameras: self
                .cameras
                .iter()
                .map(|camera| CameraEntry {
                    id: camera.id.clone(),
                    name: camera.name.clone(),
                })
                .collect(),
            camera: self.choices.camera.clone(),
            places: PlacesState {
                on: self.choices.on,
                network: running.state.network.clone(),
                networks: self.choices.networks.clone(),
                locations: self
                    .choices
                    .locations
                    .iter()
                    .map(|location| location.name.clone())
                    .collect(),
                notice: self.choices.show_notice,
            },
            faces: status
                .faces
                .into_iter()
                .map(|face| FaceEntry {
                    id: face.id,
                    name: face.name,
                    enabled: face.enabled,
                    stale: face.stale,
                })
                .collect(),
        }
    }
}

#[cfg(target_os = "macos")]
fn change_sudo(on: bool) -> Result<Done, String> {
    let done = if on { sudo::install() } else { sudo::remove() };
    match done {
        Ok(()) => Ok(Done::Yes),
        Err(error) if error == sudo::CANCELED => Ok(Done::Canceled),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "macos")]
fn sudo_installed() -> bool {
    sudo::installed()
}

/// Only macOS has the part, and only its menu offers it.
#[cfg(not(target_os = "macos"))]
fn change_sudo(_on: bool) -> Result<Done, String> {
    Err("face unlock for sudo needs a Mac".into())
}

#[cfg(not(target_os = "macos"))]
fn sudo_installed() -> bool {
    false
}

const SUDO: (&str, &str) = (
    "Use Face Unlock for sudo?",
    "When a command in Terminal asks for your password, LiveCapsule asks you to allow it \
     and then looks for your face. macOS asks for an administrator once, to add a small \
     part to sudo. Your password keeps working.",
);
const SUDO_LEFT: (&str, &str) = (
    "The sudo Part Is Still There",
    "It does no harm, and sudo asks for your password as usual. To remove it, switch \
     Use for sudo in Terminal on and off again, or choose Reset Face Unlock.",
);

fn apart(name: &str, job: impl FnOnce() + Send + 'static) {
    if let Err(error) = thread::Builder::new().name(name.into()).spawn(job) {
        log::warn!("no thread for {name}: {error}");
    }
}

#[cfg(target_os = "macos")]
fn tap(settings: &FaceSettings, strong: bool) {
    if settings.haptics {
        capsule_face::haptic(strong);
    }
}

/// There is no trackpad that taps back.
#[cfg(not(target_os = "macos"))]
fn tap(_: &FaceSettings, _: bool) {}

/// What is about to be asked for, and why.
#[cfg(target_os = "macos")]
const INSTALL: (&str, &str) = (
    "Allow Face Unlock to Type",
    "Face unlock types your password on the lock screen for you. macOS asks you to allow \
     that under Accessibility: switch LiveCapsule on in the list.",
);
#[cfg(windows)]
const INSTALL: (&str, &str) = (
    "Add Face Unlock to the Sign-In Screen",
    "Windows asks for an administrator, to add a small sign-in part to the lock screen. \
     Your PIN and password keep working. Reset Face Unlock removes it again.",
);
#[cfg(not(any(target_os = "macos", windows)))]
const INSTALL: (&str, &str) = (
    "Finish Setting Up Face Unlock",
    "The system may ask for your password, to let LiveCapsule unlock the screen.",
);

fn cannot(why: Missing) -> &'static str {
    match why {
        Missing::Unreadable => {
            "The saved faces are damaged. Choose Remove All Faces in the menu, then add \
             your face again."
        }
        Missing::Unsupported => "The lock screen of this system cannot be unlocked by another app.",
        _ => "The part that recognizes faces could not be started.",
    }
}

/// The first line of the menu: why it does not work now.
fn note(status: &Status, gate: &Gate, enabled: bool) -> Option<String> {
    let missing = |what: Missing| status.missing.contains(&what);
    let text = if missing(Missing::Unsupported) {
        "Not Available on This System"
    } else if missing(Missing::Unreadable) {
        "The Saved Faces Are Damaged"
    } else if !enabled {
        return None;
    } else if missing(Missing::Models) {
        "Couldn't Start"
    } else if missing(Missing::Vault) {
        "Waiting for You to Confirm It's You"
    } else if missing(Missing::Face) {
        "No Face Added Yet"
    } else if missing(Missing::NewEnrollment) {
        "Your Face Has to Be Learned Again"
    } else if missing(Missing::Password) {
        "No Password Set Yet"
    } else if missing(Missing::Camera) {
        "Not Allowed to Use the Camera Yet"
    } else if missing(Missing::Permission) {
        "Not Allowed Under Accessibility Yet"
    } else if missing(Missing::Setup) {
        "Not Set Up Yet"
    } else if *gate == Gate::NoPermission {
        "Paused: No Access to Your Location"
    } else if status.paused {
        "Paused: Not at a Trusted Place"
    } else {
        let error = status.error.as_ref()?;
        return Some(format!("Last Time: {}", sentence(error)));
    };
    Some(text.into())
}

/// With a capital letter and a period.
fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    let mut whole = first.unwrap_or_default() + letters.as_str();
    if !whole.ends_with(['.', '!', '?']) {
        whole.push('.');
    }
    whole
}

/// The way from switching it on to having it work. Everything is asked for
/// once: whoever says no is left alone.
#[derive(Default)]
struct SetUp {
    tried: Vec<Step>,
    /// Nobody asked for it, so it only speaks up about what an update or the
    /// system can have taken away.
    quiet: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// The person has to do something in the system's settings.
    Wait,
    Stop,
    Ready,
    Cannot(Missing),
    /// That it's them.
    Confirm,
    Learn,
    Password,
    Camera,
    Install,
}

impl SetUp {
    /// Without what the system allows, the face unlock would do nothing and
    /// nobody would know why. The vault is being opened already.
    fn after_start() -> Self {
        Self {
            tried: vec![Step::Confirm],
            quiet: true,
        }
    }

    fn next(&mut self, missing: &[Missing]) -> Step {
        let hopeless = [Missing::Unsupported, Missing::Models, Missing::Unreadable];
        if let Some(why) = hopeless.into_iter().find(|why| missing.contains(why)) {
            return if self.quiet {
                Step::Stop
            } else {
                Step::Cannot(why)
            };
        }
        let steps = [
            (Missing::Vault, Step::Confirm),
            (Missing::Face, Step::Learn),
            (Missing::NewEnrollment, Step::Learn),
            (Missing::Password, Step::Password),
            (Missing::Camera, Step::Camera),
            (Missing::Setup, Step::Install),
            (Missing::Permission, Step::Install),
        ];
        let Some((what, step)) = steps.into_iter().find(|(what, _)| missing.contains(what)) else {
            // With nothing to ask for there is nothing to say either.
            let silent = self.quiet && self.tried == [Step::Confirm];
            return if silent { Step::Stop } else { Step::Ready };
        };
        if self.quiet {
            match what {
                // Until the person has confirmed that it's them.
                Missing::Vault => return Step::Wait,
                Missing::Camera | Missing::Permission | Missing::Setup => {}
                _ => return Step::Stop,
            }
        }
        if !self.tried.contains(&step) {
            self.tried.push(step);
            step
        } else if what == Missing::Permission {
            Step::Wait
        } else {
            Step::Stop
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_set_up_asks_for_everything_once_and_in_order() {
        use Missing::*;
        let mut setup = SetUp::default();
        assert_eq!(setup.next(&[Permission, Vault, Password]), Step::Confirm);
        assert_eq!(setup.next(&[Permission, Password, Face]), Step::Learn);
        assert_eq!(setup.next(&[Permission, Password]), Step::Password);
        assert_eq!(setup.next(&[Permission]), Step::Install);
        // Allowed in the system's settings, whenever that is.
        assert_eq!(setup.next(&[Permission]), Step::Wait);
        assert_eq!(setup.next(&[Permission]), Step::Wait);
        assert_eq!(setup.next(&[]), Step::Ready);
    }

    #[test]
    fn a_start_only_asks_for_what_an_update_took_away() {
        use Missing::*;
        let mut fine = SetUp::after_start();
        assert_eq!(fine.next(&[Vault]), Step::Wait);
        assert_eq!(fine.next(&[]), Step::Stop);

        let mut lost = SetUp::after_start();
        assert_eq!(lost.next(&[Permission, Camera, Vault]), Step::Wait);
        assert_eq!(lost.next(&[Permission, Camera]), Step::Camera);
        assert_eq!(lost.next(&[Permission]), Step::Install);
        assert_eq!(lost.next(&[Permission]), Step::Wait);
        assert_eq!(lost.next(&[]), Step::Ready);

        // Whoever has not finished setting it up is not asked at every start.
        for what in [Face, NewEnrollment, Password, Unsupported, Models] {
            let mut setup = SetUp::after_start();
            assert_eq!(setup.next(&[Permission, what]), Step::Stop, "{what:?}");
        }
    }

    #[test]
    fn saying_no_ends_the_set_up() {
        use Missing::*;
        for (missing, step) in [
            (Vault, Step::Confirm),
            (Face, Step::Learn),
            (NewEnrollment, Step::Learn),
            (Password, Step::Password),
            (Camera, Step::Camera),
            (Setup, Step::Install),
        ] {
            let mut setup = SetUp::default();
            assert_eq!(setup.next(&[missing]), step);
            assert_eq!(setup.next(&[missing]), Step::Stop);
        }
    }

    #[test]
    fn what_cannot_be_helped_is_said_first() {
        use Missing::*;
        for why in [Unsupported, Models, Unreadable] {
            assert_eq!(
                SetUp::default().next(&[Vault, Face, why]),
                Step::Cannot(why)
            );
        }
    }

    #[test]
    fn the_menu_says_why_nothing_happens() {
        let on = |status: &Status, gate| note(status, gate, true);
        let mut status = Status::default();
        assert_eq!(on(&status, &Gate::NotRequired), None);
        status.error = Some("no camera".into());
        let last = on(&status, &Gate::NotRequired);
        assert_eq!(last.as_deref(), Some("Last Time: No camera."));
        status.paused = true;
        let away = on(&status, &Gate::Untrusted);
        assert_eq!(away.as_deref(), Some("Paused: Not at a Trusted Place"));
        status.missing = vec![Missing::Password, Missing::Vault];
        let vault = on(&status, &Gate::Untrusted);
        assert_eq!(
            vault.as_deref(),
            Some("Waiting for You to Confirm It's You")
        );
        assert_eq!(note(&status, &Gate::Untrusted, false), None);
        status.missing.push(Missing::Unsupported);
        assert!(note(&status, &Gate::Untrusted, false).is_some());
    }

    #[test]
    fn sudo_is_only_on_once_its_part_is_in() {
        let (events, _kept) = channel();
        let mut settings = FaceSettings::default();
        let mut face = FaceUnlock::new(events, settings);
        face.answered(Answer::SudoInstalled(Ok(Done::Canceled)), &mut settings);
        assert!(!settings.sudo);
        face.answered(Answer::SudoInstalled(Ok(Done::Yes)), &mut settings);
        assert!(settings.sudo);
    }

    #[test]
    fn errors_become_sentences() {
        assert_eq!(sentence("no camera"), "No camera.");
        assert_eq!(sentence("Already fine."), "Already fine.");
        assert_eq!(sentence(""), ".");
    }
}
