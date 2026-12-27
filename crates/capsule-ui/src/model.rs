// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What the island should be showing, with every timer. No drawing here.

use crate::files::Tile;
use capsule_core::{
    now_ms, AudioOutput, Download, Downloaded, MediaCommand, Meeting, NowPlaying, OutputKind,
    PowerState, Privacy, Release, Volume, MEETING_LATE_MS,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const ALERT: Duration = Duration::from_millis(2600);
pub const VOLUME: Duration = Duration::from_millis(1400);
pub const TIMER_DONE: Duration = Duration::from_secs(6);
/// Longer than anyone means, and short enough that deadlines cannot overflow.
const LONGEST: Duration = Duration::from_secs(100 * 3600);
pub const UNPLUGGED: Duration = Duration::from_millis(2200);
/// A new output brings its own volume level, which nobody asked to see.
pub const OUTPUT_SETTLE: Duration = Duration::from_millis(800);
pub const LEAVE: Duration = Duration::from_millis(450);
/// Players often drop their session for a moment between tracks.
pub const TRACK_GAP: Duration = Duration::from_millis(700);
/// How long paused music still counts as an activity, so that it can be resumed.
pub const PAUSED: Duration = Duration::from_secs(10);
/// How long a new song's title stays.
pub const TITLES: Duration = Duration::from_secs(3);
pub const MEETING: Duration = Duration::from_secs(6);
pub const UPDATE: Duration = Duration::from_secs(6);
pub const DOWNLOADED: Duration = Duration::from_secs(5);
/// How long the shelf stays open after a drop, unless someone points at it.
pub const DROPPED: Duration = Duration::from_millis(1600);
/// How long a shelf opened from the menu waits for someone to use it.
pub const SHELF_WAIT: Duration = Duration::from_secs(20);
/// Drops that the shelf has room for. Files dropped together stay together.
pub const SHELF_ROOM: usize = 5;
/// How long before its start a meeting appears.
pub const MEETING_SOON_MS: u64 = 10 * 60_000;
const MINUTE_MS: u64 = 60_000;
const LOW: [u8; 2] = [20, 10];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    Charging(u8),
    LowBattery(u8),
    OnBattery(u8),
    FullyCharged,
    /// The level is read from [`Model::volume`], so that changes move the bar
    /// without starting a new alert.
    Volume,
    Output(OutputKind),
    /// Read from [`Model::meeting`], so that the minutes count down.
    Meeting,
    /// There is a newer version, which a click installs.
    Update,
    /// It is installed, and this is it.
    Updated,
    UpdateFailed,
    /// Read from [`Model::microphone`].
    Microphone,
    /// What is being downloaded, for someone who asked.
    Download,
    /// Read from [`Model::downloaded`].
    Downloaded,
    ShelfFull,
    TimerDone,
    /// A round of focus is over, and a break has begun.
    Break,
    /// The break is over, and the next round has begun.
    Focus,
    FocusDone,
}

impl Alert {
    /// An alert gives way only to one that ranks at least as high.
    fn rank(self) -> u8 {
        match self {
            _ if self.is_timer() => 2,
            Alert::LowBattery(_) | Alert::Meeting => 1,
            _ => 0,
        }
    }

    /// A countdown came to its end, which someone asked to be told.
    pub fn is_timer(self) -> bool {
        matches!(
            self,
            Self::TimerDone | Self::Break | Self::Focus | Self::FocusDone
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presentation {
    Idle,
    Compact,
    /// Compact, with the title and artist of a song that just began.
    Titles,
    Expanded,
    Alert(Alert),
    /// The card of an island that has nothing else to show.
    HomeCard,
    Timer,
    TimerCard,
    Meeting,
    MeetingCard,
    Download,
    Shelf,
    ShelfCard,
}

impl Presentation {
    pub fn shows_music(self) -> bool {
        matches!(self, Self::Compact | Self::Titles | Self::Expanded)
    }

    pub fn is_card(self) -> bool {
        matches!(
            self,
            Self::Expanded | Self::TimerCard | Self::MeetingCard | Self::ShelfCard | Self::HomeCard
        )
    }

    /// A pill for something that goes on, with room beside it for another.
    pub fn is_activity(self) -> bool {
        matches!(
            self,
            Self::Compact
                | Self::Titles
                | Self::Timer
                | Self::Meeting
                | Self::Download
                | Self::Shelf
        )
    }
}

/// What can go on for a while, the most important first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Music,
    Timer,
    Meeting,
    Download,
    Shelf,
}

/// The card that is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Card {
    Music,
    Timer,
    Meeting,
    Shelf,
    Home,
}

/// What a countdown is for. Rounds count from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Timer,
    Focus(u8),
    /// The break after this round.
    Break(u8),
}

/// Rounds of work with a break after each but the last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusPlan {
    pub work: Duration,
    pub rest: Duration,
    pub rounds: u8,
}

/// Files that were dropped together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stack {
    pub files: Vec<PathBuf>,
    pub tile: Tile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Countdown {
    Until(Instant),
    Paused(Duration),
}

#[derive(Debug, Clone, Copy)]
pub struct Timer {
    length: Duration,
    state: Countdown,
    pub phase: Phase,
}

