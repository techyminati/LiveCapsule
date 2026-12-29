// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

// LiveCapsule: a dynamic island for laptops.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Connects the platform backends, the tray menu, and the island.

mod face;

use capsule_core::*;
use capsule_platform::{alarm, calendar, downloads, microphone, updates, Switch};
use capsule_shell::{
    autostart, clock, instance, motion, open, prompt,
    reminder::{self, Busy, Record},
    restart::{restart, UPDATED},
    settings,
    tray::{Focus, Tray, TrayAction, TrayState, Updates},
};
use capsule_ui::{Action, IslandView};
use face::FaceUnlock;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{
    mpsc::{channel, Receiver, Sender},
    Arc,
};
use std::time::{Duration, Instant};

enum Message {
    Platform(PlatformEvent),
    Tray(TrayAction),
}

/// How long after the start an update may first be installed unasked.
const SETTLE: Duration = Duration::from_secs(60);

struct App {
    view: IslandView,
    messages: Receiver<Message>,
    /// For what the app starts later.
    events: Sender<PlatformEvent>,
    commands: Sender<MediaCommand>,
    calendar: Switch,
    updates: updates::Updates,
    /// Whether the last look for a newer version worked, once there was one.
    looked: Option<bool>,
    /// Someone waits to hear about it.
    looking: bool,
    /// For an answer that comes later.
    on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
    downloads: Switch,
    /// On while the microphone is muted.
    microphone: Switch,
    settings: Settings,
    face: FaceUnlock,
    /// What the face unlock shows on the lock screen.
    scan: FaceScan,
    /// The edges of the screen are lit for it.
    edge_light: bool,
    /// A newer version, once one is known.
    release: Option<Release>,
    /// The newer version is on its way, and whether nobody asked for it.
    updating: Option<bool>,
    /// An update that is in place and waits for a good moment to start.
    installed: Option<PathBuf>,
    /// Whether this copy can replace itself unasked, once that was looked into.
    unattended: Option<bool>,
    /// What outlasts a restart about the newer version, and as last saved.
    record: Record,
    saved: Record,
    alarm: Option<u64>,
    /// Before this, the backends may not have reported what is going on.
    settled: Instant,
    /// The minute that the clock on the island reads, since the epoch.
    minute: u64,
    tray: Option<Tray>,
    tray_state: TrayState,
}

impl App {
    /// `updated` when this version has just replaced an older one.
    fn build(waker: Waker, updated: bool) -> Box<dyn Island> {
        let (sender, messages) = channel();

        let (events, platform_events) = channel();
        let calendar = calendar::spawn(events.clone());
        let updates = updates::spawn(events.clone(), env!("CARGO_PKG_VERSION"));
        let downloads = downloads::spawn(events.clone());
        let microphone = microphone::spawn(events.clone());
        let controller = capsule_platform::spawn(events.clone());
        let forward = sender.clone();
        let wake = waker.clone();
        std::thread::spawn(move || {
            for event in platform_events {
                if forward.send(Message::Platform(event)).is_err() {
                    return;
                }
                wake();
            }
        });

        // Players can take seconds to answer, so commands never run on the
        // window's thread.
        let (commands, pending) = channel::<MediaCommand>();
        std::thread::spawn(move || {
            for command in pending {
                if let Err(error) = controller.send(command) {
                    log::warn!("{command:?} failed: {error}");
                }
            }
        });

        let settings = settings::load();
        calendar.set(settings.show_meetings);
        updates.watch(settings.check_for_updates);
        downloads.set(settings.show_downloads);
        let tray_state = TrayState {
            settings,
            open_at_login: autostart::is_enabled(),
            ..TrayState::default()
        };
        let on_action: Arc<dyn Fn(TrayAction) + Send + Sync> = Arc::new(move |action| {
            if sender.send(Message::Tray(action)).is_ok() {
                waker();
            }
        });
        let tray = Tray::new(tray_state.clone(), on_action.clone())
            .map_err(|error| log::warn!("no tray icon: {error}"))
            .ok();

        let face = FaceUnlock::new(events.clone(), settings.face);
        let record = reminder::load();
        let now = Instant::now();
        let mut view = IslandView::new(settings, motion::reduced(), now);
        if updated {
            view.set_updated(env!("CARGO_PKG_VERSION"), now);
        }
        Box::new(App {
            view,
            messages,
            events,
            commands,
            calendar,
            updates,
            looked: None,
            looking: false,
            on_action,
            downloads,
            microphone,
            settings,
            face,
            scan: FaceScan::Hidden,
            edge_light: false,
            release: None,
            updating: None,
            installed: None,
            unattended: None,
            saved: record.clone(),
            record,
            alarm: None,
            settled: now + SETTLE,
            minute: 0,
            tray,
            tray_state,
        })
    }

