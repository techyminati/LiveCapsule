// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Battery of the current wireless output, common to every system.
//!
//! An output is reported at once, and again when a thread of its own learns the
//! charge. Both sends happen under one lock, so a late answer about an earlier
//! device can never follow the report of a newer one.

use capsule_core::{AudioOutput, PlatformEvent};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// Waits between the first looks, which span about ten seconds. Headphones often
/// report their charge only some seconds after connecting.
const RETRIES: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(3),
    Duration::from_secs(4),
];
const REFRESH: Duration = Duration::from_secs(300);

/// The device a lookup is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// What the system's battery source can be matched against.
    pub id: String,
    pub name: String,
}

struct Current {
    target: Target,
    battery: Option<u8>,
    looks: usize,
    due: Instant,
}

impl Current {
    fn delay(&self) -> Duration {
        let retry = RETRIES.get(self.looks.saturating_sub(1)).copied();
        retry.filter(|_| self.battery.is_none()).unwrap_or(REFRESH)
    }
}

#[derive(Default)]
struct State {
    /// What was last sent; `None` before the first event.
    sent: Option<Option<AudioOutput>>,
    /// Set while the output is one whose battery can be looked up.
    current: Option<Current>,
    /// Counts devices, to tell an answer about an earlier one.
    generation: u64,
}

/// A lookup that is waiting for its time.
struct Due {
    target: Target,
    generation: u64,
    at: Instant,
}

impl State {
    /// Takes the output the backend sees. Returns what to send, if anything, and
    /// whether the device to look up changed.
    fn set(
        &mut self,
        mut output: Option<AudioOutput>,
        id: Option<String>,
        now: Instant,
    ) -> (Option<Option<AudioOutput>>, bool) {
        let target = output
            .as_ref()
            .filter(|output| output.wireless)
            .zip(id)
            .map(|(output, id)| Target {
                id,
                name: output.name.clone(),
            });
        let changed = self.current.as_ref().map(|c| &c.target.id) != target.as_ref().map(|t| &t.id);
        if changed {
            self.generation += 1;
            self.current = target.map(|target| Current {
                target,
                battery: None,
                looks: 0,
                due: now,
            });
        } else if let (Some(current), Some(target)) = (&mut self.current, target) {
            current.target = target;
        }
        if let Some(output) = &mut output {
            output.battery = self.current.as_ref().and_then(|c| c.battery);
        }
        (self.changed(output), changed)
    }

    /// Takes the answer of a lookup, and returns what to send, if anything.
    fn found(
        &mut self,
        generation: u64,
        battery: Option<u8>,
        now: Instant,
    ) -> Option<Option<AudioOutput>> {
        if generation != self.generation {
            return None;
        }
        let current = self.current.as_mut()?;
        // A refresh that learns nothing keeps the last value.
        current.battery = battery.or(current.battery);
        current.looks += 1;
        current.due = now + current.delay();
        let mut output = self.sent.clone()??;
        output.battery = current.battery;
        self.changed(Some(output))
    }

    fn due(&self) -> Option<Due> {
        self.current.as_ref().map(|current| Due {
            target: current.target.clone(),
            generation: self.generation,
            at: current.due,
        })
    }

