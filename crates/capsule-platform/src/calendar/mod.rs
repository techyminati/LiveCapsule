// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The next meeting in the person's calendar. macOS asks EventKit; Windows and
//! Linux read the private calendar links the person put in `calendar.txt`.

#[cfg(any(windows, target_os = "linux", test))]
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
mod feed;
#[cfg(any(windows, target_os = "linux", test))]
mod ics;
mod link;
#[cfg(target_os = "macos")]
mod macos;

use crate::Switch;
use capsule_core::{now_ms, Meeting, PlatformEvent, MEETING_LATE_MS};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

const DAY_MS: u64 = 24 * 60 * 60_000;
/// The longest the worker sleeps. A timer may stand still while the machine
/// does, so this also bounds how stale the island is after sleep.
const CHECK_EVERY: Duration = Duration::from_secs(60);

/// Reads nothing, and asks for no permission, until it is switched on.
pub fn spawn(events: Sender<PlatformEvent>) -> Switch {
    let (switch, switched) = Switch::new();
    let (messages, inbox) = channel();
    let forward = messages.clone();
    start("calendar-switch", move || {
        for on in switched {
            if forward.send(Message::Switch(on)).is_err() {
                break;
            }
        }
    });
    start("calendar", move || {
        #[cfg(target_os = "macos")]
        run(&inbox, &events, &mut macos::Calendar::new(messages));
        #[cfg(any(windows, target_os = "linux"))]
        {
            drop(messages);
            run(&inbox, &events, &mut feed::Feeds::system());
        }
    });
    switch
}

/// Where the calendar links are kept, for the app to show or open.
#[cfg(any(windows, target_os = "linux"))]
pub fn link_file() -> Option<std::path::PathBuf> {
    feed::link_file()
}

fn start(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new().name(name.into()).spawn(work) {
        log::warn!("could not start the {name} thread: {error}");
    }
}

enum Message {
    Switch(bool),
    /// The calendar, or the permission to read it, is not what it was.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Changed,
}

trait Source {
    /// The next meeting as of `now`. Called only while switched on.
    fn next(&mut self, now: u64) -> Option<Meeting>;
    /// Forgets what was read.
    fn off(&mut self);
}

fn run(inbox: &Receiver<Message>, events: &Sender<PlatformEvent>, source: &mut impl Source) {
    let mut on = false;
    let mut shown: Option<Meeting> = None;
    loop {
        let first = if on {
            match inbox.recv_timeout(sleep_for(shown.as_ref(), now_ms())) {
                Ok(message) => Some(message),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match inbox.recv() {
                Ok(message) => Some(message),
                Err(_) => return,
            }
        };
        for message in first.into_iter().chain(inbox.try_iter()) {
            if let Message::Switch(wanted) = message {
                on = wanted;
            }
        }
        let next = if on {
            source.next(now_ms())
        } else {
            source.off();
            None
        };
        if next != shown {
            shown = next;
            if events.send(PlatformEvent::Meeting(shown.clone())).is_err() {
                return;
            }
        }
    }
}

/// Until the shown meeting stops being the next one, or the next routine look.
fn sleep_for(shown: Option<&Meeting>, now: u64) -> Duration {
    let change = shown.and_then(|meeting| {
        let gone = meeting
            .ends_at_ms
            .min(meeting.starts_at_ms + MEETING_LATE_MS);
        gone.checked_sub(now)
    });
    change.map_or(CHECK_EVERY, |ms| {
        Duration::from_millis(ms.max(200)).min(CHECK_EVERY)
    })
}

/// Picks from events that are neither all-day, cancelled, nor declined.
fn choose<'a>(meetings: impl IntoIterator<Item = &'a Meeting>, now: u64) -> Option<Meeting> {
    meetings
        .into_iter()
        .filter(|m| {
            m.ends_at_ms > now
                && m.starts_at_ms.saturating_add(MEETING_LATE_MS) > now
                && m.starts_at_ms <= now.saturating_add(DAY_MS)
        })
        .min_by_key(|m| (m.starts_at_ms, m.link.is_none(), &m.title, &m.id))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;
    const MINUTE: u64 = 60_000;

    fn meeting(id: &str, starts_at_ms: u64, link: Option<&str>) -> Meeting {
        Meeting {
            id: id.into(),
            title: id.into(),
            starts_at_ms,
            ends_at_ms: starts_at_ms + 30 * MINUTE,
            link: link.map(str::to_string),
        }
    }

    fn chosen(meetings: &[Meeting]) -> Option<&str> {
        let next = choose(meetings, NOW)?;
        meetings.iter().find(|m| m.id == next.id).map(|m| &*m.id)
    }

    #[test]
    fn takes_the_earliest_within_a_day() {
        let later = meeting("later", NOW + 60 * MINUTE, None);
        let sooner = meeting("sooner", NOW + 10 * MINUTE, None);
        assert_eq!(chosen(&[later, sooner]), Some("sooner"));
        assert_eq!(chosen(&[meeting("far", NOW + DAY_MS + 1, None)]), None);
        assert_eq!(chosen(&[meeting("edge", NOW + DAY_MS, None)]), Some("edge"));
    }

    #[test]
    fn keeps_a_late_meeting_only_for_a_while() {
        let late = meeting("late", NOW - MEETING_LATE_MS + 1, None);
        assert_eq!(chosen(&[late]), Some("late"));
        assert_eq!(
            chosen(&[meeting("gone", NOW - MEETING_LATE_MS, None)]),
            None
        );
        let mut over = meeting("over", NOW - 2 * MINUTE, None);
        over.ends_at_ms = NOW - MINUTE;
        assert_eq!(chosen(&[over]), None);
    }

    #[test]
    fn prefers_the_one_with_a_link() {
        let without = meeting("a", NOW + MINUTE, None);
        let with = meeting("b", NOW + MINUTE, Some("https://zoom.us/j/1"));
        assert_eq!(chosen(&[without, with]), Some("b"));
    }

    #[test]
    fn sleeps_until_the_shown_meeting_changes() {
        let soon = meeting("m", NOW - MEETING_LATE_MS + 1000, None);
        assert_eq!(sleep_for(Some(&soon), NOW), Duration::from_secs(1));
        assert_eq!(sleep_for(None, NOW), CHECK_EVERY);
        let far = meeting("m", NOW + DAY_MS, None);
        assert_eq!(sleep_for(Some(&far), NOW), CHECK_EVERY);
    }

    struct Fixed(Option<Meeting>);

    impl Source for Fixed {
        fn next(&mut self, _now: u64) -> Option<Meeting> {
            self.0.clone()
        }
        fn off(&mut self) {}
    }

    #[test]
    fn reports_only_changes_and_clears_once() {
        let meeting = meeting("m", now_ms() + 60 * MINUTE, None);
        let (messages, inbox) = channel();
        let (events, received) = channel();
        let shown = meeting.clone();
        let worker = std::thread::spawn(move || run(&inbox, &events, &mut Fixed(Some(shown))));
        messages.send(Message::Switch(false)).ok();
        messages.send(Message::Switch(true)).ok();
        let first = received.recv_timeout(Duration::from_secs(5));
        assert_eq!(first, Ok(PlatformEvent::Meeting(Some(meeting))));
        messages.send(Message::Changed).ok();
        messages.send(Message::Switch(false)).ok();
        let second = received.recv_timeout(Duration::from_secs(5));
        assert_eq!(second, Ok(PlatformEvent::Meeting(None)));
        messages.send(Message::Switch(false)).ok();
        drop(messages);
        worker.join().expect("worker");
        assert!(received.try_recv().is_err());
    }
}