    fn send(&self, command: MediaCommand) {
        let _ = self.commands.send(command);
    }

    fn act(&mut self, action: Option<Action>, now: Instant) {
        let opened = match action {
            Some(Action::Media(command)) => {
                self.send(command);
                Ok(())
            }
            Some(Action::Mute(muted)) => {
                self.microphone.set(muted);
                Ok(())
            }
            Some(Action::Open(address)) => open::url(&address),
            Some(Action::OpenFile(path)) => open::file(&path),
            Some(Action::Reveal(path)) => open::reveal(&path),
            Some(Action::Update) => {
                self.update(now);
                Ok(())
            }
            Some(Action::ScanFace) => {
                self.face.scan(&self.settings.face);
                Ok(())
            }
            Some(Action::CancelEnrolling) => {
                self.face.cancel_enrolling();
                Ok(())
            }
            Some(Action::AllowSudo) => {
                self.face.answer_sudo(true);
                Ok(())
            }
            Some(Action::DeclineSudo) => {
                self.face.answer_sudo(false);
                Ok(())
            }
            None => Ok(()),
        };
        if let Err(error) = opened {
            log::warn!("could not open a page or file: {error}");
        }
    }

    /// Answers whoever asked for a newer version, in a dialog: the island may
    /// be hidden, and the menu has closed.
    fn say_what_was_found(&self, worked: bool) {
        const CURRENT: &str = env!("CARGO_PKG_VERSION");
        if self.updating.is_some() {
            return;
        }
        if !worked {
            return prompt::tell(
                "Couldn't Check for Updates",
                "GitHub could not be reached. Check your internet connection and try again.",
            );
        }
        let Some(release) = &self.release else {
            return prompt::tell(
                "You're Up to Date",
                &format!("LiveCapsule {CURRENT} is the newest version."),
            );
        };
        let question = prompt::Question {
            title: format!("LiveCapsule {} Is Available", release.version),
            detail: format!(
                "You have version {CURRENT}. The new one is downloaded and installed for you, \
                 and then LiveCapsule starts again."
            ),
            button: "Update Now".into(),
            destructive: false,
        };
        let on_action = self.on_action.clone();
        prompt::confirm(question, move |agreed| {
            if agreed {
                on_action(TrayAction::Update);
            }
        });
    }

    /// Installs the newer version, as someone asked.
    fn update(&mut self, now: Instant) {
        self.start_update(false, now);
    }

    /// Fetches and installs the newer version, or starts the one in place.
    fn start_update(&mut self, unasked: bool, now: Instant) {
        let version = self.release.as_ref().map(|r| r.version.clone());
        let Some(version) = version.filter(|_| self.updating.is_none()) else {
            return;
        };
        self.updating = Some(unasked);
        if let Some(app) = self.installed.take() {
            // Comes back to `updating`, which can end the app.
            let _ = self
                .events
                .send(PlatformEvent::Updating(Updating::Installed(app)));
            return;
        }
        self.record.trying(&version, &chrono::Local::now());
        // Before anything can go wrong, so that it is not tried in a loop.
        self.save_record();
        updates::install(self.events.clone(), version);
        self.view.set_updating(Some(0.0), now);
    }

