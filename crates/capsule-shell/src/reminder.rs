// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! When to say again that there is a newer version, and whether to install it
//! unasked. What has to outlast a restart is kept in the state folder.

use capsule_core::Settings;
use chrono::{DateTime, Days, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::BuildHasher;
use std::path::PathBuf;

const FILE: &str = "update.json";
/// A reminder is planned from this hour of the local day to before the next.
const FROM_HOUR: u32 = 10;
const UNTIL_HOUR: u32 = 20;
const GAP_MS: i64 = 4 * 3600 * 1000;
/// A moment that is noticed this late was slept through, or the app was not
/// running.
const LATE_MS: i64 = 60_000;
/// How long after being back it shows then, and up to as much again.
const BACK_MS: i64 = 3 * 60_000;

/// Times are Unix epoch milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// The version that was last spoken of.
    pub version: String,
    shown_at: Option<i64>,
    /// When to speak of it next.
    due: Option<i64>,
    /// The last attempt to install one.
    tried: Option<(String, i64)>,
}

impl Record {
    /// The next moment to be woken at.
    pub fn due_ms(&self) -> Option<u64> {
        self.due.and_then(|due| due.try_into().ok())
    }

    /// Brings times from before the clock was set back to the present, or
    /// their day would not end until the clock had caught up.
    pub fn settle<Z: TimeZone>(&mut self, now: &DateTime<Z>) {
        let now = now.timestamp_millis();
        let tried = self.tried.as_mut().map(|(_, at)| at);
        for at in self.shown_at.iter_mut().chain(tried) {
            *at = (*at).min(now);
        }
    }

    /// The reminder was on screen.
    pub fn shown<Z: TimeZone>(&mut self, version: &str, now: &DateTime<Z>, random: u64) {
        self.version = version.into();
        self.shown_at = Some(now.timestamp_millis());
        self.due = Some(next_moment(self.shown_at, now, random));
    }

    /// True when it is time to remind. Plans the moment otherwise.
    pub fn check<Z: TimeZone>(&mut self, now: &DateTime<Z>, random: u64) -> bool {
        self.settle(now);
        let at = now.timestamp_millis();
        let tomorrow = now.date_naive().checked_add_days(Days::new(1));
        // One that is further off was planned before the clock was set back.
        let planned = self
            .due
            .filter(|due| day(*due, now).is_some_and(|d| tomorrow.is_some_and(|t| d <= t)));
        let shown_lately = self
            .shown_at
            .is_some_and(|s| at - s < GAP_MS || day(s, now) == Some(now.date_naive()));
        match planned {
            Some(due) if at < due => false,
            Some(due) if !shown_lately && at - due <= LATE_MS => true,
            Some(_) if !shown_lately => {
                self.due = Some(at + BACK_MS + (random % BACK_MS as u64) as i64);
                false
            }
            _ => {
                self.due = Some(next_moment(self.shown_at, now, random));
                false
            }
        }
    }

    /// Whether this version may be installed unasked: not twice on one day.
    pub fn may_try<Z: TimeZone>(&self, version: &str, now: &DateTime<Z>) -> bool {
        match &self.tried {
            Some((tried, at)) if tried == version => {
                day(*at, now).is_none_or(|d| d < now.date_naive())
            }
            _ => true,
        }
    }

    /// Whether this version is for the automatic updates to install, so that
    /// there is nothing to remind of. `in_place` when it only still has to be
    /// started. `unattended` says whether this copy can replace itself with
    /// nobody there, and is only asked when it matters.
    pub fn takes_care<Z: TimeZone>(
        &self,
        settings: &Settings,
        version: &str,
        in_place: bool,
        unattended: impl FnOnce() -> bool,
        now: &DateTime<Z>,
    ) -> bool {
        settings.check_for_updates
            && settings.update_automatically
            && (in_place || self.may_try(version, now) && unattended())
    }

    pub fn trying<Z: TimeZone>(&mut self, version: &str, now: &DateTime<Z>) {
        self.tried = Some((version.into(), now.timestamp_millis()));
    }
}

/// The local day that `at` falls on.
fn day<Z: TimeZone>(at: i64, now: &DateTime<Z>) -> Option<chrono::NaiveDate> {
    let at = DateTime::from_timestamp_millis(at)?;
    Some(at.with_timezone(&now.timezone()).date_naive())
}

/// A random moment on the first day that still has one: not today if it was
/// shown today, and not within four hours of that.
fn next_moment<Z: TimeZone>(shown: Option<i64>, now: &DateTime<Z>, random: u64) -> i64 {
    let at = now.timestamp_millis();
    let shown = shown.map(|s| s.min(at));
    let after = shown.map_or(at, |s| at.max(s + GAP_MS));
    let date = now.date_naive();
    let skip = shown.is_some_and(|s| day(s, now) == Some(date));
    for offset in u64::from(skip)..4 {
        let Some(on) = date.checked_add_days(Days::new(offset)) else {
            break;
        };
        let hour = |hour| {
            let time = NaiveTime::from_hms_opt(hour, 0, 0)?;
            let local = now.timezone().from_local_datetime(&on.and_time(time));
            Some(local.earliest()?.timestamp_millis())
        };
        let (Some(open), Some(close)) = (hour(FROM_HOUR), hour(UNTIL_HOUR)) else {
            continue;
        };
        let from = open.max(after);
        if from < close {
            return from + (random % (close - from) as u64) as i64;
        }
    }
    // Only with a calendar that skips days.
    at + 24 * 3600 * 1000
}

