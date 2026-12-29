// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Types and traits every other crate agrees on. No platform code lives here.

mod face;
mod island;
pub use face::*;
pub use island::*;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// A snapshot of the active media session.
///
/// Backends send a new snapshot only when something a person could notice
/// changes. Ordinary playback progress is not a change: the UI extrapolates
/// from `position_ms`, `position_at_ms`, and `rate`.
#[derive(Debug, Clone, PartialEq)]
pub struct NowPlaying {
    /// Changes whenever the track changes. Opaque to the UI.
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Human-readable name of the player, such as "Spotify". May be empty.
    pub source: String,
    /// Encoded PNG, JPEG, or WebP bytes, or `None` when the player offers no artwork.
    pub artwork: Option<Arc<[u8]>>,
    /// `None` for live streams and players that do not report a duration.
    pub duration_ms: Option<u64>,
    pub position_ms: u64,
    /// Unix epoch milliseconds at which `position_ms` was true.
    pub position_at_ms: u64,
    pub playing: bool,
    pub rate: f64,
    pub can_next: bool,
    pub can_previous: bool,
    pub can_seek: bool,
}

impl NowPlaying {
    /// Where playback is at `now_ms`, clamped to the duration.
    pub fn position_at(&self, now_ms: u64) -> u64 {
        let elapsed = if self.playing {
            (now_ms.saturating_sub(self.position_at_ms) as f64 * self.rate.max(0.0)) as u64
        } else {
            0
        };
        let position = self.position_ms.saturating_add(elapsed);
        self.duration_ms.map_or(position, |d| position.min(d))
    }

    /// True when `next` differs from `self` in a way the UI must hear about.
    /// Position drift under 1.5 s is treated as normal playback.
    pub fn differs_from(&self, next: &NowPlaying) -> bool {
        let same = self.track_id == next.track_id
            && self.title == next.title
            && self.artist == next.artist
            && self.album == next.album
            && self.source == next.source
            && self.artwork == next.artwork
            && self.duration_ms == next.duration_ms
            && self.playing == next.playing
            && self.rate == next.rate
            && self.can_next == next.can_next
            && self.can_previous == next.can_previous
            && self.can_seek == next.can_seek;
        !same
            || self
                .position_at(next.position_at_ms)
                .abs_diff(next.position_ms)
                > 1_500
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerState {
    pub percent: u8,
    pub plugged_in: bool,
    pub charging: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    Toggle,
    Next,
    Previous,
    Seek { position_ms: u64 },
}

/// What a person can change from the tray menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub show_island: bool,
    /// Show the island only while it has something to say.
    pub hide_when_idle: bool,
    pub hide_in_fullscreen: bool,
    /// Open the pill's card when the pointer rests on it, without a click.
    pub open_on_hover: bool,
    pub display: Display,
    /// Show the title and artist for a moment when the song changes.
    pub show_song_titles: bool,
    /// Show downloads while they run and when they are done.
    pub show_downloads: bool,
    /// Reads the person's calendar. macOS asks for permission first; the other
    /// systems have nothing to read until someone gives them a link.
    pub show_meetings: bool,
    /// Contacts GitHub every few hours.
    pub check_for_updates: bool,
    /// Installs a newer version as soon as there is a good moment. Means
    /// nothing while `check_for_updates` is off.
    pub update_automatically: bool,
    /// Draw the faint camera lens seen in the reference photos.
    pub show_lens: bool,
    pub face: FaceSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_island: true,
            hide_when_idle: false,
            hide_in_fullscreen: true,
            open_on_hover: false,
            display: Display::Main,
            show_song_titles: true,
            show_downloads: true,
            show_meetings: true,
            check_for_updates: true,
            update_automatically: false,
            show_lens: true,
            face: FaceSettings::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    /// 0 to 100.
    pub percent: u8,
    pub muted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputKind {
    /// The laptop's own speakers.
    BuiltIn,
    /// Anything worn, wired or wireless, when the system can tell.
    Headphones,
    /// A speaker, display, dock, or anything unknown.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioOutput {
    /// As the system shows it, such as "AirPods Pro".
    pub name: String,
    pub kind: OutputKind,
    pub wireless: bool,
    /// Charge in percent, when the device reports it. Of two earbuds, the lower.
    /// Often known only some seconds after the device connects.
    pub battery: Option<u8>,
}

/// A calendar event with a start time. Never an all-day one, nor one that the
/// person declined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meeting {
    /// Changes when it is another event or another occurrence.
    pub id: String,
    pub title: String,
    /// Unix epoch milliseconds.
    pub starts_at_ms: u64,
    pub ends_at_ms: u64,
    /// The day of the month it starts on, where the person is.
    pub day: u8,
    /// The `https` address of a video call, when the event has one.
    pub link: Option<String>,
}

/// How long after its start a meeting can still be the next one.
pub const MEETING_LATE_MS: u64 = 5 * 60_000;

/// A newer version of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Without the "v", such as "1.2.0".
    pub version: String,
    /// The page to download it from.
    pub url: String,
}