    fn updating(&mut self, step: Updating, now: Instant) -> Flow {
        if let Updating::Downloading(share) = step {
            self.view.set_updating(Some(share), now);
            return Flow::Continue;
        }
        let unasked = self.updating.take() == Some(true);
        match step {
            // A timer may have started while it was on its way.
            Updating::Installed(app) if unasked && self.busy(now).any() => {
                self.installed = Some(app);
                self.view.set_updating(None, now);
            }
            Updating::Installed(app) => match restart(&app) {
                Ok(()) => return Flow::Exit,
                // It runs from the next start.
                Err(error) => {
                    log::warn!("{error}");
                    self.release = None;
                    self.view.set_release(None, now);
                    self.view.set_updating(None, now);
                }
            },
            // Nobody asked, so nothing opens. The reminder takes over.
            Updating::ByHand if unasked => {
                self.unattended = Some(false);
                self.view.set_updating(None, now);
            }
            Updating::Failed if unasked => self.view.set_updating(None, now),
            Updating::Failed if self.settings.show_island => self.view.update_failed(now),
            // The page has it for every system. Nothing else would show that an
            // update failed while the island is off.
            _ => {
                self.view.set_updating(None, now);
                let page = self.release.as_ref().map(|r| r.url.clone());
                self.act(page.map(Action::Open), now);
            }
        }
        Flow::Continue
    }

    fn busy(&self, now: Instant) -> Busy {
        Busy {
            timer: self.view.has_timer(),
            files: self.view.has_files(),
            download: self.view.has_downloads(),
            meeting: self.view.meeting_close(now),
            card: self.view.has_card() || self.face.is_busy(),
        }
    }

    /// Installs a newer version unasked, or reminds of it, when the time is
    /// right for either. Cheap enough to call after anything that happens.
    fn follow_update(&mut self, now: Instant) {
        let time = chrono::Local::now();
        let mut alarm = None;
        let release = self.release.as_ref().map(|r| r.version.clone());
        if let Some(version) = release.filter(|_| self.settings.check_for_updates) {
            self.note_reminded(&version, &time);
            self.record.settle(&time);
            // A new version may need the person, to allow something again, with
            // nobody there to see it at the lock screen. So with face unlock on,
            // an update only happens when they ask for it.
            let alone = !self.settings.face.enabled;
            let unasked = self.record.takes_care(
                &self.settings,
                &version,
                alone && self.installed.is_some(),
                || alone && *self.unattended.get_or_insert_with(updates::installs_itself),
                &time,
            );
            if unasked || self.updating.is_some() {
                self.view.forget_reminder();
                if unasked && now < self.settled {
                    alarm = Some(now_ms() + (self.settled - now).as_millis() as u64);
                } else if unasked && !self.busy(now).any() {
                    self.start_update(true, now);
                }
            } else if !self.view.reminding() {
                // A version not spoken of yet is news at once.
                if self.record.version != version || self.record.check(&time, reminder::random()) {
                    self.view.remind(now);
                    self.note_reminded(&version, &time);
                }
                if !self.view.reminding() {
                    alarm = self.record.due_ms();
                }
            }
            self.save_record();
        } else {
            self.view.forget_reminder();
        }
        if self.alarm != alarm {
            self.alarm = alarm;
            alarm::set(alarm);
        }
    }

    fn note_reminded(&mut self, version: &str, time: &chrono::DateTime<chrono::Local>) {
        if self.view.take_reminded() {
            self.record.shown(version, time, reminder::random());
        }
    }

    fn save_record(&mut self) {
        if self.record == self.saved {
            return;
        }
        self.saved.clone_from(&self.record);
        if let Err(error) = reminder::save(&self.record) {
            log::warn!("could not note the update: {error}");
        }
    }

