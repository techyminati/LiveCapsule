// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Answering `sudo`: the island asks, and only after the person allows it does
//! the camera go on. Everything that is not a match in time is a no, and `sudo`
//! asks for the password itself.

use super::{Core, Purpose, Scan};
use crate::vault::Secret;
use capsule_core::{PlatformEvent, SudoAsk, SudoStep};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

/// `sudo` itself gives up after 30 seconds.
const PATIENCE: Duration = Duration::from_secs(28);
const ALLOWED_HOLD: Duration = Duration::from_millis(1200);
const FAILED_HOLD: Duration = Duration::from_millis(1500);
/// A click that was meant for the question before must not allow the next one.
const REPLACED: Duration = Duration::from_secs(1);
const CLICK_GUARD: Duration = Duration::from_millis(500);
/// How soon a `sudo` that gave up is noticed.
pub(super) const POLL: Duration = Duration::from_millis(100);

/// Where `sudo` asks. A socket on macOS, or a fake.
pub trait Sudo: Send + Sync {
    /// Who hears the requests. Called once, before anything is listened for.
    fn watch(&self, asked: Box<dyn Fn(SudoRequest) + Send>);
    fn listen(&self, on: bool);
}

/// The `sudo` that waits. Dropping it says no.
pub trait SudoCaller: Send {
    /// Whether it has stopped waiting.
    fn gone(&self) -> bool;
    fn allow(self: Box<Self>, password: &Secret);
}

pub struct SudoRequest {
    /// What is about to run, already safe to show.
    pub command: String,
    pub caller: Box<dyn SudoCaller>,
}

pub(super) struct Question {
    id: u64,
    command: String,
    step: SudoStep,
    /// `None` once answered.
    caller: Option<Box<dyn SudoCaller>>,
    /// When to give up waiting, or to put the answer away.
    until: Instant,
    allow_from: Instant,
}

impl Question {
    fn open(&self) -> bool {
        matches!(self.step, SudoStep::Asking | SudoStep::Scanning)
    }
}

/// Only macOS has one.
pub(super) fn system(folder: &Path) -> Arc<dyn Sudo> {
    #[cfg(target_os = "macos")]
    return Arc::new(crate::os::sudo::Server::new(folder));
    #[cfg(not(target_os = "macos"))]
    {
        let _ = folder;
        struct Nobody;
        impl Sudo for Nobody {
            fn watch(&self, _: Box<dyn Fn(SudoRequest) + Send>) {}
            fn listen(&self, _: bool) {}
        }
        Arc::new(Nobody)
    }
}

impl Core {
    pub(super) fn sudo_asked(&mut self, request: SudoRequest) {
        self.check_sudo();
        let busy = self.question.as_ref().is_some_and(Question::open)
            || self.enrollment.is_some()
            || self.scan.is_some();
        // Returning drops the request, which says no without a delay.
        if busy
            || self.stopped
            || self.sleeping
            || !self.settings.sudo
            || self.parts.lock.is_locked()
            || !self.ready()
            || !self.parts.vault.has_password()
            || request.caller.gone()
        {
            return;
        }
        self.generation += 1;
        let now = self.clock.now();
        let replaces = self
            .withdrawn
            .is_some_and(|at| now.duration_since(at) < REPLACED);
        self.question = Some(Question {
            id: self.generation,
            command: request.command,
            step: SudoStep::Asking,
            caller: Some(request.caller),
            until: now + PATIENCE,
            allow_from: if replaces { now + CLICK_GUARD } else { now },
        });
        self.tell_sudo();
    }

    pub(super) fn allow_sudo(&mut self) {
        self.check_sudo();
        let now = self.clock.now();
        let asking = self
            .question
            .as_ref()
            .is_some_and(|q| q.step == SudoStep::Asking && now >= q.allow_from);
        if !asking {
            return;
        }
        if self.enrollment.is_some() || self.scan.is_some() || !self.ready() {
            return self.put_away_sudo();
        }
        self.generation += 1;
        self.scan = Some(Scan::new(Purpose::Sudo, self.generation, now));
        if let Some(question) = &mut self.question {
            question.step = SudoStep::Scanning;
        }
        self.tell_sudo();
    }

    /// Takes the question back if it can no longer be answered, and puts an
    /// answer away that has been shown long enough.
    pub(super) fn check_sudo(&mut self) {
        let Some(question) = &self.question else {
            return;
        };
        let off = !self.settings.enabled || !self.settings.sudo;
        let due = self.clock.now() >= question.until;
        let scanning = matches!(&self.scan, Some(s) if s.purpose == Purpose::Sudo);
        let over = off
            || due
            || self.parts.lock.is_locked()
            || question.open()
                && (question.caller.as_ref().is_none_or(|c| c.gone())
                    || !self.parts.vault.is_open()
                    || !self.parts.places.allow()
                    || question.step == SudoStep::Scanning && !scanning);
        if over {
            self.put_away_sudo();
        }
    }

    /// Says no, unless it has been answered already.
    pub(super) fn withdraw_sudo(&mut self) {
        if self.question.as_ref().is_some_and(Question::open) {
            self.put_away_sudo();
        }
    }

    /// The camera off, the question gone. An unanswered one is a no.
    pub(super) fn put_away_sudo(&mut self) {
        self.end_sudo_scan();
        let Some(question) = self.question.take() else {
            return;
        };
        if question.open() {
            self.withdrawn = Some(self.clock.now());
        }
        drop(question);
        let _ = self.events.send(PlatformEvent::Sudo(None));
    }

    pub(super) fn sudo_failed(&mut self) {
        self.end_sudo_scan();
        let until = self.clock.now() + FAILED_HOLD;
        if let Some(question) = &mut self.question {
            question.caller = None;
            question.step = SudoStep::Failed;
            question.until = until;
            self.tell_sudo();
        }
    }

    /// The face matched.
    pub(super) fn let_sudo_through(&mut self) {
        // The camera goes off first. The scan stays until the answer is out, so
        // that the question still counts as being worked on.
        if let Some(scan) = &mut self.scan {
            scan.camera = None;
        }
        let Some(id) = self.question.as_ref().map(|q| q.id) else {
            return self.end_sudo_scan();
        };
        let password = match self.parts.vault.password() {
            Ok(password) if !password.bytes().is_empty() => password,
            _ => {
                self.fail("the password could not be read".into());
                return self.sudo_failed();
            }
        };
        // Reading it may have taken a while.
        self.drain();
        self.check_sudo();
        let now = self.clock.now();
        let Some(question) = self.question.as_mut().filter(|q| q.id == id) else {
            return;
        };
        let Some(caller) = question.caller.take() else {
            return;
        };
        caller.allow(&password);
        question.step = SudoStep::Allowed;
        question.until = now + ALLOWED_HOLD;
        self.end_sudo_scan();
        self.used = Some(self.clock.wall());
        self.error = None;
        self.changed = true;
        self.tell_sudo();
    }

    fn end_sudo_scan(&mut self) {
        if matches!(&self.scan, Some(scan) if scan.purpose == Purpose::Sudo) {
            self.scan = None;
        }
    }

    fn tell_sudo(&self) {
        let ask = self.question.as_ref().map(|q| SudoAsk {
            command: q.command.clone(),
            step: q.step,
        });
        let _ = self.events.send(PlatformEvent::Sudo(ask));
    }
}
