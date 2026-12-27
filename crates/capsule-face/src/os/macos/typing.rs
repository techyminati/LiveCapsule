// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The order of the keys that type a password, and the guards around it. No
//! system calls, so every way it can be interrupted is tested.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Longer texts on one key event get cut off by the system.
const BATCH: usize = 20;
const KEY_PAUSE: Duration = Duration::from_millis(12);
const TEXT_PAUSE: Duration = Duration::from_millis(4);
/// The system may still say "locked" for a moment after the first typing has
/// unlocked, so a second one in that window would reach the desktop.
const COOLDOWN: Duration = Duration::from_secs(3);
/// How long after typing the keyboard counter may still move because of it.
const ECHO: Duration = Duration::from_millis(600);

/// UTF-16 pieces of at most [`BATCH`] units that never split a surrogate pair.
pub fn batches(mut units: &[u16]) -> impl Iterator<Item = &[u16]> {
    std::iter::from_fn(move || {
        if units.is_empty() {
            return None;
        }
        let mut end = units.len().min(BATCH);
        if end < units.len() && (0xD800..=0xDBFF).contains(&units[end - 1]) {
            end -= 1;
        }
        let (batch, rest) = units.split_at(end);
        units = rest;
        Some(batch)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key<'a> {
    Command,
    /// With Command: to the end of the field.
    Right,
    /// With Command: delete back to the start.
    Delete,
    Return,
    Text(&'a [u16]),
}

/// Where the keys go.
pub trait Keyboard {
    type Event;
    fn event(&mut self, key: Key, down: bool, command: bool) -> Option<Self::Event>;
    fn post(&mut self, event: &Self::Event);
    /// Whether the lock screen is still up. Asked before every key-down.
    fn locked(&mut self) -> bool;
    fn pause(&mut self, time: Duration);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// The lock screen went away.
    Unlocked,
    NoEvent,
}

/// Empties the field, types the password, and presses Return. Whatever was
/// pressed is released again, however this ends.
pub fn type_and_return<K: Keyboard>(keyboard: &mut K, password: &[u16]) -> Result<(), Stopped> {
    // Positional keys, the same on every layout, unlike Command-A.
    with_command(keyboard, Key::Right)?;
    with_command(keyboard, Key::Delete)?;
    for batch in batches(password) {
        stroke(keyboard, Key::Text(batch), false, TEXT_PAUSE)?;
    }
    // A stray Return is the worst that could reach the desktop.
    stroke(keyboard, Key::Return, false, KEY_PAUSE)
}

fn require<K: Keyboard>(keyboard: &mut K) -> Result<(), Stopped> {
    keyboard.locked().then_some(()).ok_or(Stopped::Unlocked)
}

/// Presses and releases one key. Both events are made first, so that a key
/// can never go down without its release at hand.
fn stroke<K: Keyboard>(
    keyboard: &mut K,
    key: Key,
    command: bool,
    pause: Duration,
) -> Result<(), Stopped> {
    let down = keyboard.event(key, true, command);
    let up = keyboard.event(key, false, command);
    let (down, up) = down.zip(up).ok_or(Stopped::NoEvent)?;
    require(keyboard)?;
    keyboard.post(&down);
    keyboard.pause(pause);
    keyboard.post(&up);
    keyboard.pause(pause);
    Ok(())
}

/// A real Command press around the key: some fields ignore the flag alone.
fn with_command<K: Keyboard>(keyboard: &mut K, key: Key) -> Result<(), Stopped> {
    let down = keyboard.event(Key::Command, true, true);
    let up = keyboard.event(Key::Command, false, false);
    let (down, up) = down.zip(up).ok_or(Stopped::NoEvent)?;
    require(keyboard)?;
    keyboard.post(&down);
    keyboard.pause(KEY_PAUSE);
    // No early return between here and the release of Command.
    let result = stroke(keyboard, key, true, KEY_PAUSE);
    keyboard.post(&up);
    keyboard.pause(KEY_PAUSE);
    result
}

/// Spent as soon as an unlock is announced. The announcement can be faked or
/// missed, so it only ever stops the typing and never allows it.
pub struct Guard<'a> {
    unlocks: &'a AtomicU64,
    at_start: u64,
}

impl<'a> Guard<'a> {
    /// Take this before the first key and hold it to the last.
    pub fn begin(unlocks: &'a AtomicU64) -> Self {
        Self {
            unlocks,
            at_start: unlocks.load(Ordering::SeqCst),
        }
    }

    /// `locked` is what the system says now.
    pub fn holds(&self, locked: impl FnOnce() -> bool) -> bool {
        self.unlocks.load(Ordering::SeqCst) == self.at_start && locked()
    }
}

/// Lets one typing run at a time, and not right after another.
pub struct Gate(Mutex<Turn>);

struct Turn {
    busy: bool,
    finished: Option<Instant>,
}

/// Held while typing.
pub struct Pass<'a>(&'a Gate);

impl Gate {
    pub const fn new() -> Self {
        Self(Mutex::new(Turn {
            busy: false,
            finished: None,
        }))
    }

    fn turn(&self) -> std::sync::MutexGuard<'_, Turn> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn enter(&self, now: Instant) -> Option<Pass<'_>> {
        let mut turn = self.turn();
        let recent = turn
            .finished
            .is_some_and(|at| now.saturating_duration_since(at) < COOLDOWN);
        if turn.busy || recent {
            return None;
        }
        turn.busy = true;
        Some(Pass(self))
    }

    /// Whether a key that went down at `at` may be the typing's own.
    pub fn echoing(&self, at: Instant) -> bool {
        let turn = self.turn();
        turn.busy
            || turn
                .finished
                .is_some_and(|end| at.saturating_duration_since(end) < ECHO)
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        let mut turn = self.0.turn();
        turn.busy = false;
        turn.finished = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    struct Sent {
        name: String,
        down: bool,
        command: bool,
    }

    #[derive(Default)]
    struct Fake {
        sent: Vec<Sent>,
        /// The lock screen is gone from this check on.
        gone_at: Option<usize>,
        checks: usize,
        /// Making this event fails.
        fail_at: Option<usize>,
        made: usize,
    }

    impl Keyboard for Fake {
        type Event = Sent;
        fn event(&mut self, key: Key, down: bool, command: bool) -> Option<Sent> {
            self.made += 1;
            let name = match key {
                Key::Text(units) => format!("text:{}", String::from_utf16(units).unwrap()),
                other => format!("{other:?}"),
            };
            (self.fail_at != Some(self.made)).then_some(Sent {
                name,
                down,
                command,
            })
        }
        fn post(&mut self, event: &Sent) {
            self.sent.push(event.clone());
        }
        fn locked(&mut self) -> bool {
            self.checks += 1;
            self.gone_at.is_none_or(|at| self.checks < at)
        }
        fn pause(&mut self, _time: Duration) {}
    }

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn released(sent: &[Sent]) -> bool {
        sent.iter().filter(|s| s.down).all(|down| {
            let count = |d: bool| {
                sent.iter()
                    .filter(|s| s.name == down.name && s.down == d)
                    .count()
            };
            count(true) == count(false)
        })
    }

    #[test]
    fn clears_the_field_then_types_then_returns() {
        let mut fake = Fake::default();
        type_and_return(&mut fake, &units("secret")).unwrap();
        let names: Vec<_> = fake
            .sent
            .iter()
            .map(|s| (s.name.as_str(), s.down, s.command))
            .collect();
        assert_eq!(
            names,
            [
                ("Command", true, true),
                ("Right", true, true),
                ("Right", false, true),
                ("Command", false, false),
                ("Command", true, true),
                ("Delete", true, true),
                ("Delete", false, true),
                ("Command", false, false),
                ("text:secret", true, false),
                ("text:secret", false, false),
                ("Return", true, false),
                ("Return", false, false),
            ]
        );
        // One check for every key that went down.
        assert_eq!(fake.checks, fake.sent.iter().filter(|s| s.down).count());
    }

    #[test]
    fn losing_the_lock_screen_stops_at_once_and_holds_nothing_down() {
        let password = units(&"x".repeat(50));
        for gone_at in 1..=8 {
            let mut fake = Fake {
                gone_at: Some(gone_at),
                ..Fake::default()
            };
            let result = type_and_return(&mut fake, &password);
            assert_eq!(result, Err(Stopped::Unlocked), "at {gone_at}");
            let downs = fake.sent.iter().filter(|s| s.down).count();
            assert_eq!(downs, gone_at - 1);
            assert!(released(&fake.sent), "at {gone_at}");
        }
    }

    #[test]
    fn a_missing_event_holds_nothing_down() {
        let password = units("secret");
        for fail_at in 1..=12 {
            let mut fake = Fake {
                fail_at: Some(fail_at),
                ..Fake::default()
            };
            let result = type_and_return(&mut fake, &password);
            assert_eq!(result, Err(Stopped::NoEvent), "at {fail_at}");
            assert!(released(&fake.sent), "at {fail_at}");
        }
    }

    #[test]
    fn batches_keep_surrogate_pairs_together() {
        for text in [
            String::new(),
            "abc".into(),
            "a".repeat(20),
            "a".repeat(41),
            format!("{}😀{}", "a".repeat(19), "b".repeat(5)),
            "😀".repeat(25),
            format!("a{}", "😀".repeat(25)),
        ] {
            let all = units(&text);
            let pieces: Vec<_> = batches(&all).collect();
            assert!(pieces.iter().all(|p| !p.is_empty() && p.len() <= BATCH));
            // Fails on half a pair.
            assert!(pieces.iter().all(|p| String::from_utf16(p).is_ok()));
            assert_eq!(pieces.concat(), all);
        }
    }

    #[test]
    fn a_guard_is_spent_by_one_announced_unlock() {
        let unlocks = AtomicU64::new(4);
        let guard = Guard::begin(&unlocks);
        assert!(guard.holds(|| true));
        assert!(!guard.holds(|| false));
        unlocks.fetch_add(1, Ordering::SeqCst);
        assert!(!guard.holds(|| true));
        assert!(Guard::begin(&unlocks).holds(|| true));
    }

    #[test]
    fn one_typing_at_a_time_and_none_right_after() {
        let gate = Gate::new();
        let start = Instant::now();
        assert!(!gate.echoing(start));
        let pass = gate.enter(start).unwrap();
        assert!(gate.enter(start + COOLDOWN * 2).is_none());
        assert!(gate.echoing(start + COOLDOWN * 2));
        drop(pass);
        let end = Instant::now();
        assert!(gate.enter(end).is_none());
        // A press during the typing counts as its own, however late it is seen.
        assert!(gate.echoing(start));
        assert!(gate.echoing(end));
        assert!(!gate.echoing(end + ECHO));
        assert!(gate.enter(end + COOLDOWN).is_some());
    }
}