impl Timer {
    fn new(length: Duration, phase: Phase, now: Instant) -> Self {
        let length = length.min(LONGEST);
        Self {
            length,
            state: Countdown::Until(now + length),
            phase,
        }
    }

    pub fn remaining(&self, now: Instant) -> Duration {
        match self.state {
            Countdown::Until(end) => end.saturating_duration_since(now),
            Countdown::Paused(left) => left,
        }
    }

    pub fn paused(&self) -> bool {
        matches!(self.state, Countdown::Paused(_))
    }

    /// The share of the countdown still to go.
    pub fn fraction(&self, now: Instant) -> f32 {
        self.remaining(now).as_secs_f32() / self.length.as_secs_f32().max(f32::EPSILON)
    }

    /// What the display reads: whole seconds, rounded up, as on iPhone.
    pub fn seconds(&self, now: Instant) -> u64 {
        let left = self.remaining(now);
        left.as_secs() + u64::from(left.subsec_nanos() > 0)
    }

    /// When the display next changes.
    pub fn next_change(&self, now: Instant) -> Option<Instant> {
        match self.state {
            Countdown::Until(end) => {
                let after = self.seconds(now).saturating_sub(1);
                end.checked_sub(Duration::from_secs(after))
            }
            Countdown::Paused(_) => None,
        }
    }
}

/// The next meeting, and what was already said about it.
struct Upcoming {
    meeting: Meeting,
    said_soon: bool,
    said_now: bool,
    /// Joined, so there is nothing left to remind of.
    joined: bool,
}

#[derive(Default)]
pub struct Model {
    /// The last session seen. Kept after it ends so it can fade out.
    pub media: Option<NowPlaying>,
    live: bool,
    gap_until: Option<Instant>,
    card: Option<Card>,
    pub timer: Option<Timer>,
    pub focus: Option<FocusPlan>,
    alert: Option<(Alert, Instant)>,
    /// Since when the island has been someone else's, so that alerts wait.
    held: Option<Instant>,
    leave_at: Option<Instant>,
    pub power: Option<PowerState>,
    low_fired: [bool; 2],
    full_fired: bool,
    /// The last level and output heard of; a gap in between changes nothing.
    pub volume: Option<Volume>,
    pub output: Option<AudioOutput>,
    output_seen: bool,
    settle_until: Option<Instant>,
    pub privacy: Privacy,
    pub scrub: Option<u64>,
    paused_since: Option<Instant>,
    pub show_titles: bool,
    /// The song changed, and nobody saw its title yet.
    unseen: bool,
    media_seen: bool,
    titles_until: Option<Instant>,
    upcoming: Option<Upcoming>,
    /// The meeting is near enough to show.
    due: bool,
    pub release: Option<Release>,
    /// Whether the microphone is muted, if it can be.
    pub microphone: Option<bool>,
    pub downloads: Vec<Download>,
    /// The last one that finished.
    pub downloaded: Option<Downloaded>,
    pub shelf: Vec<Stack>,
    /// Someone holds files over the island.
    pub dropping: bool,
    /// The stack that is being dragged away.
    pub dragging: Option<usize>,
    /// What the wall clock read at some moment. Meetings follow it, because
    /// `Instant` can stand still while the laptop sleeps.
    clock: Option<(Instant, u64)>,
}

impl Model {
    /// Notes when the music paused. While someone holds the island open or
    /// points at it, the wait starts over.
    pub fn note_pause(&mut self, held: bool, now: Instant) {
        let paused = self.live && self.media.as_ref().is_some_and(|m| !m.playing);
        let held = held || self.card.is_some();
        self.paused_since = match self.paused_since {
            _ if !paused => None,
            Some(since) if !held => Some(since),
            _ => Some(now),
        };
    }

    /// When music that is paused, with nothing else going on, stops counting.
    pub fn quiet_at(&self) -> Option<Instant> {
        let alone = self.presentation() == Presentation::Compact
            && self.beside().is_none()
            && self.privacy == Privacy::default();
        self.paused_since.filter(|_| alone).map(|t| t + PAUSED)
    }

    /// True when nothing is playing and no activity is going on.
    pub fn quiet(&self, now: Instant) -> bool {
        if self.presentation() == Presentation::Idle {
            return self.privacy == Privacy::default();
        }
        self.quiet_at().is_some_and(|t| now >= t)
    }

    pub fn presentation(&self) -> Presentation {
        if self.card == Some(Card::Music) {
            Presentation::Expanded
        } else if self.card == Some(Card::Timer) {
            Presentation::TimerCard
        } else if self.card == Some(Card::Meeting) {
            Presentation::MeetingCard
        } else if self.card == Some(Card::Shelf) {
            Presentation::ShelfCard
        } else if self.card == Some(Card::Home) {
            Presentation::HomeCard
        } else if let Some((alert, _)) = self.alert {
            Presentation::Alert(alert)
        } else {
            match self.going_on().next() {
                Some(Activity::Music) if self.show_titles && self.titles_until.is_some() => {
                    Presentation::Titles
                }
                Some(Activity::Music) => Presentation::Compact,
                Some(Activity::Timer) => Presentation::Timer,
                Some(Activity::Meeting) => Presentation::Meeting,
                Some(Activity::Download) => Presentation::Download,
                Some(Activity::Shelf) => Presentation::Shelf,
                None => Presentation::Idle,
            }
        }
    }

