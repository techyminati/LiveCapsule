// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Turns what a backend knows into events: only changes, and not too often.

use capsule_core::{Download, Downloaded, PlatformEvent};
use std::time::{Duration, Instant};

/// The shortest time between two lists.
const EVERY: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct Reporter {
    sent: Vec<Download>,
    sent_at: Option<Instant>,
    /// Waiting for a list without them to have gone out.
    done: Vec<Downloaded>,
}

impl Reporter {
    pub(super) fn finished(&mut self, download: Downloaded) {
        self.done.push(download);
    }

    /// What to send now that `running` is the list, and how long to wait before
    /// asking again if something had to be held back.
    pub(super) fn flush(
        &mut self,
        now: Instant,
        running: Vec<Download>,
    ) -> (Vec<PlatformEvent>, Option<Duration>) {
        let mut events = Vec::new();
        if running != self.sent {
            let since = self.sent_at.map(|at| now.saturating_duration_since(at));
            if let Some(wait) = since.and_then(|since| EVERY.checked_sub(since)) {
                if !wait.is_zero() {
                    return (events, Some(wait));
                }
            }
            self.sent.clone_from(&running);
            self.sent_at = Some(now);
            events.push(PlatformEvent::Downloads(running));
        }
        events.extend(self.done.drain(..).map(PlatformEvent::Downloaded));
        (events, None)
    }

    /// Forgets everything. Returns what takes back the last list.
    pub(super) fn off(&mut self) -> Option<PlatformEvent> {
        self.done.clear();
        let shown = !std::mem::take(&mut self.sent).is_empty();
        shown.then(|| PlatformEvent::Downloads(Vec::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn download(received: u64) -> Download {
        Download {
            id: "1".into(),
            name: "a".into(),
            received,
            total: None,
        }
    }

    fn done() -> Downloaded {
        Downloaded {
            name: "a".into(),
            path: "a".into(),
        }
    }

    #[test]
    fn sends_only_changes_twice_a_second() {
        let (mut reporter, start) = (Reporter::default(), Instant::now());
        assert_eq!(reporter.flush(start, vec![]), (vec![], None));
        let (events, wait) = reporter.flush(start, vec![download(1)]);
        assert_eq!(events, [PlatformEvent::Downloads(vec![download(1)])]);
        assert_eq!(wait, None);
        assert_eq!(reporter.flush(start, vec![download(1)]), (vec![], None));
        let soon = start + Duration::from_millis(200);
        let held = reporter.flush(soon, vec![download(2)]);
        assert_eq!(held, (vec![], Some(Duration::from_millis(300))));
        let (events, _) = reporter.flush(start + EVERY, vec![download(3)]);
        assert_eq!(events, [PlatformEvent::Downloads(vec![download(3)])]);
    }

    #[test]
    fn takes_a_download_off_the_list_before_calling_it_done() {
        let (mut reporter, start) = (Reporter::default(), Instant::now());
        reporter.flush(start, vec![download(1)]);
        reporter.finished(done());
        let (events, wait) = reporter.flush(start, vec![]);
        assert!(events.is_empty() && wait.is_some());
        let (events, _) = reporter.flush(start + EVERY, vec![]);
        assert_eq!(
            events,
            [
                PlatformEvent::Downloads(vec![]),
                PlatformEvent::Downloaded(done())
            ]
        );
    }

    #[test]
    fn calls_one_done_that_was_never_listed() {
        let mut reporter = Reporter::default();
        reporter.finished(done());
        let (events, _) = reporter.flush(Instant::now(), vec![]);
        assert_eq!(events, [PlatformEvent::Downloaded(done())]);
    }

    #[test]
    fn clears_once_when_switched_off() {
        let mut reporter = Reporter::default();
        assert_eq!(reporter.off(), None);
        reporter.flush(Instant::now(), vec![download(1)]);
        reporter.finished(done());
        assert_eq!(reporter.off(), Some(PlatformEvent::Downloads(vec![])));
        assert_eq!(reporter.off(), None);
        assert_eq!(reporter.flush(Instant::now(), vec![]), (vec![], None));
    }
}