    fn platform(&mut self, event: PlatformEvent, now: Instant) -> Flow {
        match event {
            PlatformEvent::Media(media) => {
                self.tray_state.has_media = media.is_some();
                self.tray_state.playing = media.as_ref().is_some_and(|m| m.playing);
                self.tray_state.can_next = media.as_ref().is_some_and(|m| m.can_next);
                self.tray_state.can_previous = media.as_ref().is_some_and(|m| m.can_previous);
                self.view.set_media(media, now);
            }
            PlatformEvent::Power(power) => self.view.set_power(power, now),
            PlatformEvent::Volume(volume) => self.view.set_volume(volume, now),
            PlatformEvent::Output(output) => self.view.set_output(output, now),
            PlatformEvent::Privacy(privacy) => self.view.set_privacy(privacy, now),
            PlatformEvent::Microphone(muted) => {
                self.tray_state.microphone = muted;
                self.view.set_microphone(muted, now);
            }
            // One that was on its way when the person turned them off.
            PlatformEvent::Downloads(_) | PlatformEvent::Downloaded(_)
                if !self.settings.show_downloads => {}
            PlatformEvent::Downloads(downloads) => self.view.set_downloads(downloads, now),
            PlatformEvent::Downloaded(file) => self.view.set_downloaded(file, now),
            PlatformEvent::Meeting(meeting) => self.view.set_meeting(meeting, now),
            PlatformEvent::Update(release) => {
                self.release.clone_from(&release);
                if release.is_none() {
                    // Also when nobody looks any more, which says nothing about
                    // what there is.
                    self.looked = None;
                }
                // Whoever asked is told in a moment, and does not need the
                // reminder as well.
                if let Some(release) = release.as_ref().filter(|_| self.looking) {
                    let time = chrono::Local::now();
                    self.record
                        .shown(&release.version, &time, reminder::random());
                }
                self.view.set_release(release, now);
            }
            PlatformEvent::LookedForUpdate { asked, worked } => {
                self.looked = Some(worked);
                if asked {
                    self.looking = false;
                    self.say_what_was_found(worked);
                }
            }
            PlatformEvent::Updating(step) => return self.updating(step, now),
            PlatformEvent::Face(scan) => {
                self.scan = scan;
                self.view.set_face(scan, self.settings.face.style, now);
            }
            PlatformEvent::Enrolling(enrolling) => self.view.set_enrolling(enrolling, now),
            PlatformEvent::Sudo(ask) => self.view.set_sudo(ask, now),
            PlatformEvent::EdgeLight(on) => self.edge_light = on,
            PlatformEvent::FaceUnlocked => self.face.unlocked(&self.settings.face),
            PlatformEvent::FaceChanged => {
                let mut settings = self.settings.face;
                self.face.follow(&mut settings);
                self.change_face(settings, now);
            }
            // `wake` looks at the time after every event.
            PlatformEvent::Alarm => {}
        }
        Flow::Continue
    }