    /// Everything that goes on, the most important first.
    fn going_on(&self) -> impl Iterator<Item = Activity> {
        [
            (self.live, Activity::Music),
            (self.timer.is_some(), Activity::Timer),
            (self.due, Activity::Meeting),
            (!self.downloads.is_empty(), Activity::Download),
            (!self.shelf.is_empty(), Activity::Shelf),
        ]
        .into_iter()
        .filter_map(|(on, activity)| on.then_some(activity))
    }

    /// What sits in a circle of its own beside the pill. A meeting does not: it
    /// has its alerts, and means little without its minutes.
    pub fn beside(&self) -> Option<Activity> {
        let second = self
            .going_on()
            .skip(1)
            .find(|activity| *activity != Activity::Meeting);
        second.filter(|_| self.presentation().is_activity())
    }

    pub fn playing(&self) -> bool {
        self.live && self.gap_until.is_none() && self.media.as_ref().is_some_and(|m| m.playing)
    }

    pub fn tick(&mut self, now: Instant) {
        if self.gap_until.is_some_and(|t| now >= t) {
            self.gap_until = None;
            self.live = false;
            self.scrub = None;
            if self.card == Some(Card::Music) {
                self.close();
            }
        }
        if self
            .timer
            .is_some_and(|t| !t.paused() && t.remaining(now).is_zero())
        {
            let alert = self.advance(now);
            // An open card already shows what comes next.
            if self.card != Some(Card::Timer) {
                self.raise(alert, now, TIMER_DONE);
            }
        }
        if self.held.is_none() && self.alert.is_some_and(|(_, t)| now >= t) {
            self.alert = None;
        }
        self.follow_meeting(now);
        if self.titles_until.is_some_and(|t| now >= t) {
            self.titles_until = None;
        }
        if self.scrub.is_none() && self.leave_at.is_some_and(|t| now >= t) {
            self.close();
        }
    }

    pub fn close(&mut self) {
        self.card = None;
        self.leave_at = None;
    }

