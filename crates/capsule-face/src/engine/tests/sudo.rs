// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! `sudo`, asking a fake.

use super::*;
use crate::liveness::Cue;
use capsule_core::SudoStep::{self, Allowed, Asking, Failed, Scanning};

impl Sudo for Fake {
    fn watch(&self, _: Box<dyn Fn(SudoRequest) + Send>) {}
    fn listen(&self, on: bool) {
        self.world().sudo_listening = on;
    }
}

struct Caller {
    fake: Fake,
    id: usize,
    answered: bool,
}

impl SudoCaller for Caller {
    fn gone(&self) -> bool {
        self.fake.world().sudo_gone.contains(&self.id)
    }

    fn allow(mut self: Box<Self>, password: &Secret) {
        self.answered = true;
        let mut world = self.fake.world();
        assert!(!world.locked, "answered sudo behind the lock screen");
        assert_eq!(world.cameras_on, 0, "the camera is still on");
        let answer = Some(password.bytes().to_vec());
        world.sudo_answers.push((self.id, answer));
    }
}

impl Drop for Caller {
    fn drop(&mut self) {
        if !self.answered {
            self.fake.world().sudo_answers.push((self.id, None));
        }
    }
}

const YES: &[u8] = b"secret";

fn sudo_settings() -> FaceSettings {
    FaceSettings {
        sudo: true,
        ..settings()
    }
}

fn rig() -> Rig {
    Rig::with(sudo_settings())
}

impl Rig {
    /// `sudo` runs `apt update`, as the caller with this id.
    fn sudo(&mut self, id: usize) {
        let request = SudoRequest {
            command: "apt update".into(),
            caller: Box::new(Caller {
                fake: self.fake.clone(),
                id,
                answered: false,
            }),
        };
        self.world().inbox.send(Message::Sudo(request)).unwrap();
        self.core.step();
    }

    /// Asked, allowed, and the camera on.
    fn sudo_and_look(&mut self) {
        self.sudo(1);
        self.send(Command::AllowSudo);
    }

    fn steps(&self) -> Vec<Option<SudoStep>> {
        self.events
            .try_iter()
            .filter_map(|e| match e {
                PlatformEvent::Sudo(ask) => Some(ask.map(|a| a.step)),
                _ => None,
            })
            .collect()
    }

    fn answers(&self) -> Vec<(usize, Option<Vec<u8>>)> {
        self.world().sudo_answers.clone()
    }

    fn refused(&self) {
        assert_eq!(self.answers(), [(1, None)]);
        assert_eq!(self.world().cameras_on, 0);
        assert_eq!(self.typed(), 0);
    }
}

#[test]
fn no_camera_before_allow_and_the_password_after_a_match() {
    let mut rig = rig();
    rig.sudo(1);
    rig.pass(3000);
    assert_eq!(rig.world().opened, 0);
    assert!(rig.answers().is_empty());
    let asked = rig.events.try_iter().find_map(|e| match e {
        PlatformEvent::Sudo(Some(ask)) => Some(ask),
        _ => None,
    });
    let asked = asked.unwrap();
    assert_eq!((asked.command.as_str(), asked.step), ("apt update", Asking));

    rig.send(Command::AllowSudo);
    rig.pass(200);
    assert_eq!(rig.answers(), [(1, Some(YES.to_vec()))]);
    assert_eq!(rig.typed(), 0);
    assert!(!rig.on());
    rig.pass(900);
    assert_eq!(rig.steps(), [Some(Scanning), Some(Allowed)]);
    rig.pass(500);
    assert_eq!(rig.steps(), [None]);
    assert!(!rig
        .events
        .try_iter()
        .any(|e| e == PlatformEvent::FaceUnlocked));
    assert_eq!(rig.faces(), []);
}

#[test]
fn it_listens_only_while_both_switches_are_on() {
    let mut rig = Rig::new();
    assert!(!rig.world().sudo_listening);
    rig.send(Command::Settings(sudo_settings()));
    assert!(rig.world().sudo_listening);
    rig.send(Command::Settings(FaceSettings {
        enabled: false,
        ..sudo_settings()
    }));
    assert!(!rig.world().sudo_listening);
}

