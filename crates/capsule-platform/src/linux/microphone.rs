// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The default source's mute, through `pactl`.
//!
//! The `audio` module owns the `pactl subscribe` child and says here when a
//! source may have changed.

use super::audio::pactl;
use crate::linux_sound as sound;
use crate::microphone::Report;
use capsule_core::PlatformEvent;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread;

enum Message {
    Changed,
    /// There is no sound server.
    Gone,
    Mute(bool),
}

static WORKER: Mutex<Option<Sender<Message>>> = Mutex::new(None);

fn tell(message: Message) {
    let worker = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(worker) = worker.as_ref() {
        // Fails only when nobody listens for the microphone any more.
        let _ = worker.send(message);
    }
}

pub(super) fn changed() {
    tell(Message::Changed);
}

pub(super) fn gone() {
    tell(Message::Gone);
}

pub fn spawn(events: Sender<PlatformEvent>, requests: Receiver<bool>) {
    let (sender, inbox) = mpsc::channel();
    // Registered before the first read, so no change falls between.
    *WORKER.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender.clone());
    thread::spawn(move || {
        for mute in requests {
            if sender.send(Message::Mute(mute)).is_err() {
                break;
            }
        }
    });
    thread::spawn(move || run(Report::new(events), &inbox));
}

fn run(mut report: Report, inbox: &Receiver<Message>) {
    if !report.send(read().flatten()) {
        return;
    }
    while let Ok(first) = inbox.recv() {
        let mut server = None;
        let mut mute = None;
        // One change often raises several messages.
        for message in std::iter::once(first).chain(inbox.try_iter()) {
            match message {
                Message::Changed => server = Some(true),
                Message::Gone => server = Some(false),
                Message::Mute(on) => mute = Some(on),
            }
        }
        if let Some(mute) = mute {
            apply(mute);
            server = Some(true);
        }
        let muted = match server {
            // A failed query keeps the last state.
            Some(true) => read(),
            Some(false) => Some(None),
            None => None,
        };
        if muted.is_some_and(|muted| !report.send(muted)) {
            return;
        }
    }
}

/// The outer `None` is a failed query, the inner one no microphone.
fn read() -> Option<Option<bool>> {
    let default = pactl(&["get-default-source"])
        .map(|name| name.trim().to_owned())
        .or_else(|| sound::default_source(&pactl(&["info"])?).map(str::to_owned))?;
    let sources = pactl(&["list", "sources"])?;
    Some(sound::source_muted(&sources, &default))
}

fn apply(mute: bool) {
    // Asked now: a monitor source records what plays, so it is left alone.
    if read().flatten().is_none() {
        return;
    }
    let value = if mute { "1" } else { "0" };
    if pactl(&["set-source-mute", "@DEFAULT_SOURCE@", value]).is_none() {
        log::warn!("cannot change the microphone's mute");
    }
}