/// What makes now a bad moment to restart.
#[derive(Debug, Clone, Copy, Default)]
pub struct Busy {
    /// Running or paused.
    pub timer: bool,
    /// On the shelf, which a restart empties.
    pub files: bool,
    pub download: bool,
    /// About to begin, or just begun.
    pub meeting: bool,
    /// Someone has a card open.
    pub card: bool,
}

impl Busy {
    pub fn any(self) -> bool {
        self.timer || self.files || self.download || self.meeting || self.card
    }
}

pub fn random() -> u64 {
    // Every `RandomState` has keys of its own.
    RandomState::new().hash_one(0_u8)
}

#[cfg(target_os = "macos")]
fn state_dir() -> Option<PathBuf> {
    crate::paths::home().map(|h| h.join("Library/Application Support/LiveCapsule"))
}

#[cfg(windows)]
fn state_dir() -> Option<PathBuf> {
    crate::paths::absolute_env("LOCALAPPDATA").map(|dir| dir.join("LiveCapsule"))
}

#[cfg(target_os = "linux")]
fn state_dir() -> Option<PathBuf> {
    crate::paths::absolute_env("XDG_STATE_HOME")
        .or_else(|| crate::paths::home().map(|h| h.join(".local/state")))
        .map(|dir| dir.join("livecapsule"))
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn state_dir() -> Option<PathBuf> {
    None
}

/// Empty when the file is missing or unreadable.
pub fn load() -> Record {
    state_dir().map_or_else(Record::default, |dir| load_from(&dir.join(FILE)))
}

pub fn save(record: &Record) -> Result<(), String> {
    let dir = state_dir().ok_or_else(|| "no per-user state folder".to_string())?;
    save_to(&dir.join(FILE), record)
}

fn load_from(path: &std::path::Path) -> Record {
    let text = fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_to(path: &std::path::Path, record: &Record) -> Result<(), String> {
    let folder = path
        .parent()
        .ok_or_else(|| "state path has no folder".to_string())?;
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let text = serde_json::to_string(record).map_err(|e| e.to_string())?;
    crate::settings::write_whole(path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, Timelike};

    const HOUR: i64 = 3_600_000;

    /// A local time in March 2026, five and a half hours east.
    fn at(day: u32, hour: u32, minute: u32) -> DateTime<FixedOffset> {
        FixedOffset::east_opt(19_800)
            .and_then(|z| z.with_ymd_and_hms(2026, 3, day, hour, minute, 0).single())
            .expect("a time")
    }

    fn due(record: &Record) -> DateTime<FixedOffset> {
        DateTime::from_timestamp_millis(record.due.expect("planned"))
            .expect("a time")
            .with_timezone(at(1, 0, 0).offset())
    }

    fn planned(now: DateTime<FixedOffset>, random: u64) -> DateTime<FixedOffset> {
        let mut record = Record::default();
        assert!(!record.check(&now, random));
        due(&record)
    }

    #[test]
    fn the_moment_is_between_ten_and_eight() {
        for random in [0, 1, 12_345_678, 36_000_000 - 1, u64::MAX] {
            let moment = planned(at(5, 3, 0), random);
            assert_eq!(moment.date_naive(), at(5, 0, 0).date_naive());
            assert!((10..20).contains(&moment.hour()), "{moment}");
        }
        assert_eq!(planned(at(5, 3, 0), 0), at(5, 10, 0));
        // Just before the end there is still a moment today.
        let last = planned(at(5, 19, 59), u64::MAX);
        assert!(last >= at(5, 19, 59) && last < at(5, 20, 0), "{last}");
        assert_eq!(planned(at(5, 20, 0), 0), at(6, 10, 0));
        assert_eq!(planned(at(6, 0, 1), 0), at(6, 10, 0));
    }

    #[test]
    fn once_a_day_and_four_hours_apart() {
        let mut record = Record::default();
        record.shown("2.0.0", &at(5, 11, 0), 0);
        assert_eq!(due(&record), at(6, 10, 0));
        assert!(!record.check(&at(5, 18, 0), 0));
        assert_eq!(due(&record), at(6, 10, 0));
        // Late in the evening, tomorrow's window is more than four hours off.
        record.shown("2.0.0", &at(5, 23, 59), 0);
        assert_eq!(due(&record), at(6, 10, 0));
        // And early in the morning, the same day counts as done.
        record.shown("2.0.0", &at(6, 0, 30), 0);
        assert_eq!(due(&record), at(7, 10, 0));
        // The gap holds across midnight.
        let near = next_moment(Some(at(7, 8, 0).timestamp_millis()), &at(7, 8, 0), 0);
        assert_eq!(near, at(8, 10, 0).timestamp_millis());
        let gap = Record {
            shown_at: Some(at(7, 23, 0).timestamp_millis()),
            due: Some(at(8, 1, 0).timestamp_millis()),
            ..Record::default()
        };
        let mut record = gap;
        assert!(!record.check(&at(8, 1, 0), 0));
        assert_eq!(due(&record), at(8, 10, 0));
    }

    #[test]
    fn it_reminds_at_the_moment() {
        let mut record = Record::default();
        record.shown("2.0.0", &at(5, 11, 0), 2 * HOUR as u64);
        assert!(!record.check(&at(6, 11, 59), 0));
        assert!(record.check(&at(6, 12, 0), 0));
        // Until it was seen, it stays due.
        assert!(record.check(&at(6, 12, 0), 0));
        record.shown("2.0.0", &at(6, 12, 0), 0);
        assert!(!record.check(&at(6, 12, 0), 0));
        assert_eq!(due(&record), at(7, 10, 0));
    }

    #[test]
    fn a_week_asleep_brings_one_reminder_a_few_minutes_after() {
        let mut record = Record::default();
        record.shown("2.0.0", &at(5, 11, 0), 0);
        for (now, random) in [(at(13, 2, 0), 0), (at(13, 2, 0), u64::MAX)] {
            let mut record = record.clone();
            assert!(!record.check(&now, random));
            let wait = due(&record) - now;
            assert!((3..6).contains(&wait.num_minutes()), "{wait}");
        }
        assert!(!record.check(&at(13, 2, 0), 0));
        assert!(record.check(&at(13, 2, 3), 0));
        record.shown("2.0.0", &at(13, 2, 3), 0);
        // Not again that day.
        assert!(!record.check(&at(13, 10, 0), 0));
        assert_eq!(due(&record), at(14, 10, 0));
    }

    #[test]
    fn a_clock_set_back_does_not_silence_it() {
        let mut record = Record::default();
        record.shown("2.0.0", &at(20, 11, 0), 0);
        record.trying("2.0.0", &at(20, 11, 0));
        assert!(!record.check(&at(2, 12, 0), 0));
        assert_eq!(due(&record), at(3, 10, 0));
        assert!(record.check(&at(3, 10, 0), 0));
        assert!(record.may_try("2.0.0", &at(3, 10, 0)));
    }

    #[test]
    fn one_attempt_a_day_for_each_version() {
        let mut record = Record::default();
        assert!(record.may_try("2.0.0", &at(5, 9, 0)));
        record.trying("2.0.0", &at(5, 9, 0));
        assert!(!record.may_try("2.0.0", &at(5, 23, 59)));
        assert!(record.may_try("2.0.1", &at(5, 9, 1)));
        assert!(record.may_try("2.0.0", &at(6, 0, 0)));
    }

    #[test]
    fn automatic_updates_take_over_only_where_they_can() {
        let mut settings = Settings::default();
        let now = at(5, 9, 0);
        let mut record = Record::default();
        let takes = |settings: &Settings, record: &Record, in_place, can| {
            record.takes_care(settings, "2.0.0", in_place, || can, &now)
        };
        assert!(!takes(&settings, &record, false, true), "off by default");
        settings.update_automatically = true;
        assert!(takes(&settings, &record, false, true));
        assert!(!takes(&settings, &record, false, false), "needs a password");
        record.trying("2.0.0", &now);
        assert!(!takes(&settings, &record, false, true), "tried today");
        assert!(takes(&settings, &record, true, false), "only to be started");
        settings.check_for_updates = false;
        assert!(!takes(&settings, &record, true, true));
    }

    #[test]
    fn each_reason_to_wait() {
        assert!(!Busy::default().any());
        let none = Busy::default();
        for busy in [
            Busy {
                timer: true,
                ..none
            },
            Busy {
                files: true,
                ..none
            },
            Busy {
                download: true,
                ..none
            },
            Busy {
                meeting: true,
                ..none
            },
            Busy { card: true, ..none },
        ] {
            assert!(busy.any(), "{busy:?}");
        }
    }

    #[test]
    fn the_record_survives_a_restart() {
        let dir = crate::paths::test_dir("reminder");
        let path = dir.join("state").join(FILE);
        assert_eq!(load_from(&path), Record::default());
        let mut record = Record::default();
        record.shown("2.0.0", &at(5, 11, 0), 7);
        record.trying("2.0.0", &at(5, 11, 0));
        save_to(&path, &record).expect("save");
        assert_eq!(load_from(&path), record);
        fs::write(&path, "{ not json").expect("write");
        assert_eq!(load_from(&path), Record::default());
        let _ = fs::remove_dir_all(&dir);
    }
}