#[test]
fn what_cannot_be_done_now_is_refused_at_once() {
    let cases: [Break; 6] = [
        ("locked", |r| r.world().locked = true),
        ("off", |r| r.send(Command::Settings(settings()))),
        ("untrusted", |r| r.world().trusted = false),
        ("no password", |r| r.world().password = None),
        ("vault closed", |r| r.send(Command::CloseVault)),
        ("hung up", |r| r.world().sudo_gone.push(1)),
    ];
    for (name, spoil) in cases {
        let mut rig = rig();
        spoil(&mut rig);
        rig.sudo(1);
        assert_eq!(rig.answers(), [(1, None)], "{name}");
        assert_eq!(rig.steps(), [], "{name}");
        assert_eq!(rig.world().opened, 0, "{name}");
    }
}

#[test]
fn nothing_is_asked_during_an_enrollment_or_another_question() {
    let mut rig = rig();
    rig.send(Command::Enroll {
        name: "Sam".into(),
        replace: None,
    });
    rig.sudo(1);
    assert_eq!(rig.answers(), [(1, None)]);

    let mut rig = self::rig();
    rig.empty_room();
    rig.sudo(1);
    rig.sudo(2);
    assert_eq!(rig.answers(), [(2, None)]);
    rig.send(Command::AllowSudo);
    rig.sudo(3);
    assert_eq!(rig.answers(), [(2, None), (3, None)]);
    rig.owner_arrives();
    rig.pass(200);
    assert_eq!(rig.answers()[2], (1, Some(YES.to_vec())));
}

#[test]
fn every_way_of_taking_it_back_says_no() {
    let cases: [Break; 8] = [
        ("declined", |r| r.send(Command::DeclineSudo)),
        ("hung up", |r| {
            r.world().sudo_gone.push(1);
            r.pass(100);
        }),
        ("too long", |r| r.pass(28_100)),
        ("locked", |r| r.lock()),
        ("sleep", |r| r.event(LockEvent::Sleeping)),
        ("switched off", |r| r.send(Command::Settings(settings()))),
        ("vault closed", |r| r.send(Command::CloseVault)),
        ("left the place", |r| {
            r.world().trusted = false;
            r.send(Command::PlacesChanged);
        }),
    ];
    for (name, take_back) in cases {
        for allowed in [false, true] {
            let mut rig = rig();
            rig.empty_room();
            rig.sudo(1);
            if allowed {
                rig.send(Command::AllowSudo);
                rig.pass(100);
                assert!(rig.on(), "{name}");
            }
            // Looking gives up long before the question does.
            if name == "too long" && allowed {
                continue;
            }
            take_back(&mut rig);
            assert_eq!(rig.answers(), [(1, None)], "{name} {allowed}");
            assert_eq!(rig.world().cameras_on, 0, "{name} {allowed}");
            assert_eq!(rig.steps().last(), Some(&None), "{name} {allowed}");
            rig.owner_arrives();
            rig.send(Command::AllowSudo);
            rig.pass(500);
            assert_eq!(rig.answers(), [(1, None)], "{name} {allowed}");
            assert_eq!(rig.typed(), 0, "{name} {allowed}");
        }
    }
}

#[test]
fn a_lock_screen_without_a_word_takes_it_back_too() {
    let mut rig = rig();
    rig.empty_room();
    rig.sudo_and_look();
    rig.world().locked = true;
    rig.owner_arrives();
    rig.pass(300);
    rig.refused();
}

#[test]
fn what_happens_while_a_face_is_compared_is_heard_first() {
    let spoilers: [fn(&mut World); 5] = [
        |w| w.sudo_gone.push(1),
        |w| {
            w.locked = true;
            w.say(LockEvent::Locked);
        },
        |w| w.locked = true,
        |w| w.ask(Command::DeclineSudo),
        |w| w.trusted = false,
    ];
    for spoil in spoilers {
        // While the face is compared, and while the password is read.
        for reading in [false, true] {
            let mut rig = rig();
            rig.sudo(1);
            if reading {
                rig.world().on_password = Some(Box::new(spoil));
            } else {
                rig.world().on_embed = Some(Box::new(spoil));
            }
            rig.send(Command::AllowSudo);
            rig.pass(500);
            // Trust is asked before the password is read, and on every step.
            rig.refused();
        }
    }
}

