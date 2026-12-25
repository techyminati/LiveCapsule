// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

// LiveCapsule: a dynamic island for laptops.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Connects the platform backends, the tray menu, and the island.

use capsule_core::*;
use capsule_platform::{calendar, updates, Switch};
use capsule_shell::{
    autostart, instance, motion, open, settings,
    tray::{Tray, TrayAction, TrayState},
};
use capsule_ui::{Action, IslandView};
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

struct App {
    view: IslandView,
    messages: Receiver<Message>,
    commands: Sender<MediaCommand>,
    calendar: Switch,
    updates: Switch,
    settings: Settings,
    /// The page of a newer version, once one is known.
    release: Option<String>,
    tray: Option<Tray>,
    tray_state: TrayState,
}

impl App {
    fn build(waker: Waker) -> Box<dyn Island> {
        let (sender, messages) = channel();

        let (events, platform_events) = channel();
        let calendar = calendar::spawn(events.clone());
        let updates = updates::spawn(events.clone(), env!("CARGO_PKG_VERSION"));
        let controller = capsule_platform::spawn(events);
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
        updates.set(settings.check_for_updates);
        let tray_state = TrayState {
            settings,
            open_at_login: autostart::is_enabled(),
            ..TrayState::default()
        };
        let on_action = Arc::new(move |action| {
            if sender.send(Message::Tray(action)).is_ok() {
                waker();
            }
        });
        let tray = Tray::new(tray_state, on_action)
            .map_err(|error| log::warn!("no tray icon: {error}"))
            .ok();

        Box::new(App {
            view: IslandView::new(settings, motion::reduced(), Instant::now()),
            messages,
            commands,
            calendar,
            updates,
            settings,
            release: None,
            tray,
            tray_state,
        })
    }

    fn send(&self, command: MediaCommand) {
        let _ = self.commands.send(command);
    }

    fn act(&self, action: Option<Action>) {
        match action {
            Some(Action::Media(command)) => self.send(command),
            Some(Action::Open(address)) => {
                if let Err(error) = open::url(&address) {
                    log::warn!("could not open a page: {error}");
                }
            }
            None => {}
        }
    }

    fn platform(&mut self, event: PlatformEvent, now: Instant) {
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
            PlatformEvent::Meeting(meeting) => self.view.set_meeting(meeting, now),
            PlatformEvent::Update(release) => {
                self.release = release.as_ref().map(|r| r.url.clone());
                self.view.set_release(release, now);
            }
        }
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
            TrayAction::CancelTimer => self.view.cancel_timer(now),
            TrayAction::JoinMeeting => {
                let link = self.view.join_meeting(now);
                self.act(link.map(Action::Open));
            }
            TrayAction::GetUpdate => self.act(self.release.clone().map(Action::Open)),
            TrayAction::SetCalendarLink => set_calendar_link(),
            TrayAction::ToggleIsland => self.change(now, |s| s.show_island = !s.show_island),
            TrayAction::ShowOn(display) => self.change(now, |s| s.display = display),
            TrayAction::ToggleHideWhenIdle => {
                self.change(now, |s| s.hide_when_idle = !s.hide_when_idle);
            }
            TrayAction::ToggleHideInFullscreen => {
                self.change(now, |s| s.hide_in_fullscreen = !s.hide_in_fullscreen);
            }
            TrayAction::ToggleSongTitles => {
                self.change(now, |s| s.show_song_titles = !s.show_song_titles);
            }
            TrayAction::ToggleLens => self.change(now, |s| s.show_lens = !s.show_lens),
            TrayAction::ToggleMeetings => {
                self.change(now, |s| s.show_meetings = !s.show_meetings);
                self.calendar.set(self.settings.show_meetings);
                if self.settings.show_meetings {
                    ask_for_calendar_link();
                }
            }
            TrayAction::ToggleUpdates => {
                self.change(now, |s| s.check_for_updates = !s.check_for_updates);
                self.updates.set(self.settings.check_for_updates);
            }
            TrayAction::ToggleOpenAtLogin => {
                if let Err(error) = autostart::set_enabled(!self.tray_state.open_at_login) {
                    log::warn!("could not change open at login: {error}");
                }
                self.tray_state.open_at_login = autostart::is_enabled();
            }
            TrayAction::Quit => return Flow::Exit,
        }
        Flow::Continue
    }

    fn update_tray(&mut self) {
        self.tray_state.has_timer = self.view.has_timer();
        self.tray_state.can_join = self.view.can_join();
        self.tray_state.has_update = self.release.is_some();
        if let Some(tray) = &mut self.tray {
            tray.update(self.tray_state);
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
            match message {
                Message::Platform(event) => self.platform(event, now),
                Message::Tray(action) => {
                    if self.tray_action(action, now) == Flow::Exit {
                        return Flow::Exit;
                    }
                }
            }
        }
        self.update_tray();
        Flow::Continue
    }

    fn pointer(&mut self, event: PointerEvent, now: Instant) {
        self.view.set_clock(now, now_ms());
        let action = self.view.pointer(event, now);
        self.act(action);
        // The card can pause and cancel a timer, and join a meeting.
        self.update_tray();
    }

    fn set_notch(&mut self, notch: Option<Notch>, now: Instant) {
        self.view.set_notch(notch, now);
    }

    fn placement(&self) -> Placement {
        Placement {
            display: self.settings.display,
            watch_fullscreen: self.settings.hide_in_fullscreen,
        }
    }

    fn set_covered(&mut self, covered: bool, now: Instant) {
        self.view.set_clock(now, now_ms());
        self.view.set_covered(covered, now);
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, now: Instant) {
        self.view.set_clock(now, now_ms());
        self.view.draw(canvas, now);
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
    if std::env::args()
        .nth(1)
        .is_some_and(|a| a == "--version" || a == "-V")
    {
        println!("LiveCapsule {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    env_logger::init();
    let Some(_instance) = instance::acquire() else {
        eprintln!("LiveCapsule is already running.");
        return ExitCode::SUCCESS;
    };
    match capsule_window::run(Box::new(App::build)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("LiveCapsule could not start: {error}");
            ExitCode::FAILURE
        }
    }
}