    fn tray_action(&mut self, action: TrayAction, now: Instant) -> Flow {
        match action {
            TrayAction::PlayPause => self.send(MediaCommand::Toggle),
            TrayAction::Next => self.send(MediaCommand::Next),
            TrayAction::Previous => self.send(MediaCommand::Previous),
            TrayAction::StartTimer(minutes) => {
                let length = Duration::from_secs(u64::from(minutes) * 60);
                self.view.start_timer(length, now);
            }
            TrayAction::StartFocus(focus) => {
                let (work, rest, rounds) = match focus {
                    Focus::Short => (25, 5, 4),
                    Focus::Long => (50, 10, 2),
                };
                let minutes = |count: u64| Duration::from_secs(count * 60);
                self.view
                    .start_focus(minutes(work), minutes(rest), rounds, now);
            }
            TrayAction::SkipPhase => self.view.skip_phase(now),
            TrayAction::CancelTimer => self.view.cancel_timer(now),
            TrayAction::OpenShelf => self.view.open_shelf(now),
            TrayAction::ClearShelf => self.view.clear_shelf(now),
            TrayAction::ToggleMicrophone => self.act(self.view.toggle_microphone(), now),
            TrayAction::JoinMeeting => {
                let link = self.view.join_meeting(now);
                self.act(link.map(Action::Open), now);
            }
            TrayAction::Update => self.update(now),
            TrayAction::SetCalendarLink => set_calendar_link(),
            TrayAction::ToggleIsland => self.change(now, |s| s.show_island = !s.show_island),
            TrayAction::ShowOn(display) => self.change(now, |s| s.display = display),
            TrayAction::ToggleHideWhenIdle => {
                self.change(now, |s| s.hide_when_idle = !s.hide_when_idle);
            }
            TrayAction::ToggleHideInFullscreen => {
                self.change(now, |s| s.hide_in_fullscreen = !s.hide_in_fullscreen);
            }
            TrayAction::ToggleOpenOnHover => {
                self.change(now, |s| s.open_on_hover = !s.open_on_hover);
            }
            TrayAction::ToggleSongTitles => {
                self.change(now, |s| s.show_song_titles = !s.show_song_titles);
            }
            TrayAction::ToggleLens => self.change(now, |s| s.show_lens = !s.show_lens),
            TrayAction::ToggleDownloads => {
                self.change(now, |s| s.show_downloads = !s.show_downloads);
                self.downloads.set(self.settings.show_downloads);
                self.view.set_downloads(Vec::new(), now);
            }
            TrayAction::ToggleMeetings => {
                self.change(now, |s| s.show_meetings = !s.show_meetings);
                self.calendar.set(self.settings.show_meetings);
                if self.settings.show_meetings {
                    ask_for_calendar_link();
                }
            }
            TrayAction::CheckForUpdates if !self.looking => {
                self.looking = true;
                self.updates.look();
            }
            TrayAction::CheckForUpdates => {}
            TrayAction::ToggleUpdates => {
                self.change(now, |s| s.check_for_updates = !s.check_for_updates);
                self.updates.watch(self.settings.check_for_updates);
            }
            TrayAction::ToggleAutoUpdate => {
                self.change(now, |s| s.update_automatically = !s.update_automatically);
            }
            TrayAction::ToggleOpenAtLogin => {
                if let Err(error) = autostart::set_enabled(!self.tray_state.open_at_login) {
                    log::warn!("could not change open at login: {error}");
                    prompt::tell("Couldn't Change Open at Login", &error);
                }
                self.tray_state.open_at_login = autostart::is_enabled();
            }
            TrayAction::Face(action) => {
                let mut settings = self.settings.face;
                self.face.act(action, &mut settings);
                self.change_face(settings, now);
            }
            TrayAction::Quit => return Flow::Exit,
        }
        Flow::Continue
    }

    fn update_tray(&mut self) {
        self.tray_state.has_timer = self.view.has_timer();
        self.tray_state.has_focus = self.view.has_focus();
        self.tray_state.has_files = self.view.has_files();
        self.tray_state.can_join = self.view.can_join();
        self.tray_state.has_update = self.release.is_some() && self.updating.is_none();
        self.tray_state.updates = match (&self.release, self.looked) {
            _ if self.updating.is_some() => Updates::Installing,
            _ if self.looking => Updates::Looking,
            (Some(release), _) => Updates::Found(release.version.clone()),
            (None, Some(true)) => Updates::Newest,
            (None, Some(false)) => Updates::Unreachable,
            (None, None) => Updates::Unknown,
        };
        self.tray_state.face = self.face.state(&self.settings.face);
        if let Some(tray) = &mut self.tray {
            tray.update(self.tray_state.clone());
        }
    }

    fn change_face(&mut self, face: FaceSettings, now: Instant) {
        if face != self.settings.face {
            self.change(now, |settings| settings.face = face);
        }
    }

    fn change(&mut self, now: Instant, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        self.tray_state.settings = self.settings;
        self.view.set_settings(self.settings, now);
        if let Err(error) = settings::save(&self.settings) {
            log::warn!("could not save settings: {error}");
        }
    }
}

impl Island for App {
    fn wake(&mut self, now: Instant) -> Flow {
        self.view.set_clock(now, now_ms());
        while let Ok(message) = self.messages.try_recv() {
            let flow = match message {
                Message::Platform(event) => self.platform(event, now),
                Message::Tray(action) => self.tray_action(action, now),
            };
            if flow == Flow::Exit {
                return Flow::Exit;
            }
        }
        self.follow_update(now);
        self.face.look_for_cameras(&self.settings.face, now);
        self.update_tray();
        Flow::Continue
    }