#[test]
fn a_hang_up_during_the_scan_turns_the_camera_off() {
    let mut rig = rig();
    rig.empty_room();
    rig.sudo_and_look();
    rig.pass(200);
    assert!(rig.on());
    rig.world().sudo_gone.push(1);
    rig.pass(100);
    rig.refused();
}

#[test]
fn nobody_recognized_is_said_at_once_and_shown() {
    type Spoil = fn(&mut World);
    let cases: [(&str, Spoil, u64); 5] = [
        ("nobody", |w| w.people.clear(), 5100),
        (
            "stranger",
            |w| w.people = vec![(near(220.0), STRANGER)],
            2100,
        ),
        ("picture", |w| w.verdict = Verdict::Denied(Cue::Glare), 100),
        ("no camera", |w| w.camera_error = true, 100),
        (
            "frozen",
            |w| {
                w.frozen = true;
                w.people.clear();
            },
            3100,
        ),
    ];
    for (name, spoil, time) in cases {
        let mut rig = Rig::with(FaceSettings {
            retry_once: true,
            ..sudo_settings()
        });
        spoil(&mut rig.world());
        rig.sudo_and_look();
        rig.pass(time);
        rig.refused();
        assert_eq!(rig.steps().last(), Some(&Some(Failed)), "{name}");
        rig.pass(1600);
        assert_eq!(rig.steps(), [None], "{name}");
        rig.pass(8000);
        assert!(rig.world().opened <= 1, "{name}: no second try");
        assert_eq!(rig.faces(), [], "{name}");
    }
}

#[test]
fn a_new_question_may_replace_an_answer_still_shown() {
    let mut rig = rig();
    rig.sudo_and_look();
    rig.pass(200);
    let _ = rig.steps();
    rig.sudo(2);
    assert_eq!(rig.steps(), [Some(Asking)]);
    rig.pass(2000);
    assert_eq!(rig.world().opened, 1);
    rig.send(Command::AllowSudo);
    rig.pass(200);
    assert_eq!(rig.answers()[1], (2, Some(YES.to_vec())));
}

#[test]
fn a_click_meant_for_the_question_before_does_nothing() {
    let mut rig = rig();
    rig.sudo(1);
    rig.world().sudo_gone.push(1);
    rig.pass(100);
    rig.sudo(2);
    rig.send(Command::AllowSudo);
    rig.pass(200);
    assert_eq!(rig.world().opened, 0);
    rig.pass(400);
    rig.send(Command::AllowSudo);
    rig.pass(200);
    assert_eq!(rig.answers()[1], (2, Some(YES.to_vec())));
}

#[test]
fn a_stray_word_about_the_lock_does_not_stop_the_scan() {
    let mut rig = rig();
    rig.empty_room();
    rig.sudo_and_look();
    // Said to be locked, and it is not.
    rig.event(LockEvent::Woke);
    rig.pass(700);
    assert!(rig.on());
    rig.owner_arrives();
    rig.pass(200);
    assert_eq!(rig.answers(), [(1, Some(YES.to_vec()))]);
}

#[test]
fn the_lock_screen_works_as_before_after_sudo() {
    let mut rig = rig();
    rig.empty_room();
    rig.sudo_and_look();
    rig.owner_arrives();
    rig.lock_and_look();
    rig.pass(500);
    assert_eq!(rig.typed(), 1);
    assert_eq!(rig.answers(), [(1, None)]);
}

#[test]
fn a_dark_room_leaves_the_edges_alone() {
    let mut rig = rig();
    rig.world().gray = 0;
    rig.empty_room();
    rig.sudo_and_look();
    rig.pass(3000);
    assert!(lights(&rig).is_empty());
}

#[test]
fn a_used_vault_stays_open() {
    let mut rig = rig();
    let day = Duration::from_secs(24 * 60 * 60);
    let idle = u32::from(rig.core.settings.idle_days);
    assert!(idle > 1);
    rig.world().wall += day * (idle - 1);
    rig.sudo_and_look();
    rig.pass(200);
    rig.world().wall += day * (idle - 1);
    rig.pass(100);
    assert!(rig.world().open);
}
