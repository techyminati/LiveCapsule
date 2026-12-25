// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

// LiveCapsule: a dynamic island for laptops.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Connects the platform backends, the tray menu, and the island.

use capsule_core::*;
use capsule_shell::{
    autostart, instance, motion, settings,
    tray::{Tray, TrayAction, TrayState},
};
use capsule_ui::IslandView;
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
    settings: Settings,
    tray: Option<Tray>,
    tray_state: TrayState,
}

impl App {
    fn build(waker: Waker) -> Box<dyn Island> {
        let (sender, messages) = channel();

        let (events, platform_events) = channel();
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
        let tray_state = TrayState {
            show_island: settings.show_island,
            hide_when_idle: settings.hide_when_idle,
            show_lens: settings.show_lens,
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
            settings,
            tray,
            tray_state,
        })
    }

    fn send(&self, command: MediaCommand) {
        let _ = self.commands.send(command);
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
            TrayAction::ToggleIsland => {
                self.settings.show_island = !self.settings.show_island;
                self.settings_changed(now);
            }
            TrayAction::ToggleHideWhenIdle => {
                self.settings.hide_when_idle = !self.settings.hide_when_idle;
                self.settings_changed(now);
            }
            TrayAction::ToggleLens => {
                self.settings.show_lens = !self.settings.show_lens;
                self.settings_changed(now);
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
        if let Some(tray) = &mut self.tray {
            tray.update(self.tray_state);
        }
    }

    fn settings_changed(&mut self, now: Instant) {
        self.tray_state.show_island = self.settings.show_island;
        self.tray_state.hide_when_idle = self.settings.hide_when_idle;
        self.tray_state.show_lens = self.settings.show_lens;
        self.view.set_settings(self.settings, now);
        if let Err(error) = settings::save(&self.settings) {
            log::warn!("could not save settings: {error}");
        }
    }
}

impl Island for App {
    fn wake(&mut self, now: Instant) -> Flow {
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
        if let Some(command) = self.view.pointer(event, now) {
            self.send(command);
        }
        // The card can pause and cancel a timer.
        self.update_tray();
    }

    fn set_notch(&mut self, notch: Option<Notch>, now: Instant) {
        self.view.set_notch(notch, now);
    }

    fn draw(&mut self, canvas: &mut Canvas<'_>, now: Instant) {
        self.view.draw(canvas, now);
        // A timer can also end by itself.
        if self.tray_state.has_timer != self.view.has_timer() {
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