    /// While held, an alert neither shows nor runs out. When released it has
    /// as long left as it had.
    pub fn hold(&mut self, held: bool, now: Instant) {
        if held {
            self.held.get_or_insert(now);
            // A card left open would still be open on a locked screen.
            self.close();
        } else if let Some(since) = self.held.take() {
            if let Some((_, until)) = self.alert.as_mut() {
                *until = now + until.saturating_duration_since(since);
            }
        }
    }

    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        [
            self.meeting_deadline(now),
            self.titles_until,
            self.timer.and_then(|t| self.timer_end(t)),
            self.gap_until,
            self.alert.filter(|_| self.held.is_none()).map(|(_, t)| t),
            self.next_minute(now),
            self.leave_at.filter(|_| self.scrub.is_none()),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn timer_end(&self, timer: Timer) -> Option<Instant> {
        match timer.state {
            Countdown::Until(end) => Some(end),
            Countdown::Paused(_) => None,
        }
    }

    pub fn start_timer(&mut self, length: Duration, now: Instant) {
        self.count_down(Timer::new(length, Phase::Timer, now), None);
    }

    pub fn start_focus(&mut self, plan: FocusPlan, now: Instant) {
        self.count_down(Timer::new(plan.work, Phase::Focus(1), now), Some(plan));
    }

    fn count_down(&mut self, timer: Timer, focus: Option<FocusPlan>) {
        self.timer = Some(timer);
        self.focus = focus;
        self.dismiss(Alert::is_timer);
    }

    pub fn cancel_timer(&mut self) {
        self.timer = None;
        self.focus = None;
        if self.card == Some(Card::Timer) {
            self.close();
        }
        self.dismiss(Alert::is_timer);
    }

    /// Goes on to the next round or break at once.
    pub fn skip_phase(&mut self, now: Instant) {
        if self.focus.is_some() {
            self.advance(now);
        }
    }

    /// Ends the countdown and starts the one that follows, if any. Returns what
    /// there is to say about it.
    fn advance(&mut self, now: Instant) -> Alert {
        let phase = self.timer.take().map(|t| t.phase);
        let next = self.focus.and_then(|plan| match phase? {
            Phase::Focus(round) if round < plan.rounds => {
                Some((plan.rest, Phase::Break(round), Alert::Break))
            }
            Phase::Break(round) => Some((plan.work, Phase::Focus(round + 1), Alert::Focus)),
            _ => None,
        });
        if let Some((length, phase, alert)) = next {
            self.timer = Some(Timer::new(length, phase, now));
            return alert;
        }
        if self.card == Some(Card::Timer) {
            self.close();
        }
        match self.focus.take() {
            Some(_) => Alert::FocusDone,
            None => Alert::TimerDone,
        }
    }

    /// Pauses a running timer and resumes a paused one.
    pub fn toggle_timer(&mut self, now: Instant) {
        if let Some(timer) = &mut self.timer {
            timer.state = match timer.state {
                Countdown::Until(_) => Countdown::Paused(timer.remaining(now)),
                Countdown::Paused(left) => Countdown::Until(now + left),
            };
        }
    }

    pub fn set_clock(&mut self, now: Instant, now_ms: u64) {
        self.clock = Some((now, now_ms));
    }

    fn wall_ms(&self, now: Instant) -> u64 {
        self.clock.map_or_else(now_ms, |(then, ms)| {
            ms + now.saturating_duration_since(then).as_millis() as u64
        })
    }

    pub fn set_meeting(&mut self, meeting: Option<Meeting>, now: Instant) {
        let wall = self.wall_ms(now);
        self.upcoming = meeting.map(|meeting| {
            match self.upcoming.take() {
                // The same one, perhaps with a new title or link.
                Some(old)
                    if old.meeting.id == meeting.id
                        && old.meeting.starts_at_ms == meeting.starts_at_ms =>
                {
                    Upcoming { meeting, ..old }
                }
                _ => Upcoming {
                    said_soon: false,
                    said_now: meeting.starts_at_ms <= wall,
                    joined: false,
                    meeting,
                },
            }
        });
        self.follow_meeting(now);
    }

    fn follow_meeting(&mut self, now: Instant) {
        let wall = self.wall_ms(now);
        let mut news = false;
        self.due = false;
        if let Some(next) = self.upcoming.as_mut().filter(|u| !u.joined) {
            let start = next.meeting.starts_at_ms;
            let end = next.meeting.ends_at_ms.min(start + MEETING_LATE_MS);
            self.due = wall + MEETING_SOON_MS >= start && wall < end;
            if self.due {
                news = !next.said_soon || wall >= start && !next.said_now;
                next.said_soon = true;
                next.said_now |= wall >= start;
            }
        }
        if news {
            self.raise(Alert::Meeting, now, MEETING);
        } else if !self.due {
            self.dismiss(|a| a == Alert::Meeting);
            if self.card == Some(Card::Meeting) {
                self.close();
            }
        }
    }

    /// When the minutes change, or the meeting comes near. Never far ahead:
    /// the laptop may sleep in between.
    fn meeting_deadline(&self, now: Instant) -> Option<Instant> {
        let next = self.upcoming.as_ref().filter(|u| !u.joined)?;
        let wall = self.wall_ms(now);
        let start = next.meeting.starts_at_ms;
        let end = next.meeting.ends_at_ms.min(start + MEETING_LATE_MS);
        let change = if wall < start {
            // Whole minutes before the start.
            wall + ((start - wall - 1) % MINUTE_MS + 1)
        } else if wall < end {
            end.min(wall + MINUTE_MS - (wall - start) % MINUTE_MS)
        } else {
            return None;
        };
        Some(now + Duration::from_millis(change - wall))
    }

    /// When the clock on the open card moves on.
    fn next_minute(&self, now: Instant) -> Option<Instant> {
        let left = MINUTE_MS - self.wall_ms(now) % MINUTE_MS;
        (self.card == Some(Card::Home)).then(|| now + Duration::from_millis(left))
    }

    /// The meeting on show, or about to be.
    pub fn meeting(&self) -> Option<&Meeting> {
        self.upcoming
            .as_ref()
            .filter(|_| self.due)
            .map(|u| &u.meeting)
    }

    /// Minutes until the meeting starts, rounded up. Negative once it has
    /// been going for that long.
    pub fn meeting_minutes(&self, now: Instant) -> i64 {
        let wall = self.wall_ms(now);
        self.meeting().map_or(0, |m| {
            if wall < m.starts_at_ms {
                (m.starts_at_ms - wall).div_ceil(MINUTE_MS) as i64
            } else {
                -(((wall - m.starts_at_ms) / MINUTE_MS) as i64)
            }
        })
    }

    /// Returns the call's address, and puts the meeting away.
    pub fn join_meeting(&mut self) -> Option<String> {
        let link = self.meeting()?.link.clone()?;
        if let Some(next) = &mut self.upcoming {
            next.joined = true;
        }
        self.due = false;
        self.dismiss(|a| a == Alert::Meeting);
        if self.card == Some(Card::Meeting) {
            self.close();
        }
        Some(link)
    }

    pub fn set_release(&mut self, release: Option<Release>) {
        if release == self.release {
            return;
        }
        self.release = release;
        if self.release.is_none() {
            self.dismiss(|a| matches!(a, Alert::Update | Alert::UpdateFailed));
        }
    }

    /// Says that there is a newer version, unless something else is on show,
    /// which it would hide or be hidden by. True when it said so.
    pub fn announce(&mut self, now: Instant) -> bool {
        let free = self.release.is_some() && self.card.is_none() && self.alert.is_none();
        if free {
            self.raise(Alert::Update, now, UPDATE);
        }
        free
    }

    pub fn has_card(&self) -> bool {
        self.card.is_some()
    }

    /// A meeting is about to begin or has just begun, joined or not.
    pub fn meeting_close(&self, now: Instant) -> bool {
        let wall = self.wall_ms(now);
        self.upcoming.as_ref().is_some_and(|next| {
            let start = next.meeting.starts_at_ms;
            let end = next.meeting.ends_at_ms.min(start + MEETING_LATE_MS);
            wall + MEETING_SOON_MS >= start && wall < end
        })
    }

    pub fn set_updated(&mut self, now: Instant) {
        self.raise(Alert::Updated, now, ALERT);
    }

    pub fn update_failed(&mut self, now: Instant) {
        self.raise(Alert::UpdateFailed, now, UPDATE);
    }

    /// Puts the notice away and returns the release it was about.
    pub fn take_up_release(&mut self) -> Option<&Release> {
        self.dismiss(|a| matches!(a, Alert::Update | Alert::UpdateFailed));
        self.release.as_ref()
    }

    pub fn open_timer(&mut self) {
        if self.timer.is_some() {
            self.card = Some(Card::Timer);
            self.alert = None;
        }
    }

    pub fn set_microphone(&mut self, muted: Option<bool>, now: Instant) {
        let previous = std::mem::replace(&mut self.microphone, muted);
        if muted.is_some() && previous.is_some_and(|p| Some(p) != muted) {
            self.raise(Alert::Microphone, now, VOLUME);
        }
    }

    /// Whether a click on the microphone's dot can do something.
    pub fn can_mute(&self) -> bool {
        self.privacy.microphone && self.microphone.is_some()
    }

    pub fn set_downloads(&mut self, downloads: Vec<Download>) {
        self.downloads = downloads;
        if self.downloads.is_empty() {
            self.dismiss(|a| a == Alert::Download);
        }
    }

    pub fn set_downloaded(&mut self, file: Downloaded, now: Instant) {
        self.downloaded = Some(file);
        self.raise(Alert::Downloaded, now, DOWNLOADED);
    }

    /// How far these are together, 0 to 1, if every one can tell.
    pub fn loaded(downloads: &[Download]) -> Option<f32> {
        let shares: Option<Vec<f32>> = downloads
            .iter()
            .map(|d| {
                let total = d.total.filter(|t| *t > 0)?;
                Some((d.received as f64 / total as f64).min(1.0) as f32)
            })
            .collect();
        shares
            .filter(|s| !s.is_empty())
            .map(|s| s.iter().sum::<f32>() / s.len() as f32)
    }

    /// Puts the notice away and returns the file it was about.
    pub fn open_downloaded(&mut self) -> Option<PathBuf> {
        self.dismiss(|a| a == Alert::Downloaded);
        self.downloaded.take().map(|d| d.path)
    }

    pub fn drag_over(&mut self) {
        self.dropping = true;
        self.open_shelf();
    }

    pub fn drag_left(&mut self, now: Instant) {
        if std::mem::take(&mut self.dropping) {
            self.leave_at = Some(now + LEAVE);
        }
    }

    pub fn dropped(&mut self, files: Vec<PathBuf>, now: Instant) {
        self.dropping = false;
        // The same files again only move to the end.
        self.shelf.retain(|stack| stack.files != files);
        if self.shelf.len() >= SHELF_ROOM {
            self.close();
            self.raise(Alert::ShelfFull, now, ALERT);
            return;
        }
        if !files.is_empty() {
            let tile = Tile::new(&files);
            self.shelf.push(Stack { files, tile });
        }
        self.open_shelf();
        self.leave_at = Some(now + DROPPED);
    }

    pub fn open_shelf(&mut self) {
        self.card = Some(Card::Shelf);
        self.alert = None;
        self.leave_at = None;
    }

    /// Opens the shelf for someone whose pointer is still elsewhere.
    pub fn offer_shelf(&mut self, now: Instant) {
        self.open_shelf();
        self.leave_at = Some(now + SHELF_WAIT);
    }

    /// Takes a stack off the shelf. The files themselves stay where they are.
    pub fn forget(&mut self, index: usize) {
        if index < self.shelf.len() {
            self.shelf.remove(index);
        }
        if self.shelf.is_empty() && self.card == Some(Card::Shelf) {
            self.close();
        }
    }

    pub fn clear_shelf(&mut self) {
        self.shelf.clear();
        self.dragging = None;
        if self.card == Some(Card::Shelf) {
            self.close();
        }
    }

    pub fn begin_drag(&mut self, index: usize) -> Option<Vec<PathBuf>> {
        let files = self.shelf.get(index)?.files.clone();
        self.dragging = Some(index);
        self.leave_at = None;
        Some(files)
    }

    pub fn drag_ended(&mut self, taken: bool, now: Instant) {
        let Some(index) = self.dragging.take() else {
            return;
        };
        if self.card == Some(Card::Shelf) {
            self.leave_at = Some(now + LEAVE);
        }
        if taken {
            self.forget(index);
        }
    }

    pub fn set_media(&mut self, media: Option<NowPlaying>, now: Instant) {
        // What was already on when the app started is not news.
        let first = !std::mem::replace(&mut self.media_seen, true);
        match media {
            Some(next) => {
                let same = self
                    .media
                    .as_ref()
                    .is_some_and(|m| m.track_id == next.track_id && m.title == next.title);
                if !first && !next.title.is_empty() && !(same && self.live) {
                    self.unseen = true;
                }
                if next.playing && std::mem::take(&mut self.unseen) {
                    self.titles_until = Some(now + TITLES);
                }
                if self
                    .media
                    .as_ref()
                    .is_some_and(|m| m.track_id != next.track_id)
                {
                    self.scrub = None;
                }
                self.media = Some(next);
                self.live = true;
                self.gap_until = None;
            }
            None if self.live && self.gap_until.is_none() => {
                self.gap_until = Some(now + TRACK_GAP);
            }
            None => {}
        }
    }

    pub fn set_power(&mut self, power: Option<PowerState>, now: Instant) {
        let previous = std::mem::replace(&mut self.power, power);
        let Some(power) = power else { return };
        for (fired, level) in self.low_fired.iter_mut().zip(LOW) {
            if power.percent > level {
                *fired = false;
            }
        }
        let was_plugged = previous.map(|p| p.plugged_in);
        if power.plugged_in {
            let full = power.percent >= 100;
            if was_plugged == Some(false) {
                // Plugging in answers a low battery, whatever its rank.
                self.dismiss(|a| matches!(a, Alert::LowBattery(_)));
                self.raise(Alert::Charging(power.percent), now, ALERT);
                // Charging already says so; "Fully Charged" would repeat it.
                self.full_fired = full;
            } else {
                self.dismiss(|a| matches!(a, Alert::LowBattery(_) | Alert::OnBattery(_)));
                if full && !self.full_fired {
                    self.full_fired = true;
                    if previous.is_some_and(|p| p.percent < 100) {
                        self.raise(Alert::FullyCharged, now, ALERT);
                    }
                }
            }
            return;
        }
        self.full_fired = false;
        self.dismiss(|a| matches!(a, Alert::Charging(_) | Alert::FullyCharged));
        let mut crossed = false;
        for (fired, level) in self.low_fired.iter_mut().zip(LOW) {
            if power.percent <= level && !*fired {
                *fired = true;
                crossed = true;
            }
        }
        if crossed {
            self.raise(Alert::LowBattery(power.percent), now, ALERT);
        } else if was_plugged == Some(true) {
            self.raise(Alert::OnBattery(power.percent), now, UNPLUGGED);
        }
    }

    pub fn set_volume(&mut self, volume: Option<Volume>, now: Instant) {
        let Some(volume) = volume else { return };
        let previous = self.volume.replace(volume);
        let settling = self.settle_until.is_some_and(|t| now < t);
        if previous.is_some_and(|p| p != volume) && !settling {
            self.raise(Alert::Volume, now, VOLUME);
        }
    }

    pub fn set_output(&mut self, output: Option<AudioOutput>, now: Instant) {
        let first = !std::mem::replace(&mut self.output_seen, true);
        let Some(output) = output else { return };
        if let Some(old) = &mut self.output {
            if (&old.name, old.kind, old.wireless) == (&output.name, output.kind, output.wireless) {
                let news = old.battery.is_none() && output.battery.is_some();
                *old = output;
                // Long enough to read what just appeared.
                if let Some((Alert::Output(_), until)) = self.alert.as_mut().filter(|_| news) {
                    *until = (*until).max(now + VOLUME);
                }
                return;
            }
        }
        let kind = output.kind;
        let worth_saying = kind == OutputKind::Headphones || output.wireless;
        self.output = Some(output);
        if first {
            return;
        }
        self.settle_until = Some(now + OUTPUT_SETTLE);
        self.dismiss(|a| matches!(a, Alert::Volume | Alert::Output(_)));
        if worth_saying && kind != OutputKind::BuiltIn {
            self.raise(Alert::Output(kind), now, ALERT);
        }
    }

    fn raise(&mut self, alert: Alert, now: Instant, length: Duration) {
        if self.alert.is_none_or(|(a, _)| alert.rank() >= a.rank()) {
            // Raised while held, its whole length is still to come.
            self.alert = Some((alert, self.held.unwrap_or(now) + length));
        }
    }

    fn dismiss(&mut self, which: impl Fn(Alert) -> bool) {
        if self.alert.is_some_and(|(a, _)| which(a)) {
            self.alert = None;
        }
    }

    pub fn set_privacy(&mut self, privacy: Privacy) {
        self.privacy = privacy;
    }

    /// Whether a click on the pill opens a card. With an alert up it does
    /// something else, and a download has no card.
    pub fn opens_card(&self) -> bool {
        self.card.is_none()
            && self.alert.is_none()
            && self.held.is_none()
            && self.going_on().next() != Some(Activity::Download)
    }

    /// A click on the pill itself.
    pub fn click_pill(&mut self, now: Instant) {
        if self.alert.is_some_and(|(a, _)| a.is_timer()) {
            self.alert = None;
            return;
        }
        if self.due && matches!(self.alert, Some((Alert::Meeting, _))) {
            self.open_meeting();
            return;
        }
        let first = self.going_on().next();
        match first {
            Some(activity) => self.open(activity, now),
            None if self.alert.is_none() => self.card = Some(Card::Home),
            None => {}
        }
    }

    /// A click on the circle beside the pill.
    pub fn click_beside(&mut self, now: Instant) {
        if let Some(activity) = self.beside() {
            self.open(activity, now);
        }
    }

    fn open(&mut self, activity: Activity, now: Instant) {
        match activity {
            Activity::Music => {
                self.card = Some(Card::Music);
                self.alert = None;
            }
            Activity::Timer => self.open_timer(),
            Activity::Meeting => self.open_meeting(),
            Activity::Download => self.raise(Alert::Download, now, ALERT),
            Activity::Shelf => self.open_shelf(),
        }
    }

    fn open_meeting(&mut self) {
        self.card = Some(Card::Meeting);
        self.alert = None;
    }

    pub fn pointer_inside(&mut self, inside: bool, now: Instant) {
        if inside || self.card.is_none() || self.dragging.is_some() || self.dropping {
            self.leave_at = None;
        } else if self.leave_at.is_none() {
            self.leave_at = Some(now + LEAVE);
        }
    }

    /// Flips play state at once; the next media event has the final word.
    pub fn toggle(&mut self, now_ms: u64) -> Option<MediaCommand> {
        let media = self.media.as_mut()?;
        media.position_ms = media.position_at(now_ms);
        media.position_at_ms = now_ms;
        media.playing = !media.playing;
        Some(MediaCommand::Toggle)
    }

    pub fn finish_scrub(&mut self, now_ms: u64) -> Option<MediaCommand> {
        let position_ms = self.scrub.take()?;
        let media = self.media.as_mut()?;
        media.position_ms = position_ms;
        media.position_at_ms = now_ms;
        Some(MediaCommand::Seek { position_ms })
    }

    pub fn position(&self, now_ms: u64) -> u64 {
        self.scrub
            .or_else(|| self.media.as_ref().map(|m| m.position_at(now_ms)))
            .unwrap_or(0)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn track(id: &str) -> NowPlaying {
        NowPlaying {
            track_id: id.into(),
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

    fn power(percent: u8, plugged_in: bool) -> Option<PowerState> {
        Some(PowerState {
            percent,
            plugged_in,
            charging: plugged_in,
        })
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn charging_needs_a_real_plug_in() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_power(power(50, true), now);
        assert_eq!(model.presentation(), Presentation::Idle);
        model.set_power(power(50, false), now);
        model.set_power(power(50, true), now);
        assert_eq!(
            model.presentation(),
            Presentation::Alert(Alert::Charging(50))
        );
        model.tick(now + ALERT);
        assert_eq!(model.presentation(), Presentation::Idle);
    }

    #[test]
    fn low_battery_fires_once_per_threshold() {
        let now = Instant::now();
        let mut model = Model::default();
        let mut shown = Vec::new();
        for percent in [25, 20, 19, 11, 10, 9] {
            model.set_power(power(percent, false), now);
            if let Presentation::Alert(Alert::LowBattery(p)) = model.presentation() {
                shown.push(p);
            }
            model.tick(now + ALERT);
        }
        assert_eq!(shown, [20, 10]);
    }

    fn volume(percent: u8) -> Option<Volume> {
        Some(Volume {
            percent,
            muted: false,
        })
    }

    fn output(name: &str, kind: OutputKind) -> Option<AudioOutput> {
        Some(AudioOutput {
            name: name.into(),
            kind,
            wireless: kind != OutputKind::BuiltIn,
            battery: None,
        })
    }

    #[test]
    fn first_readings_are_only_recorded() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_volume(volume(40), now);
        model.set_output(output("AirPods Pro", OutputKind::Headphones), now);
        model.set_privacy(Privacy {
            microphone: true,
            camera: false,
        });
        model.set_power(power(100, true), now);
        assert_eq!(model.presentation(), Presentation::Idle);
        model.set_volume(volume(40), now);
        assert_eq!(model.presentation(), Presentation::Idle);
    }

    #[test]
    fn volume_changes_extend_one_alert() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_volume(volume(40), now);
        model.set_volume(volume(46), now);
        model.set_volume(volume(52), now + ms(1000));
        model.tick(now + ms(1000) + VOLUME - ms(1));
        assert_eq!(model.presentation(), Presentation::Alert(Alert::Volume));
        model.tick(now + ms(1000) + VOLUME);
        assert_eq!(model.presentation(), Presentation::Idle);
    }

    #[test]
    fn a_new_output_is_announced_without_its_volume() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_volume(volume(40), now);
        model.set_output(output("Speakers", OutputKind::BuiltIn), now);
        model.set_output(output("AirPods Pro", OutputKind::Headphones), now);
        model.set_volume(volume(70), now + ms(100));
        let headphones = Presentation::Alert(Alert::Output(OutputKind::Headphones));
        assert_eq!(model.presentation(), headphones);
        model.set_output(output("Speakers", OutputKind::BuiltIn), now + ms(200));
        model.set_volume(volume(40), now + ms(300));
        assert_eq!(model.presentation(), Presentation::Idle);
    }

    #[test]
    fn low_battery_outranks_the_volume_keys() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_volume(volume(40), now);
        model.set_power(power(21, false), now);
        model.set_power(power(20, false), now);
        model.set_volume(volume(46), now);
        let low = Presentation::Alert(Alert::LowBattery(20));
        assert_eq!(model.presentation(), low);
        model.set_power(power(20, true), now);
        let charging = Presentation::Alert(Alert::Charging(20));
        assert_eq!(model.presentation(), charging);
        model.set_volume(volume(52), now);
        assert_eq!(model.presentation(), Presentation::Alert(Alert::Volume));
    }