    fn pointer(&mut self, event: PointerEvent, now: Instant) {
        self.view.set_clock(now, now_ms());
        let action = self.view.pointer(event, now);
        self.act(action, now);
        self.follow_update(now);
        // The card can pause and cancel a timer, and join a meeting.
        self.update_tray();
    }

    fn files(&mut self, event: FileDrag, now: Instant) {
        self.view.set_clock(now, now_ms());
        self.view.files(event, now);
        self.follow_update(now);
        self.update_tray();
    }

    fn take_drag(&mut self) -> Option<Vec<PathBuf>> {
        self.view.take_drag(Instant::now())
    }

    fn set_notch(&mut self, notch: Option<Notch>, now: Instant) {
        self.view.set_notch(notch, now);
    }

    fn placement(&self) -> Placement {
        Placement {
            display: self.settings.display,
            watch_fullscreen: self.settings.hide_in_fullscreen,
            // Only the face unlock belongs there: not a song, and not a meeting.
            above_lock_screen: self.settings.face.style != FaceStyle::Hidden
                && self.scan != FaceScan::Hidden,
            edge_light: self.edge_light,
        }
    }

    fn set_covered(&mut self, covered: bool, now: Instant) {
        self.view.set_clock(now, now_ms());
        self.view.set_covered(covered, now);
        self.follow_update(now);
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, now: Instant) {
        let wall = now_ms();
        self.view.set_clock(now, wall);
        if self.view.at_home() && self.minute != wall / 60_000 {
            self.minute = wall / 60_000;
            self.view.set_today(clock::today());
        }
        self.view.draw(canvas, now);
        // An alert, a card, or a timer may just have ended.
        self.follow_update(now);
        // A timer can also end by itself, and a meeting come near.
        if self.tray_state.has_timer != self.view.has_timer()
            || self.tray_state.can_join != self.view.can_join()
        {
            self.update_tray();
        }
    }

    fn next_frame(&self, now: Instant) -> NextFrame {
        self.view.next_frame(now)
    }

    fn hit_region(&self) -> Rect {
        self.view.hit_region()
    }
}

/// Windows and Linux read calendars through a private link in a text file.
/// Without one, switching meetings on would do nothing.
#[cfg(not(target_os = "macos"))]
fn ask_for_calendar_link() {
    if !calendar::has_link() {
        set_calendar_link();
    }
}

#[cfg(target_os = "macos")]
fn ask_for_calendar_link() {}

#[cfg(not(target_os = "macos"))]
fn set_calendar_link() {
    match calendar::prepare_link_file().and_then(|file| open::text(&file)) {
        Ok(()) => {}
        Err(error) => log::warn!("could not open the calendar link file: {error}"),
    }
}

#[cfg(target_os = "macos")]
fn set_calendar_link() {}

fn main() -> ExitCode {
    // Installs or removes the sign-in part, as an administrator.
    #[cfg(windows)]
    if let Some(code) = capsule_face::setup_command() {
        return ExitCode::from(code);
    }
    let option = std::env::args().nth(1).unwrap_or_default();
    if option == "--version" || option == "-V" {
        println!("LiveCapsule {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    env_logger::init();
    let updated = option == UPDATED;
    // The copy that this one replaces may still be on its way out.
    let patience = Duration::from_secs(if updated { 15 } else { 0 });
    let Some(_instance) = instance::acquire(patience) else {
        eprintln!("LiveCapsule is already running.");
        return ExitCode::SUCCESS;
    };
    if updated {
        updates::clean_up();
    }
    #[cfg(target_os = "macos")]
    autostart::update_agent();
    match capsule_window::run(Box::new(move |waker| App::build(waker, updated))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("LiveCapsule could not start: {error}");
            ExitCode::FAILURE
        }
    }
}
