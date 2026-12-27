// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Trusted places: when switched on, a face may only unlock on a Wi-Fi network
//! or at a location the person has trusted. It only ever takes away: nothing
//! here allows an unlock that would not happen with places off.
//!
//! The app starts one [`Monitor`], reports [`Monitor::sleeping`],
//! [`Monitor::woke`], and [`Monitor::refresh`] (when the screen locks), and
//! asks [`Monitor::allows_unlock`] before it looks and before it unlocks.
//!
//! The network name is all that is compared, so anyone can broadcast a trusted
//! one. Names and coordinates are never logged.
//!
//! - macOS: CoreWLAN and CoreLocation, with one permission for both. They are
//!   driven from the main thread, so its run loop has to be running, and
//!   [`Monitor::add_location`] must not be called on it.
//! - Windows: the WLAN API and `Windows.Devices.Geolocation`. The location
//!   permission covers both, as newer Windows wants it for the network name.
//! - Linux: NetworkManager and GeoClue. Neither has a permission to ask for
//!   here; without one of them its kind of rule is never met.

mod choices;
mod core;

pub use choices::{Choices, Location, DEFAULT_RADIUS, RADII};

use self::core::Core;
use crate::os;
use std::{
    fmt,
    path::PathBuf,
    sync::{
        mpsc::{self, RecvTimeoutError, Sender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

/// How long to wait for a fix when a location is added.
const FIX_TIMEOUT: Duration = Duration::from_secs(15);
const FIX_POLL: Duration = Duration::from_millis(200);
/// How often the thread looks at the clock while places are on.
const BEAT: Duration = Duration::from_secs(5);
/// Time beyond a beat that can only mean the computer slept, or that the thread
/// is stuck.
const GAP: Duration = Duration::from_secs(20);

/// Why a place is trusted.
#[derive(Clone, PartialEq, Eq)]
pub enum Reason {
    Network(String),
    Location(String),
}

/// Without the names, so that a logged gate tells nothing.
impl fmt::Debug for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Network(_) => "Network",
            Self::Location(_) => "Location",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// Places are off.
    NotRequired,
    Trusted(Reason),
    /// Asleep, or just woken: what was known before no longer counts, and what
    /// is true now is not confirmed yet. Blocks, and is only shown differently.
    Pending,
    Untrusted,
    /// Places are on and the system does not let us check them.
    NoPermission,
}

impl Gate {
    pub fn allows_unlock(&self) -> bool {
        matches!(self, Self::NotRequired | Self::Trusted(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Permission {
    Granted,
    Denied,
    /// Not asked yet, not known yet, or not looked at because places are off.
    #[default]
    Undetermined,
}

/// What the settings show.
#[derive(Clone, PartialEq)]
pub struct State {
    pub gate: Gate,
    pub permission: Permission,
    /// The network this computer is on; only known while places are on.
    pub network: Option<String>,
    /// [`Monitor::turn_on`] is waiting for the permission.
    pub turning_on: bool,
    /// The saved file could not be read, so places count as on with nothing
    /// trusted until something is changed.
    pub unreadable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceError {
    NoPermission,
    NoNetwork,
    NoFix,
    /// How accurate the fix was, in meters.
    Inaccurate(u32),
    Save(String),
}

impl fmt::Display for PlaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPermission => f.write_str("LiveCapsule needs access to your location."),
            Self::NoNetwork => f.write_str("Not connected to Wi-Fi."),
            Self::NoFix => f.write_str(
                "Couldn't find this computer's location. Make sure Wi-Fi is on and try again.",
            ),
            Self::Inaccurate(meters) => write!(
                f,
                "This computer's location is only accurate to about {meters} m right now. \
                 Choose a larger radius or try again."
            ),
            Self::Save(error) => write!(f, "Couldn't save: {error}"),
        }
    }
}

impl std::error::Error for PlaceError {}

/// One position, and how far off it may be.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Fix {
    pub latitude: f64,
    pub longitude: f64,
    /// Meters.
    pub accuracy: f64,
    /// When it was taken.
    pub at: Instant,
}

impl Fix {
    /// From the system's wall clock. None for a time that cannot be right,
    /// which could make an old fix look new.
    pub fn stamped(
        now: Instant,
        latitude: f64,
        longitude: f64,
        accuracy: f64,
        taken: SystemTime,
    ) -> Option<Self> {
        let age = match SystemTime::now().duration_since(taken) {
            Ok(age) => age,
            Err(ahead) if ahead.duration() < Duration::from_secs(5) => Duration::ZERO,
            Err(_) => return None,
        };
        Some(Self {
            latitude,
            longitude,
            accuracy,
            at: now.checked_sub(age)?,
        })
    }
}

/// Called by a system when something it watches may have changed.
pub(crate) type Changed = Arc<dyn Fn() + Send + Sync>;

/// What a system knows about where it is. No call may wait for the main thread,
/// which may itself be waiting for the monitor.
pub(crate) trait Source {
    /// Watches for changes while `places` is true, and for movement while
    /// `location` is true. Called again and again with what is wanted now.
    fn watch(&mut self, places: bool, location: bool);
    fn permission(&mut self) -> Permission;
    /// Asks, or shows where to allow it.
    fn ask_permission(&mut self);
    /// The name of the Wi-Fi network in use.
    fn network(&mut self) -> Option<String>;
    /// Asks for a new position, which [`Source::fix`] gives once it is there.
    fn request_fix(&mut self);
    /// The newest position, however old.
    fn fix(&mut self, now: Instant) -> Option<Fix>;
    /// Positions are refused although the permission looks fine.
    fn location_refused(&self) -> bool {
        false
    }
}

struct Published {
    state: State,
    /// When the thread last confirmed it.
    seen: SystemTime,
}

impl Published {
    /// An answer that was not confirmed for a while may be from before a sleep
    /// nobody told us about.
    fn state(&self) -> State {
        let mut state = self.state.clone();
        let stale = self.seen.elapsed().map_or(true, |age| age > BEAT + GAP);
        if stale && state.gate != Gate::NotRequired {
            state.gate = Gate::Pending;
        }
        state
    }
}

fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends the answer back, once the new state is published.
type Answer = Box<dyn FnOnce()>;
type Job = Box<dyn FnOnce(&mut Core, Instant) -> Answer + Send>;

enum Message {
    Job(Job),
    Changed,
    Stop,
}

pub struct Monitor {
    jobs: Sender<Message>,
    published: Arc<Mutex<Published>>,
}

impl Monitor {
    /// Reads `places.json` in `dir` and works out the first answer. `changed`
    /// runs on the monitor's thread whenever the state changes; it may read
    /// [`Monitor::state`] but must not call anything else here.
    pub fn start(dir: PathBuf, changed: impl Fn(&State) + Send + 'static) -> Self {
        // Blocks until the thread says otherwise, also if it cannot run.
        let published = Arc::new(Mutex::new(Published {
            state: State {
                gate: Gate::Untrusted,
                permission: Permission::Undetermined,
                network: None,
                turning_on: false,
                unreadable: false,
            },
            seen: SystemTime::now(),
        }));
        let (jobs, inbox) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let shared = published.clone();
        let own = jobs.clone();
        let spawned = thread::Builder::new().name("places".into()).spawn(move || {
            let notify: Changed = Arc::new(move || {
                let _ = own.send(Message::Changed);
            });
            let mut core = Core::load(dir, os::places::system(notify), Instant::now());
            publish(&mut core, &shared, &changed);
            let _ = ready.send(());
            loop {
                let wait = core.wait(Instant::now());
                let before = SystemTime::now();
                let message = match wait {
                    Some(wait) => inbox.recv_timeout(wait),
                    None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                let now = Instant::now();
                if wait.is_some_and(|wait| before.elapsed().is_ok_and(|gone| gone > wait + GAP)) {
                    core.slept(now);
                }
                let answer = match message {
                    Ok(Message::Job(job)) => Some(job(&mut core, now)),
                    Ok(Message::Changed) | Err(RecvTimeoutError::Timeout) => {
                        core.update(now);
                        None
                    }
                    Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                };
                publish(&mut core, &shared, &changed);
                if let Some(answer) = answer {
                    answer();
                }
            }
            core.stop();
        });
        if let Err(error) = spawned {
            log::warn!("cannot watch for trusted places: {error}");
        }
        let _ = started.recv();
        Self { jobs, published }
    }

    pub fn state(&self) -> State {
        hold(&self.published).state()
    }

    pub fn gate(&self) -> Gate {
        self.state().gate
    }

    pub fn allows_unlock(&self) -> bool {
        self.gate().allows_unlock()
    }

    pub fn current_network(&self) -> Option<String> {
        self.state().network
    }

    /// Runs `job` on the monitor's thread. None if that thread is gone.
    fn ask<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Core, Instant) -> T + Send + 'static,
    ) -> Option<T> {
        let (reply, answer) = mpsc::channel();
        let job: Job = Box::new(move |core, now| {
            let value = job(core, now);
            Box::new(move || {
                let _ = reply.send(value);
            })
        });
        self.jobs.send(Message::Job(job)).ok()?;
        answer.recv().ok()
    }

    fn edit(
        &self,
        job: impl FnOnce(&mut Core, Instant) -> Result<(), PlaceError> + Send + 'static,
    ) -> Result<(), PlaceError> {
        self.ask(job)
            .unwrap_or_else(|| Err(PlaceError::Save("places are not running".into())))
    }

    /// What is saved. None only if the monitor's thread is gone.
    pub fn choices(&self) -> Option<Choices> {
        self.ask(|core, _| core.choices().clone())
    }

    /// Changes and saves the choices.
    pub fn change(
        &self,
        change: impl FnOnce(&mut Choices) + Send + 'static,
    ) -> Result<(), PlaceError> {
        self.edit(|core, now| core.change(now, change))
    }

    /// Asks for the permission if needed, then switches places on and trusts
    /// the current network, so that nothing stops working where one is now.
    pub fn turn_on(&self) {
        self.ask(|core, now| core.turn_on(now));
    }

    /// Gives up a [`Monitor::turn_on`] that still waits for the permission, so
    /// that allowing it later for another reason switches nothing on.
    pub fn cancel_turn_on(&self) {
        self.ask(|core, now| core.cancel_turn_on(now));
    }

    pub fn turn_off(&self) -> Result<(), PlaceError> {
        self.edit(|core, now| {
            core.cancel_turn_on(now);
            core.change(now, |choices| choices.on = false)
        })
    }

    pub fn ask_permission(&self) {
        self.ask(|core, _| core.ask_permission());
    }

    pub fn add_current_network(&self) -> Result<(), PlaceError> {
        self.edit(Core::add_network)
    }

    pub fn remove_network(&self, name: &str) -> Result<(), PlaceError> {
        let name = name.to_owned();
        self.change(move |choices| choices.networks.retain(|n| *n != name))
    }

    /// Trusts a circle of `radius` meters around here. Blocks for up to 15 s.
    pub fn add_location(&self, name: &str, radius: u32) -> Result<(), PlaceError> {
        let name = name.to_owned();
        self.edit(Core::begin_locate)?;
        let deadline = Instant::now() + FIX_TIMEOUT;
        let found = loop {
            match self.ask(Core::poll_locate).flatten() {
                Some(found) => break found,
                None if Instant::now() >= deadline => {
                    break Err(self
                        .ask(|core, _| core.no_fix())
                        .unwrap_or(PlaceError::NoFix));
                }
                None => thread::sleep(FIX_POLL),
            }
        };
        let added = self.edit(move |core, now| core.add_location(now, &name, radius, found?));
        self.ask(Core::end_locate);
        added
    }

    /// By its place in [`Choices::locations`].
    pub fn remove_location(&self, index: usize) -> Result<(), PlaceError> {
        self.change(move |choices| {
            if index < choices.locations.len() {
                choices.locations.remove(index);
            }
        })
    }

    /// The computer is going to sleep. Blocks until that counts.
    pub fn sleeping(&self) {
        self.ask(|core, now| core.sleep(now));
    }

    /// The computer or its display is back on.
    pub fn woke(&self) {
        self.ask(|core, now| core.wake(now));
    }

    /// Looks again, so that the answer is current when it is about to matter.
    pub fn refresh(&self) {
        self.ask(|core, now| core.refresh(now));
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.jobs.send(Message::Stop);
    }
}

fn publish(core: &mut Core, published: &Mutex<Published>, changed: &dyn Fn(&State)) {
    let state = core.state(Instant::now());
    let differs = {
        let mut published = hold(published);
        published.seen = SystemTime::now();
        let differs = published.state != state;
        published.state = state.clone();
        differs
    };
    if differs {
        log::debug!("trusted places: {:?}", state.gate);
        changed(&state);
    }
}