/// How the app gets on with replacing itself.
#[derive(Debug, Clone, PartialEq)]
pub enum Updating {
    /// The share that is here, 0 to 1. Stays at 1 while the new version is
    /// checked and put in place.
    Downloading(f32),
    /// Done. This is what to start now, in place of the running copy.
    Installed(PathBuf),
    /// This copy is not one that can replace itself.
    ByHand,
    /// The running copy is still in place.
    Failed,
}

/// A file that a browser is still downloading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    /// Stays the same until the download is over.
    pub id: String,
    /// The name the file will have. Empty while the browser has not told.
    pub name: String,
    /// Bytes so far. In some other unit when `total` is known and is too.
    pub received: u64,
    /// `None` when the system cannot tell how much is still to come.
    pub total: Option<u64>,
}

/// The time and date where the person is, in words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Today {
    /// Such as "9:41", or "21:41" on a 24-hour clock.
    pub time: String,
    /// "AM" or "PM", and empty on a 24-hour clock.
    pub half: String,
    /// Such as "Sunday, December 27".
    pub date: String,
}

/// A download that is complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Privacy {
    pub microphone: bool,
    pub camera: bool,
}

/// What a platform backend reports to the shell.
#[derive(Debug, Clone, PartialEq)]
pub enum PlatformEvent {
    /// `None` when no player has a session.
    Media(Option<NowPlaying>),
    /// `None` on machines with no battery.
    Power(Option<PowerState>),
    /// Volume of the current output. The first one is where things stand, not
    /// a change. `None` when the output has no volume of its own.
    Volume(Option<Volume>),
    /// The current output device. The first one is where things stand.
    Output(Option<AudioOutput>),
    /// Whether any app is using the microphone or the camera.
    Privacy(Privacy),
    /// Whether the current microphone is muted. The first one is where things
    /// stand. `None` when there is no microphone, or none that can be muted.
    Microphone(Option<bool>),
    /// Every download that is running, oldest first. At most twice a second.
    Downloads(Vec<Download>),
    /// Follows a [`PlatformEvent::Downloads`] without this one in it. Not sent
    /// for a download that was cancelled or failed.
    Downloaded(Downloaded),
    /// The next meeting to start within a day. One that began less than
    /// [`MEETING_LATE_MS`] ago still counts, unless it is over.
    Meeting(Option<Meeting>),
    /// `None` when this is the newest version, or nobody asked.
    Update(Option<Release>),
    /// The app has looked for a newer version, and tells any news first.
    LookedForUpdate {
        /// Someone waits for the answer.
        asked: bool,
        /// False when GitHub could not be reached.
        worked: bool,
    },
    /// Only after someone asked for the update.
    Updating(Updating),
    /// What the face unlock is doing on the lock screen.
    Face(FaceScan),
    /// `None` when it is over, or was cancelled.
    Enrolling(Option<Enrolling>),
    /// `None` when it is over. Only on macOS.
    Sudo(Option<SudoAsk>),
    /// A face has just unlocked the computer. Also when nothing is shown of it.
    FaceUnlocked,
    /// The face unlock's own state has changed, so its menu may have to.
    FaceChanged,
    /// Whether the edges of the screen should light up the face.
    EdgeLight(bool),
    /// The moment the app asked to be woken at has come, or passed while the
    /// computer slept.
    Alarm,
}

/// Sends commands to whichever player is currently active.
pub trait MediaController: Send + Sync {
    fn send(&self, command: MediaCommand) -> Result<(), String>;
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> NowPlaying {
        NowPlaying {
            track_id: "a".into(),
            title: "Going to Babble On".into(),
            artist: "The Strokes".into(),
            album: String::new(),
            source: "Music".into(),
            artwork: None,
            duration_ms: Some(246_000),
            position_ms: 155_000,
            position_at_ms: 1_000,
            playing: true,
            rate: 1.0,
            can_next: true,
            can_previous: true,
            can_seek: true,
        }
    }

    #[test]
    fn position_advances_only_while_playing_and_clamps() {
        let mut t = track();
        assert_eq!(t.position_at(3_000), 157_000);
        assert_eq!(t.position_at(10_000_000), 246_000);
        t.playing = false;
        assert_eq!(t.position_at(3_000), 155_000);
    }

    #[test]
    fn normal_progress_is_not_a_change_but_a_seek_is() {
        let t = track();
        let mut next = track();
        next.position_at_ms = 6_000;
        next.position_ms = 160_200;
        assert!(!t.differs_from(&next));
        next.position_ms = 30_000;
        assert!(t.differs_from(&next));
    }
}