    fn changed(&mut self, output: Option<AudioOutput>) -> Option<Option<AudioOutput>> {
        if self.sent.as_ref() == Some(&output) {
            return None;
        }
        self.sent = Some(output.clone());
        Some(output)
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends the current output for a backend, and fills in its battery.
pub struct Outputs {
    state: Arc<Mutex<State>>,
    events: Sender<PlatformEvent>,
    wake: Sender<()>,
}

impl Outputs {
    /// `lookup` may take seconds: it runs on its own thread.
    pub fn new(
        events: Sender<PlatformEvent>,
        lookup: impl FnMut(&Target) -> Option<u8> + Send + 'static,
    ) -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let (wake, wakes) = mpsc::channel();
        let (shared, sender) = (state.clone(), events.clone());
        let worker = thread::Builder::new()
            .name("capsule-battery".into())
            .spawn(move || watch(&shared, &sender, &wakes, lookup));
        if let Err(error) = worker {
            log::warn!("cannot read headphone batteries: {error}");
        }
        Self {
            state,
            events,
            wake,
        }
    }

    /// Sends `output` if it differs from the last one sent. `id` is `None` for
    /// an output whose battery cannot be looked up. False when nobody listens.
    pub fn report(&self, output: Option<AudioOutput>, id: Option<String>) -> bool {
        let mut state = lock(&self.state);
        let (send, retarget) = state.set(output, id, Instant::now());
        if retarget {
            // Fails only without a worker, which was logged.
            let _ = self.wake.send(());
        }
        send.is_none_or(|output| self.events.send(PlatformEvent::Output(output)).is_ok())
    }
}

/// Runs until the `Outputs` is dropped.
fn watch(
    state: &Mutex<State>,
    events: &Sender<PlatformEvent>,
    wakes: &Receiver<()>,
    mut lookup: impl FnMut(&Target) -> Option<u8>,
) {
    loop {
        let due = lock(state).due();
        let Some(due) = due else {
            if wakes.recv().is_err() {
                return;
            }
            continue;
        };
        match wakes.recv_timeout(due.at.saturating_duration_since(Instant::now())) {
            Ok(()) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let battery = lookup(&due.target);
        let mut state = lock(state);
        if let Some(output) = state.found(due.generation, battery, Instant::now()) {
            if events.send(PlatformEvent::Output(output)).is_err() {
                return;
            }
        }
    }
}

/// The charge to show for a device's parts: the lower of those that report one.
/// Zero is what an earbud in its case, or an unread battery, shows.
pub fn lowest(parts: impl IntoIterator<Item = Option<u8>>) -> Option<u8> {
    parts
        .into_iter()
        .flatten()
        .filter(|percent| (1..=100).contains(percent))
        .min()
}

/// The first Bluetooth address in `text`, as `AA:BB:CC:DD:EE:FF`. Systems join
/// the pairs with colons, hyphens, or underscores.
// Windows matches by container instead.
#[cfg(any(not(windows), test))]
pub fn address(text: &str) -> Option<String> {
    text.as_bytes().windows(17).find_map(|window| {
        let separator = window[2];
        let shaped = matches!(separator, b':' | b'-' | b'_')
            && window.iter().enumerate().all(|(at, &byte)| {
                if at % 3 == 2 {
                    byte == separator
                } else {
                    byte.is_ascii_hexdigit()
                }
            });
        shaped.then(|| {
            window
                .iter()
                .enumerate()
                .map(|(at, &byte)| match at % 3 {
                    2 => ':',
                    _ => byte.to_ascii_uppercase().into(),
                })
                .collect()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use capsule_core::OutputKind;

    fn output(name: &str, wireless: bool, battery: Option<u8>) -> Option<AudioOutput> {
        Some(AudioOutput {
            name: name.into(),
            kind: OutputKind::Headphones,
            wireless,
            battery,
        })
    }

    fn connect(state: &mut State, name: &str, now: Instant) -> Option<Option<AudioOutput>> {
        state
            .set(output(name, true, None), Some(name.into()), now)
            .0
    }

    #[test]
    fn built_in_and_wired_outputs_are_never_looked_up() {
        let mut state = State::default();
        let now = Instant::now();
        let (sent, retarget) = state.set(output("Speakers", false, None), Some("x".into()), now);
        assert_eq!(sent, Some(output("Speakers", false, None)));
        assert!(!retarget && state.due().is_none());
        // Nor is a wireless one without anything to match it by.
        state.set(output("Living Room", true, None), None, now);
        assert!(state.due().is_none());
    }

    #[test]
    fn a_found_battery_is_sent_once_and_kept() {
        let mut state = State::default();
        let now = Instant::now();
        assert_eq!(
            connect(&mut state, "Buds", now),
            Some(output("Buds", true, None))
        );
        let due = state.due().expect("wireless");
        assert_eq!(due.at, now);
        assert_eq!(
            state.found(due.generation, Some(80), now),
            Some(output("Buds", true, Some(80)))
        );
        assert_eq!(state.due().map(|due| due.at), Some(now + REFRESH));
        assert_eq!(state.found(due.generation, Some(80), now), None);
        assert_eq!(state.found(due.generation, None, now), None);
        // The backend reporting the same device again changes nothing.
        assert_eq!(connect(&mut state, "Buds", now), None);
    }

    #[test]
    fn retries_cover_ten_seconds_then_slow_down() {
        let mut state = State::default();
        let start = Instant::now();
        connect(&mut state, "Buds", start);
        let mut at = start;
        let mut waits = Vec::new();
        for _ in 0..7 {
            let generation = state.due().expect("wireless").generation;
            assert_eq!(state.found(generation, None, at), None);
            let next = state.due().expect("wireless").at;
            waits.push((next - at).as_secs());
            at = next;
        }
        assert_eq!(waits, [1, 2, 3, 4, 300, 300, 300]);
    }

    #[test]
    fn an_answer_about_an_earlier_device_is_dropped() {
        let mut state = State::default();
        let now = Instant::now();
        connect(&mut state, "Buds", now);
        let old = state.due().expect("wireless").generation;
        connect(&mut state, "Cans", now);
        assert_eq!(state.found(old, Some(50), now), None);
        state.set(output("Speakers", false, None), None, now);
        assert_eq!(state.found(old + 1, Some(50), now), None);
        // Coming back starts over, without the old value.
        assert_eq!(
            connect(&mut state, "Buds", now),
            Some(output("Buds", true, None))
        );
    }

    #[test]
    fn the_output_goes_out_first_and_again_with_the_battery() {
        let (events, received) = mpsc::channel();
        let outputs = Outputs::new(events, |target| (target.id == "id").then_some(70));
        assert!(outputs.report(output("Buds", true, None), Some("id".into())));
        let next = || received.recv_timeout(Duration::from_secs(5)).ok();
        assert_eq!(
            next(),
            Some(PlatformEvent::Output(output("Buds", true, None)))
        );
        assert_eq!(
            next(),
            Some(PlatformEvent::Output(output("Buds", true, Some(70))))
        );
        drop(received);
        assert!(!outputs.report(None, None));
    }

    #[test]
    fn the_lowest_part_that_reports_counts() {
        assert_eq!(lowest([Some(80), Some(65)]), Some(65));
        assert_eq!(lowest([Some(0), Some(65), None]), Some(65));
        assert_eq!(lowest([Some(255), Some(0), None]), None);
    }

    #[test]
    fn finds_addresses_in_identifiers() {
        for text in [
            "0a-1b-2c-3d-4e-5f:output",
            "bluez_output.0A_1B_2C_3D_4E_5F.1",
            "0A:1B:2C:3D:4E:5F",
        ] {
            assert_eq!(
                address(text).as_deref(),
                Some("0A:1B:2C:3D:4E:5F"),
                "{text}"
            );
        }
        for text in [
            "",
            "front:0",
            "BuiltInSpeakerDevice",
            "0a-1b:2c-3d-4e-5f",
            "é",
        ] {
            assert_eq!(address(text), None, "{text}");
        }
    }
}