    #[test]
    fn unplugged_and_fully_charged() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_power(power(99, true), now);
        model.set_power(power(100, true), now);
        assert_eq!(
            model.presentation(),
            Presentation::Alert(Alert::FullyCharged)
        );
        model.tick(now + ALERT);
        model.set_power(power(99, true), now);
        model.set_power(power(100, true), now);
        assert_eq!(model.presentation(), Presentation::Idle);
        model.set_power(power(100, false), now);
        let unplugged = Presentation::Alert(Alert::OnBattery(100));
        assert_eq!(model.presentation(), unplugged);
        model.tick(now + UNPLUGGED);
        assert_eq!(model.presentation(), Presentation::Idle);
    }

    #[test]
    fn a_timer_rounds_up_pauses_and_finishes() {
        let now = Instant::now();
        let mut model = Model::default();
        model.start_timer(ms(300_000), now);
        assert_eq!(model.presentation(), Presentation::Timer);
        let shown = |m: &Model, at| m.timer.map(|t| t.seconds(at));
        assert_eq!(shown(&model, now), Some(300));
        assert_eq!(shown(&model, now + ms(1)), Some(300));
        assert_eq!(shown(&model, now + ms(1000)), Some(299));
        assert_eq!(shown(&model, now + ms(299_999)), Some(1));
        let timer = model.timer.expect("running");
        assert_eq!(timer.next_change(now + ms(400)), Some(now + ms(1000)));
        assert_eq!(timer.next_change(now + ms(1000)), Some(now + ms(2000)));

        model.toggle_timer(now + ms(10_500));
        assert_eq!(model.next_deadline(now), None);
        model.tick(now + ms(900_000));
        assert_eq!(shown(&model, now + ms(900_000)), Some(290));
        model.toggle_timer(now + ms(900_000));
        let end = now + ms(900_000 + 289_500);
        assert_eq!(model.next_deadline(now), Some(end));

        model.tick(end);
        assert!(model.timer.is_none());
        let done = Presentation::Alert(Alert::TimerDone);
        assert_eq!(model.presentation(), done);
        model.tick(end + TIMER_DONE - ms(1));
        assert_eq!(model.presentation(), done);
        model.tick(end + TIMER_DONE);
        assert_eq!(model.presentation(), Presentation::Idle);
    }

    #[test]
    fn a_finished_timer_waits_for_a_click_and_a_cancelled_one_is_gone() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_volume(volume(40), now);
        model.start_timer(ms(1000), now);
        model.click_pill(now);
        assert_eq!(model.presentation(), Presentation::TimerCard);
        model.tick(now + ms(1000));
        model.set_volume(volume(50), now + ms(1100));
        let done = Presentation::Alert(Alert::TimerDone);
        assert_eq!(model.presentation(), done);
        model.click_pill(now + ms(1200));
        assert_eq!(model.presentation(), Presentation::Idle);

        model.start_timer(ms(60_000), now);
        model.open_timer();
        model.cancel_timer();
        assert_eq!(model.presentation(), Presentation::Idle);
        assert_eq!(model.next_deadline(now), None);
    }

    #[test]
    fn music_keeps_the_pill_and_the_timer_steps_aside() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_media(Some(track("a")), now);
        model.start_timer(ms(60_000), now);
        assert_eq!(model.presentation(), Presentation::Compact);
        assert_eq!(model.beside(), Some(Activity::Timer));
        model.click_pill(now);
        assert_eq!(model.presentation(), Presentation::Expanded);
        assert_eq!(model.beside(), None);
        model.pointer_inside(false, now);
        model.tick(now + LEAVE);
        model.open_timer();
        model.set_media(None, now);
        model.tick(now + TRACK_GAP);
        assert_eq!(model.presentation(), Presentation::TimerCard);
    }

    #[test]
    fn short_gap_does_not_flash_idle_and_long_gap_collapses() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_media(Some(track("a")), now);
        model.click_pill(now);
        model.set_media(None, now);
        model.tick(now + ms(500));
        assert_eq!(model.presentation(), Presentation::Expanded);
        model.set_media(Some(track("b")), now + ms(500));
        model.tick(now + ms(900));
        assert_eq!(model.presentation(), Presentation::Expanded);
        model.set_media(None, now + ms(900));
        model.tick(now + ms(900) + TRACK_GAP);
        assert_eq!(model.presentation(), Presentation::Idle);
    }

    #[test]
    fn leaving_collapses_unless_scrubbing_or_returning() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_media(Some(track("a")), now);
        model.click_pill(now);
        model.pointer_inside(false, now);
        model.pointer_inside(true, now + ms(100));
        model.tick(now + ms(1000));
        assert_eq!(model.presentation(), Presentation::Expanded);
        model.scrub = Some(5_000);
        model.pointer_inside(false, now);
        model.tick(now + ms(1000));
        assert_eq!(model.presentation(), Presentation::Expanded);
        assert_eq!(
            model.finish_scrub(9_000),
            Some(MediaCommand::Seek { position_ms: 5_000 })
        );
        assert_eq!(model.position(9_000), 5_000);
        model.tick(now + ms(1000));
        assert_eq!(model.presentation(), Presentation::Compact);
    }

    #[test]
    fn nothing_going_on_opens_a_card_with_a_clock() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_clock(now, 30 * MINUTE_MS + 59_000);
        assert_eq!(model.next_deadline(now), None);
        model.click_pill(now);
        assert_eq!(model.presentation(), Presentation::HomeCard);
        assert_eq!(model.next_deadline(now), Some(now + ms(1000)));
        model.pointer_inside(false, now);
        model.tick(now + LEAVE);
        assert_eq!(model.presentation(), Presentation::Idle);
        assert_eq!(model.next_deadline(now), None);
    }
}
