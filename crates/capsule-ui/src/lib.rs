// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The island itself: which presentation to show, how it moves, what it draws.

mod enrolling;
mod face;
mod files;
mod model;
mod scene;
mod spring;
mod sudo;
mod tween;

use capsule_core::*;
use capsule_draw::{artwork::Artwork, Color};
use files::Tile;
use model::{Activity, Alert, FocusPlan, Model, Presentation};
use scene::{Control, Painter, Stage};
use spring::Spring;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tween::Tween;

const HIT_PADDING: f32 = 4.0;
/// The waveform redraws at about 30 fps.
const WAVE_FRAME: Duration = Duration::from_millis(33);
const CLOCK_FRAME: Duration = Duration::from_millis(250);
/// "Timer Done" fades and returns once in this many seconds.
const PULSE: f32 = 1.0;
/// How far the circle travels from inside the pill's end.
const SPLIT: f32 = scene::BUBBLE + scene::BUBBLE_GAP;
/// A press that travels this far on the shelf drags the files away.
const DRAG: f32 = 4.0;
/// Title marquee: pause, then points per second.
const SCROLL_WAIT: f32 = 1.2;
const SCROLL_SPEED: f32 = 30.0;

/// What is drawn for a track, decoded once.
#[derive(Default)]
struct Shown {
    id: String,
    title: String,
    artist: String,
    bytes: Option<Arc<[u8]>>,
    art: Option<Arc<Artwork>>,
}

impl Shown {
    fn track(&self) -> scene::Track<'_> {
        scene::Track {
            title: &self.title,
            artist: &self.artist,
            art: self.art.as_deref(),
        }
    }
}

/// How long the pointer rests on the pill before its card opens by itself, and
/// how long that card then ignores a click that was meant for the pill.
const REST: Duration = Duration::from_millis(300);
const MEANT: Duration = Duration::from_millis(400);

/// What the buttons on the home card start.
const FOCUS: FocusPlan = FocusPlan {
    work: Duration::from_secs(25 * 60),
    rest: Duration::from_secs(5 * 60),
    rounds: 4,
};
const TIMER: Duration = Duration::from_secs(5 * 60);

/// What a click asks of the rest of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Media(MediaCommand),
    /// An address for the browser.
    Open(String),
    /// A document for its own app.
    OpenFile(PathBuf),
    /// Any other file, to be shown in its folder and not opened.
    Reveal(PathBuf),
    /// Mute the microphone, or stop muting it.
    Mute(bool),
    /// Install the newer version.
    Update,
    /// Look for the person's face again.
    ScanFace,
    /// Put the card away that is learning a face.
    CancelEnrolling,
    /// Let the face answer `sudo`: this starts the scan.
    AllowSudo,
    /// Have `sudo` ask for the password instead.
    DeclineSudo,
}

impl Action {
    fn file(path: PathBuf) -> Self {
        if files::is_document(&path) {
            Self::OpenFile(path)
        } else {
            Self::Reveal(path)
        }
    }
}

/// What can have the whole island.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Owner {
    Face,
    Enrolling,
    Sudo,
}

pub struct IslandView {
    stage: Stage,
    settings: Settings,
    /// Off the screen, by choice or for want of anything to show.
    hidden: bool,
    /// The face unlock, or the card that learns a face, which take the whole
    /// island while they are up.
    face: face::Face,
    enrolling: enrolling::Card,
    sudo: sudo::Card,
    /// Who has it: `true` for the face unlock, `false` for the card.
    taken: Option<Owner>,
    /// Behind someone else's fullscreen window.
    covered: bool,
    reduced_motion: bool,
    model: Model,
    painter: Painter,
    /// The newer version still has to be spoken of, once it can be seen.
    reminding: bool,
    reminded: bool,

    width: Spring,
    height: Spring,
    press: Spring,
    bar: Spring,
    activity: Spring,
    /// The volume bar, in percent: a spring's rest threshold is too coarse for
    /// a fraction.
    level: Spring,
    split: Spring,
    /// When the springs were last advanced.
    stepped: Instant,
    born: Instant,

    media_alpha: Tween,
    card_alpha: Tween,
    alert_alpha: Tween,
    home_alpha: Tween,
    dot_alpha: Tween,
    timer_alpha: Tween,
    timer_card_alpha: Tween,
    bubble_alpha: Tween,
    titles_alpha: Tween,
    meeting_alpha: Tween,
    meeting_card_alpha: Tween,
    download_alpha: Tween,
    shelf_alpha: Tween,
    shelf_card_alpha: Tween,
    /// The microphone in place of its dot.
    badge: Tween,
    /// Play and pause changing places.
    replaced: Tween,
    swap: Tween,

    shown: Shown,
    previous: Option<Shown>,
    alert: Option<Alert>,
    /// The indicator's last color, kept while it fades out.
    dot: Color,
    /// The timer's last reading, kept while it fades out.
    countdown: scene::Countdown,
    /// The meeting on show and its minutes, kept while it fades out.
    meeting: Option<Meeting>,
    minutes: i64,
    /// Points that the title and artist take up side by side.
    titles_width: f32,
    /// The open card, or the last one.
    card: Presentation,
    /// What the circle holds, kept while it fades out. The same goes for the
    /// rest here.
    beside: Option<Activity>,
    loading: scene::Loading,
    arrived: scene::Arrived,
    /// The version that an alert is about.
    version: String,
    /// What browsers download, and the app itself.
    downloads: Vec<Download>,
    update: Option<Download>,
    tiles: Vec<Tile>,
    dropping: bool,
    /// Something on show reads differently than when it was last drawn, which
    /// takes a frame even if nothing moves.
    stale: bool,
    today: Today,
    /// Whether the music plays and the timer runs, as last drawn.
    going: (bool, bool),
    done_since: Instant,
    pointer: Option<(f32, f32)>,
    pressed: Option<Control>,
    pressed_at: (f32, f32),
    /// When a pointer that rests on the pill opens its card.
    open_at: Option<Instant>,
    /// The pointer has clicked since it came to the pill, so it knows how to.
    clicked: bool,
    /// A card that opened by itself takes no clicks before this.
    deaf_until: Option<Instant>,
    expanded_since: Option<Instant>,
    title_overflow: f32,
}

impl IslandView {
    pub fn new(settings: Settings, reduced_motion: bool, now: Instant) -> Self {
        let clear = Tween::new(0.0, now);
        let mut view = Self {
            stage: Stage::default(),
            settings,
            hidden: !settings.show_island || settings.hide_when_idle,
            reduced_motion,
            face: face::Face::new(now),
            enrolling: enrolling::Card::new(now),
            sudo: sudo::Card::new(now),
            taken: None,
            covered: false,
            model: Model::default(),
            painter: Painter::new(),
            reminding: false,
            reminded: false,
            width: Spring::new(58.0),
            height: Spring::new(30.0),
            press: Spring::new(1.0),
            bar: Spring::new(0.0),
            activity: Spring::new(0.0),
            level: Spring::new(0.0),
            split: Spring::new(0.0),
            stepped: now,
            born: now,
            media_alpha: clear,
            card_alpha: clear,
            alert_alpha: clear,
            home_alpha: clear,
            dot_alpha: clear,
            timer_alpha: clear,
            timer_card_alpha: clear,
            bubble_alpha: clear,
            titles_alpha: clear,
            meeting_alpha: clear,
            meeting_card_alpha: clear,
            download_alpha: clear,
            shelf_alpha: clear,
            shelf_card_alpha: clear,
            badge: clear,
            replaced: Tween::new(1.0, now),
            swap: Tween::new(1.0, now),
            shown: Shown::default(),
            previous: None,
            alert: None,
            dot: Color::TRANSPARENT,
            countdown: scene::Countdown::default(),
            meeting: None,
            minutes: 0,
            titles_width: 0.0,
            card: Presentation::Expanded,
            beside: None,
            loading: scene::Loading::default(),
            arrived: scene::Arrived::default(),
            version: String::new(),
            downloads: Vec::new(),
            update: None,
            tiles: Vec::new(),
            dropping: false,
            today: Today::default(),
            stale: false,
            going: (false, false),
            done_since: now,
            pointer: None,
            pressed: None,
            pressed_at: (0.0, 0.0),
            open_at: None,
            clicked: false,
            deaf_until: None,
            expanded_since: None,
            title_overflow: 0.0,
        };
        view.model.show_titles = settings.show_song_titles;
        if view.hidden {
            view.width = Spring::new(0.0);
            view.height = Spring::new(0.0);
        }
        view
    }

    pub fn set_media(&mut self, media: Option<NowPlaying>, now: Instant) {
        self.step(now);
        if let Some(next) = &media {
            self.show(next, now);
        }
        // Players repeat themselves.
        self.stale |= self.model.media != media;
        self.model.set_media(media, now);
        self.sync(now);
    }

    /// Where the face unlock is. While it is not hidden, nothing else shows.
    pub fn set_face(&mut self, scan: FaceScan, style: FaceStyle, now: Instant) {
        self.step(now);
        let from = self.island_size();
        self.face
            .set(scan, style, self.stage, from, self.reduced_motion, now);
        self.hand_over(now);
    }

    /// What `sudo` asks, or `None` when that is over. It shows even while the
    /// island is switched off, or `sudo` would wait for nothing.
    pub fn set_sudo(&mut self, ask: Option<SudoAsk>, now: Instant) {
        self.step(now);
        let from = self.island_size();
        self.sudo
            .set(ask, self.stage, from, self.reduced_motion, now);
        self.hand_over(now);
    }

    /// The card that learns a face, or `None` to put it away.
    pub fn set_enrolling(&mut self, enrolling: Option<Enrolling>, now: Instant) {
        self.step(now);
        let from = self.island_size();
        self.enrolling
            .set(enrolling, self.stage, from, self.reduced_motion, now);
        self.hand_over(now);
    }

    fn island_size(&self) -> (f32, f32) {
        (self.width.value, self.height.value)
    }

    /// Who has the island to itself, the first of them first.
    fn owner(&self) -> Option<Owner> {
        if self.face.owns() {
            Some(Owner::Face)
        } else if self.enrolling.owns() {
            Some(Owner::Enrolling)
        } else {
            self.sudo.owns().then_some(Owner::Sudo)
        }
    }

    /// Takes the island from the rest, or gives it back.
    fn hand_over(&mut self, now: Instant) {
        let owner = self.owner();
        let before = std::mem::replace(&mut self.taken, owner);
        if before.is_some() == owner.is_some() {
            return;
        }
        // Alerts keep their time until they can be seen.
        self.model.hold(owner.is_some(), now);
        self.pointer = None;
        self.pressed = None;
        if let (Some(had), None) = (before, owner) {
            let (width, height) = match had {
                Owner::Face => self.face.size(),
                Owner::Enrolling => self.enrolling.size(),
                Owner::Sudo => self.sudo.size(),
            };
            self.width = Spring::new(width);
            self.height = Spring::new(height);
            // What comes back fades in, as on any change.
            for tween in [
                &mut self.media_alpha,
                &mut self.card_alpha,
                &mut self.alert_alpha,
                &mut self.home_alpha,
                &mut self.timer_alpha,
                &mut self.timer_card_alpha,
                &mut self.titles_alpha,
                &mut self.meeting_alpha,
                &mut self.meeting_card_alpha,
                &mut self.download_alpha,
                &mut self.shelf_alpha,
                &mut self.shelf_card_alpha,
                &mut self.dot_alpha,
                &mut self.bubble_alpha,
            ] {
                *tween = Tween::new(0.0, now);
            }
            self.sync(now);
        }
    }

    pub fn set_power(&mut self, power: Option<PowerState>, now: Instant) {
        self.step(now);
        self.model.set_power(power, now);
        self.refresh(now);
    }

    pub fn set_volume(&mut self, volume: Option<Volume>, now: Instant) {
        self.step(now);
        let showing = self.alert_alpha.value(now) > 0.0 && self.alert == Some(Alert::Volume);
        // A bar that is arriving starts where the level was.
        if let Some(old) = self.model.volume.filter(|_| !showing) {
            self.level = Spring::new(f32::from(old.percent));
        }
        self.model.set_volume(volume, now);
        self.refresh(now);
    }

    pub fn set_output(&mut self, output: Option<AudioOutput>, now: Instant) {
        self.step(now);
        self.model.set_output(output, now);
        self.refresh(now);
    }

    pub fn set_privacy(&mut self, privacy: Privacy, now: Instant) {
        self.step(now);
        self.model.set_privacy(privacy);
        self.refresh(now);
    }

    /// Call with the wall clock before anything else on each event.
    pub fn set_clock(&mut self, now: Instant, now_ms: u64) {
        self.model.set_clock(now, now_ms);
    }

    pub fn set_meeting(&mut self, meeting: Option<Meeting>, now: Instant) {
        self.step(now);
        self.model.set_meeting(meeting, now);
        self.refresh(now);
    }

    /// Whether the card with the clock is open, which needs [`Self::set_today`].
    pub fn at_home(&self) -> bool {
        self.model.presentation() == Presentation::HomeCard
    }

    /// What the clock on the home card reads. Call before drawing it.
    pub fn set_today(&mut self, today: Today) {
        self.stale |= self.today != today;
        self.today = today;
    }

    /// True while a meeting that can be joined is on show.
    pub fn can_join(&self) -> bool {
        self.model.meeting().is_some_and(|m| m.link.is_some())
    }

    /// Returns the call's address, and puts the meeting away.
    pub fn join_meeting(&mut self, now: Instant) -> Option<String> {
        self.step(now);
        let link = self.model.join_meeting();
        self.refresh(now);
        link
    }

    pub fn set_release(&mut self, release: Option<Release>, now: Instant) {
        self.step(now);
        if let Some(release) = &release {
            self.version.clone_from(&release.version);
        }
        self.reminding &= release.is_some();
        self.model.set_release(release);
        self.refresh(now);
    }

    /// Shows that there is a newer version, now or as soon as the island can
    /// be seen and has nothing else to say.
    pub fn remind(&mut self, now: Instant) {
        self.step(now);
        self.reminding = true;
        self.sync(now);
    }

    /// The reminder is not wanted any more.
    pub fn forget_reminder(&mut self) {
        self.reminding = false;
    }

    /// True while a reminder waits to be seen.
    pub fn reminding(&self) -> bool {
        self.reminding
    }

    /// True once after a reminder came on screen.
    pub fn take_reminded(&mut self) -> bool {
        std::mem::take(&mut self.reminded)
    }

    /// Whether browsers are downloading something that is on show.
    pub fn has_downloads(&self) -> bool {
        !self.downloads.is_empty()
    }

    pub fn has_card(&self) -> bool {
        self.model.has_card()
    }

    /// A meeting is about to begin or has just begun.
    pub fn meeting_close(&self, now: Instant) -> bool {
        self.model.meeting_close(now)
    }

    /// How much of the new version is here, 0 to 1. `None` when none is coming.
    pub fn set_updating(&mut self, share: Option<f32>, now: Instant) {
        const WHOLE: f32 = 1000.0;
        if share.is_some() {
            // What the notice asks for is under way.
            self.reminding = false;
            self.model.take_up_release();
        }
        self.update = share.map(|share| Download {
            id: "livecapsule".into(),
            name: "LiveCapsule".into(),
            received: (share * WHOLE) as u64,
            total: Some(WHOLE as u64),
        });
        self.show_downloads(now);
    }

    /// Says that this version has just taken the place of an older one.
    pub fn set_updated(&mut self, version: &str, now: Instant) {
        self.step(now);
        self.version = version.into();
        self.model.set_updated(now);
        self.refresh(now);
    }

    pub fn update_failed(&mut self, now: Instant) {
        self.set_updating(None, now);
        self.model.update_failed(now);
        self.refresh(now);
    }

    /// Whether the microphone is muted; `None` when it cannot be.
    pub fn set_microphone(&mut self, muted: Option<bool>, now: Instant) {
        self.step(now);
        self.model.set_microphone(muted, now);
        self.refresh(now);
    }

    /// Asks for the opposite of what the microphone is now. The island changes
    /// once the system says that it did.
    pub fn toggle_microphone(&self) -> Option<Action> {
        self.model.microphone.map(|muted| Action::Mute(!muted))
    }

    /// Everything that is being downloaded, the oldest first.
    pub fn set_downloads(&mut self, downloads: Vec<Download>, now: Instant) {
        self.downloads = downloads;
        self.show_downloads(now);
    }

    fn show_downloads(&mut self, now: Instant) {
        self.step(now);
        let downloads: Vec<Download> = self.update.iter().chain(&self.downloads).cloned().collect();
        if !downloads.is_empty() {
            let fraction = Model::loaded(&downloads);
            self.loading = scene::Loading {
                fraction,
                amount: fraction.map_or_else(
                    || files::size(downloads.iter().map(|d| d.received).sum()),
                    |f| format!("{}%", (f * 100.0) as u8),
                ),
                name: match downloads.as_slice() {
                    [one] if !one.name.is_empty() => one.name.clone(),
                    [_] => "Download".into(),
                    more => format!("{} downloads", more.len()),
                },
            };
        }
        self.model.set_downloads(downloads);
        self.refresh(now);
    }

    pub fn set_downloaded(&mut self, file: Downloaded, now: Instant) {
        self.step(now);
        self.arrived = scene::Arrived {
            name: file.name.clone(),
            opens: files::is_document(&file.path),
        };
        self.model.set_downloaded(file, now);
        self.refresh(now);
    }

    /// Files that are dragged onto the island, or that it gave away.
    pub fn files(&mut self, event: FileDrag, now: Instant) {
        self.step(now);
        if self.taken.is_some() {
            return;
        }
        self.pointer = None;
        self.pressed = None;
        match event {
            FileDrag::Over { .. } => self.model.drag_over(),
            FileDrag::Left => self.model.drag_left(now),
            FileDrag::Dropped { files, .. } => self.model.dropped(files, now),
            FileDrag::Ended { taken } => self.model.drag_ended(taken, now),
        }
        self.sync(now);
    }

    /// The files to drag to another app, once a press on the shelf has become a
    /// drag. [`FileDrag::Ended`] has to follow.
    pub fn take_drag(&mut self, now: Instant) -> Option<Vec<PathBuf>> {
        let Some(Control::Tile(index)) = self.pressed else {
            return None;
        };
        let (x, y) = self.pointer?;
        if (x - self.pressed_at.0).hypot(y - self.pressed_at.1) < DRAG {
            return None;
        }
        self.step(now);
        self.pressed = None;
        self.pointer = None;
        let files = self.model.begin_drag(index);
        self.refresh(now);
        files
    }

    pub fn open_shelf(&mut self, now: Instant) {
        self.step(now);
        self.model.offer_shelf(now);
        self.refresh(now);
    }

    pub fn clear_shelf(&mut self, now: Instant) {
        self.step(now);
        self.model.clear_shelf();
        self.refresh(now);
    }

    pub fn has_files(&self) -> bool {
        !self.model.shelf.is_empty()
    }

    /// Whether a fullscreen app covers the display.
    pub fn set_covered(&mut self, covered: bool, now: Instant) {
        self.step(now);
        self.covered = covered;
        self.refresh(now);
    }

    /// Replaces any running timer.
    pub fn start_timer(&mut self, length: Duration, now: Instant) {
        self.step(now);
        self.model.start_timer(length, now);
        self.refresh(now);
    }

    /// Rounds of work with breaks between them. Replaces any running timer.
    pub fn start_focus(&mut self, work: Duration, rest: Duration, rounds: u8, now: Instant) {
        self.step(now);
        self.model
            .start_focus(FocusPlan { work, rest, rounds }, now);
        self.refresh(now);
    }

    /// Goes on to the next break or round at once.
    pub fn skip_phase(&mut self, now: Instant) {
        self.step(now);
        self.model.skip_phase(now);
        self.refresh(now);
    }

    /// True while there are rounds of focus to skip through.
    pub fn has_focus(&self) -> bool {
        self.model.focus.is_some()
    }

    pub fn cancel_timer(&mut self, now: Instant) {
        self.step(now);
        self.model.cancel_timer();
        self.refresh(now);
    }

    /// True while a timer runs or is paused.
    pub fn has_timer(&self) -> bool {
        self.model.timer.is_some()
    }

    /// The camera housing of the display the island is on, if it has one.
    pub fn set_notch(&mut self, notch: Option<Notch>, now: Instant) {
        if self.stage.notch == notch {
            return;
        }
        self.stage = Stage { notch };
        self.face.place(self.stage, self.reduced_motion);
        self.enrolling.place(self.stage, self.reduced_motion);
        self.sudo.place(self.stage, self.reduced_motion);
        self.refresh(now);
        // Another display is not something to animate between.
        self.width.snap();
        self.height.snap();
    }

    pub fn set_settings(&mut self, settings: Settings, now: Instant) {
        self.step(now);
        self.settings = settings;
        self.model.show_titles = settings.show_song_titles;
        self.open_at = None;
        self.refresh(now);
    }

    pub fn pointer(&mut self, event: PointerEvent, now: Instant) -> Option<Action> {
        self.step(now);
        if self.face.owns() {
            return self.face.pointer(event, now);
        }
        if self.enrolling.owns() {
            return self.enrolling.pointer(event, now);
        }
        if self.sudo.owns() {
            return self.sudo.pointer(event, now);
        }
        let scrubbed = self.model.scrub;
        let mut command = None;
        match event {
            PointerEvent::Moved { x, y } => {
                self.pointer = Some((x, y));
                self.scrub_to(x);
                let inside = self.hit_region().contains(x, y);
                self.model.pointer_inside(inside, now);
                self.rest(now);
            }
            PointerEvent::Left => {
                self.pointer = None;
                self.pressed = None;
                self.rest(now);
                self.model.pointer_inside(false, now);
            }
            PointerEvent::Down { x, y } => {
                self.pointer = Some((x, y));
                let deaf = self.deaf_until.is_some_and(|t| now < t);
                self.pressed = self.control_at(x, y).filter(|_| !deaf);
                self.pressed_at = (x, y);
                self.clicked = true;
                self.open_at = None;
                if self.pressed == Some(Control::Progress) {
                    self.model.scrub = Some(0);
                    self.scrub_to(x);
                }
            }
            PointerEvent::Up { x, y } => {
                let pressed = self.pressed.take();
                if pressed == Some(Control::Progress) {
                    command = self.model.finish_scrub(now_ms()).map(Action::Media);
                } else if pressed.is_some() && pressed == self.control_at(x, y) {
                    command = self.click(pressed, now);
                }
                // A drag may end far outside, with no `Left` to follow.
                let inside = self.hit_region().contains(x, y);
                self.model.pointer_inside(inside, now);
            }
        }
        // The bar follows the finger, and not a spring.
        self.stale |= self.model.scrub != scrubbed;
        self.sync(now);
        command
    }

    /// Follows a pointer that has moved, and opens nothing itself.
    fn rest(&mut self, now: Instant) {
        // Only where a click opens the card: at the pill's end it may mute.
        let on_pill = self.hover() == Some(Control::Pill);
        self.clicked &= on_pill;
        let may = self.settings.open_on_hover && !self.clicked && self.model.opens_card();
        if !on_pill || !may {
            self.open_at = None;
        } else if self.open_at.is_none() {
            self.open_at = Some(now + REST);
        }
    }

    /// Opens the card of a pill that the pointer has rested on for long enough.
    fn open_rested(&mut self, now: Instant) {
        if self.open_at.is_none_or(|t| now < t) {
            return;
        }
        self.open_at = None;
        // An alert may have come up since.
        if !self.hidden && self.hover() == Some(Control::Pill) && self.model.opens_card() {
            self.model.click_pill(now);
            self.deaf_until = Some(now + MEANT);
        }
    }

    pub fn draw(&mut self, canvas: &mut Canvas<'_>, now: Instant) {
        self.step(now);
        self.open_rested(now);
        self.sync(now);
        self.stale = false;
        if self.face.owns() {
            return self.face.draw(canvas, now);
        }
        if self.enrolling.owns() {
            return self.enrolling.draw(canvas, self.painter.text(), now);
        }
        if self.sudo.owns() {
            return self.sudo.draw(canvas, self.painter.text(), now);
        }
        if self.swap.done(now) {
            self.previous = None;
        }
        let time = now.saturating_duration_since(self.born).as_secs_f32();
        let activity = self.activity.value.clamp(0.0, 1.0);
        let alert_size = self.alert_size();
        let frame = scene::Frame {
            stage: self.stage,
            width: self.width.value,
            height: self.height.value,
            media: self.model.media.as_ref(),
            track: self.shown.track(),
            previous_track: self.previous.as_ref().map(Shown::track),
            swap: self.swap.value(now),
            media_alpha: self.media_alpha.value(now),
            card_alpha: self.card_alpha.value(now),
            alert: self.alert,
            alert_alpha: self.alert_alpha.value(now),
            alert_size,
            volume: self.model.volume.unwrap_or(Volume {
                percent: 0,
                muted: false,
            }),
            level: self.level.value,
            output_name: self.model.output.as_ref().map_or("", |o| &o.name),
            output_battery: self.model.output.as_ref().and_then(|o| o.battery),
            version: &self.version,
            titles_alpha: self.titles_alpha.value(now),
            titles_size: self.stage.titles(self.titles_width),
            meeting: self.meeting.as_ref(),
            minutes: self.minutes,
            meeting_alpha: self.meeting_alpha.value(now),
            meeting_card_alpha: self.meeting_card_alpha.value(now),
            dot: self.dot,
            dot_alpha: self.dot_alpha.value(now),
            today: &self.today,
            power: self.model.power,
            home_alpha: self.home_alpha.value(now),
            card: self.card_size(self.card),
            music_card: self.card == Presentation::Expanded,
            countdown: self.countdown,
            timer_alpha: self.timer_alpha.value(now),
            timer_card_alpha: self.timer_card_alpha.value(now),
            split: self.split.value,
            bubble_alpha: self.bubble_alpha.value(now),
            beside: self.beside,
            loading: &self.loading,
            download_alpha: self.download_alpha.value(now),
            arrived: &self.arrived,
            tiles: &self.tiles,
            shelf_alpha: self.shelf_alpha.value(now),
            shelf_card_alpha: self.shelf_card_alpha.value(now),
            dropping: self.dropping,
            dragging: self.model.dragging,
            muted: self.model.microphone == Some(true),
            can_mute: self.model.microphone.is_some(),
            badge: self.badge.value(now),
            replaced: self.replaced.value(now),
            pulse: self.pulse(now),
            bars: bars(time, activity),
            position_ms: self.model.position(now_ms()),
            title_scroll: self.title_scroll(now),
            hover: self.hover(),
            press: self.press.value,
            pressed: self.pressed,
            bar_grow: self.bar.value.clamp(0.0, 1.0),
            lens: self.settings.show_lens,
            blur: !self.reduced_motion,
        };
        self.painter.draw(canvas, &frame);
    }

    pub fn next_frame(&self, now: Instant) -> NextFrame {
        if let Some(owner) = self.taken {
            let own = match owner {
                Owner::Face => self.face.next_frame(now),
                Owner::Enrolling => self.enrolling.next_frame(now),
                Owner::Sudo => self.sudo.next_frame(now),
            };
            // A countdown behind it still has to end on time.
            return match (own, self.model.next_deadline(now)) {
                (NextFrame::Now, _) => NextFrame::Now,
                (_, Some(end)) if end <= now => NextFrame::Now,
                (NextFrame::At(at), Some(end)) => NextFrame::At(at.min(end)),
                (NextFrame::Idle, Some(end)) => NextFrame::At(end),
                (own, None) => own,
            };
        }
        let springs = [
            &self.width,
            &self.height,
            &self.press,
            &self.bar,
            &self.activity,
            &self.level,
            &self.split,
        ];
        let tweens = [
            &self.media_alpha,
            &self.card_alpha,
            &self.alert_alpha,
            &self.home_alpha,
            &self.dot_alpha,
            &self.timer_alpha,
            &self.timer_card_alpha,
            &self.bubble_alpha,
            &self.titles_alpha,
            &self.meeting_alpha,
            &self.meeting_card_alpha,
            &self.download_alpha,
            &self.shelf_alpha,
            &self.shelf_card_alpha,
            &self.badge,
            &self.replaced,
            &self.swap,
        ];
        if springs.iter().any(|s| !s.settled()) || tweens.iter().any(|t| !t.done(now)) {
            return NextFrame::Now;
        }
        if self.off() {
            // A hidden timer still has to finish, and a meeting to come near.
            return match self.model.next_deadline(now) {
                Some(end) if end <= now => NextFrame::Now,
                Some(end) => NextFrame::At(end),
                None => NextFrame::Idle,
            };
        }
        if self.stale && !self.hidden {
            return NextFrame::Now;
        }
        let presentation = self.model.presentation();
        let mut next = self.model.next_deadline(now);
        let mut at = |time: Instant| next = Some(next.map_or(time, |n| n.min(time)));
        self.open_at.into_iter().for_each(&mut at);
        if self.settings.hide_when_idle && !self.hidden {
            self.model.quiet_at().into_iter().for_each(&mut at);
        }
        if self.model.playing() && presentation.shows_music() && !self.hidden {
            if !self.reduced_motion {
                at(now + WAVE_FRAME);
            } else if presentation == Presentation::Expanded {
                at(now + CLOCK_FRAME);
            }
        }
        let counting = matches!(presentation, Presentation::Timer | Presentation::TimerCard)
            || self.model.beside() == Some(Activity::Timer);
        if let Some(change) = self.model.timer.and_then(|t| t.next_change(now)) {
            if counting {
                at(change);
            }
        }
        let pulsing = matches!(presentation, Presentation::Alert(a) if a.is_timer());
        if pulsing && !self.reduced_motion {
            at(now + WAVE_FRAME);
        }
        let marquee = self
            .expanded_since
            .filter(|_| presentation == Presentation::Expanded && self.title_overflow > 0.0);
        if let Some(since) = marquee {
            let t = now.saturating_duration_since(since).as_secs_f32();
            if t < SCROLL_WAIT {
                at(since + Duration::from_secs_f32(SCROLL_WAIT));
            } else if t < self.scroll_end() {
                at(now + WAVE_FRAME);
            }
        }
        match next {
            None => NextFrame::Idle,
            Some(time) if time <= now => NextFrame::Now,
            Some(time) => NextFrame::At(time),
        }
    }

    /// Hidden whatever happens. Only a countdown that ends still shows over a
    /// fullscreen app, because someone asked to be told.
    fn off(&self) -> bool {
        let done = matches!(self.model.presentation(), Presentation::Alert(a) if a.is_timer());
        !self.settings.show_island || self.covered && self.settings.hide_in_fullscreen && !done
    }

    pub fn hit_region(&self) -> Rect {
        if self.face.owns() {
            return self.face.hit_region();
        }
        if self.enrolling.owns() {
            return self.enrolling.hit_region();
        }
        if self.sudo.owns() {
            return self.sudo.hit_region();
        }
        if self.hidden {
            return Rect::default();
        }
        let pill = self.pill_region();
        if self.model.beside().is_none() {
            return pill;
        }
        // One rectangle over both shapes; the gap between them is small.
        let circle = self.bubble();
        let right = (circle.x + circle.width + HIT_PADDING).max(pill.x + pill.width);
        Rect::new(pill.x, pill.y, right - pill.x, pill.height)
    }

    /// Where the circle settles beside the pill.
    fn bubble(&self) -> Rect {
        let pill = self.stage.shape((self.width.target, self.height.target));
        self.stage.bubble(pill, SPLIT)
    }

    fn pill_region(&self) -> Rect {
        // While collapsing, stay large until the shape has arrived.
        let size = |s: &Spring| {
            if s.settled() {
                s.target
            } else {
                s.target.max(s.value)
            }
        };
        let shape = self.stage.shape((size(&self.width), size(&self.height)));
        Rect::new(
            shape.x - HIT_PADDING,
            shape.y - HIT_PADDING,
            shape.width + 2.0 * HIT_PADDING,
            shape.height + 2.0 * HIT_PADDING,
        )
    }

    fn step(&mut self, now: Instant) {
        let seconds = now.saturating_duration_since(self.stepped).as_secs_f32();
        self.stepped = self.stepped.max(now);
        for spring in [
            &mut self.width,
            &mut self.height,
            &mut self.press,
            &mut self.bar,
            &mut self.activity,
            &mut self.level,
            &mut self.split,
        ] {
            spring.advance(seconds);
        }
        self.face.advance(now);
        self.enrolling.advance(now);
        self.sudo.advance(now);
        self.hand_over(now);
        self.model.tick(now);
    }

    /// `sync` after news, which may change what is on show without moving it.
    fn refresh(&mut self, now: Instant) {
        self.stale = true;
        self.sync(now);
    }

    /// Points every animation at what the model now says.
    fn sync(&mut self, now: Instant) {
        if self.reminding && !self.off() && self.model.announce(now) {
            self.reminding = false;
            self.reminded = true;
        }
        let presentation = self.model.presentation();
        let region = self.hit_region();
        let held = self.pointer.is_some_and(|(x, y)| region.contains(x, y));
        self.model.note_pause(held, now);
        self.hidden = self.off() || self.settings.hide_when_idle && self.model.quiet(now);
        if self.hidden {
            // It may come back under a pointer that has long moved on.
            self.pointer = None;
            self.open_at = None;
        }
        let visible = !self.hidden && presentation.shows_music();
        if let Some(meeting) = self.model.meeting() {
            let minutes = self.model.meeting_minutes(now);
            self.stale |= minutes != self.minutes;
            self.minutes = minutes;
            if self.meeting.as_ref() != Some(meeting) {
                self.meeting = Some(meeting.clone());
            }
        }
        if let Some(timer) = self.model.timer {
            let reading = scene::Countdown {
                seconds: timer.seconds(now),
                fraction: timer.fraction(now),
                paused: timer.paused(),
                phase: timer.phase,
                rounds: self.model.focus.map_or(0, |plan| plan.rounds),
            };
            // The ring moves on with the seconds.
            let read = |c: &scene::Countdown| (c.seconds, c.paused, c.phase, c.rounds);
            self.stale |= read(&reading) != read(&self.countdown);
            self.countdown = reading;
        }
        let going = (
            self.model.playing(),
            self.model.timer.is_some_and(|t| !t.paused()),
        );
        if going != self.going {
            // Only worth watching on the card that shows it.
            let seen = match presentation {
                Presentation::Expanded => going.0 != self.going.0,
                Presentation::TimerCard => going.1 != self.going.1,
                _ => false,
            };
            if seen {
                self.replaced = Tween::new(0.0, now);
                self.replaced.aim(1.0, now, 0, 220);
            }
            self.going = going;
        }
        if let Some(beside) = self.model.beside() {
            self.beside = Some(beside);
        }
        if presentation == Presentation::ShelfCard || !self.model.shelf.is_empty() {
            self.stale |= self.dropping != self.model.dropping;
            self.dropping = self.model.dropping;
            if !self
                .tiles
                .iter()
                .eq(self.model.shelf.iter().map(|s| &s.tile))
            {
                self.tiles = self.model.shelf.iter().map(|s| s.tile.clone()).collect();
                self.stale = true;
            }
        }
        // First, so that the alert is known when the pill is sized for it.
        self.fade(now, visible);
        let expanded = presentation.is_card();
        if expanded {
            self.card = presentation;
        }
        let hovered = !expanded
            && self
                .pointer
                .is_some_and(|(x, y)| self.pill_region().contains(x, y));

        let (mut w, mut h) = match presentation {
            Presentation::Idle if self.model.privacy != Privacy::default() => {
                self.stage.idle_with_dot()
            }
            Presentation::Idle => self.stage.idle(),
            Presentation::Compact => self.stage.compact(),
            Presentation::Titles => self.stage.titles(self.titles_width),
            card if card.is_card() => self.card_size(card),
            Presentation::Alert(_) => self.alert_size(),
            Presentation::Timer => self.stage.timer(self.countdown.seconds >= 3600),
            // "1.2 GB" is as wide as a count in hours.
            Presentation::Download => self.stage.timer(self.loading.fraction.is_none()),
            _ => self.stage.timer(false),
        };
        // Beside a housing the microphone needs more room than its dot.
        if self.badge.to > 0.0 && self.stage.notch.is_some() && !expanded {
            w += match presentation {
                Presentation::Idle => 8.0,
                Presentation::Alert(_) => 0.0,
                _ => 20.0,
            };
        }
        let was_expanded = self.expanded_since.is_some();
        let (response, damping) = if self.hidden {
            (0.35, 1.0)
        } else if expanded {
            (0.42, 0.76)
        } else if was_expanded || self.height.value > self.stage.tall() {
            (0.38, 0.90)
        } else if hovered || self.is_hover_change(w, h) {
            (0.30, 0.80)
        } else {
            (0.45, 0.72)
        };
        if hovered {
            w += 4.0;
            h += 2.0;
        }
        if self.hidden {
            (w, h) = (0.0, 0.0);
        }
        if (w, h) != (self.width.target, self.height.target) {
            self.width.retarget(w, response, damping);
            self.height.retarget(h, response, damping);
        }

        let pressing = matches!(
            self.pressed,
            Some(
                Control::Previous
                    | Control::Toggle
                    | Control::Next
                    | Control::Pause
                    | Control::Cancel
                    | Control::Join
                    | Control::Focus
                    | Control::Timer
                    | Control::Shelf
                    | Control::Tile(_)
            )
        );
        // Without motion the circle stays put and only fades.
        let out = self.model.beside().is_some() || self.reduced_motion;
        self.split
            .retarget(if out { SPLIT } else { 0.0 }, 0.45, 0.72);
        if let Some(volume) = self.model.volume {
            self.level.retarget(f32::from(volume.percent), 0.2, 1.0);
        }
        self.press
            .retarget(if pressing { 0.88 } else { 1.0 }, 0.2, 0.8);
        let on_bar = expanded
            && (self.model.scrub.is_some()
                || self
                    .pointer
                    .is_some_and(|(x, y)| self.control_at(x, y) == Some(Control::Progress)));
        self.bar.retarget(if on_bar { 1.0 } else { 0.0 }, 0.25, 1.0);
        let moving = self.model.playing() && !self.reduced_motion;
        self.activity
            .retarget(if moving { 1.0 } else { 0.0 }, 0.35, 1.0);

        if self.reduced_motion {
            for spring in [
                &mut self.width,
                &mut self.height,
                &mut self.press,
                &mut self.bar,
                &mut self.activity,
                &mut self.level,
                &mut self.split,
            ] {
                self.stale |= spring.value != spring.target;
                spring.snap();
            }
        }

        if expanded && !was_expanded {
            self.expanded_since = Some(now);
            let width = self
                .painter
                .measure(&self.shown.title, &scene::title_style());
            self.title_overflow = (width - (scene::TITLE_RIGHT - scene::TITLE_LEFT)).max(0.0);
        } else if !expanded {
            self.expanded_since = None;
        }
    }

    fn fade(&mut self, now: Instant, media_visible: bool) {
        let presentation = self.model.presentation();
        let reduced = self.reduced_motion;
        let on_mic = self.hover() == Some(Control::Microphone);
        let aim = |tween: &mut Tween, on: bool, delay: u64| {
            let (to, delay, duration) = match (on, reduced) {
                (on, true) => (on, 0, 150),
                (true, false) => (true, delay, 260),
                (false, false) => (false, 0, 120),
            };
            tween.aim(if to { 1.0 } else { 0.0 }, now, delay, duration);
        };
        // An island that comes from nothing needs room for its two ends first.
        let delay = if self.width.value < 30.0 { 130 } else { 0 };
        aim(&mut self.media_alpha, media_visible, delay);
        aim(
            &mut self.card_alpha,
            presentation == Presentation::Expanded,
            60,
        );
        if let Presentation::Alert(alert) = presentation {
            // Different news fades in afresh; the same news just updates.
            if self.alert != Some(alert) {
                self.alert_alpha = Tween::new(0.0, now);
                self.done_since = now;
            }
            self.alert = Some(alert);
        }
        aim(
            &mut self.alert_alpha,
            matches!(presentation, Presentation::Alert(_)),
            60,
        );
        aim(
            &mut self.timer_alpha,
            presentation == Presentation::Timer,
            60,
        );
        aim(
            &mut self.timer_card_alpha,
            presentation == Presentation::TimerCard,
            60,
        );
        aim(&mut self.bubble_alpha, self.model.beside().is_some(), 60);
        aim(
            &mut self.download_alpha,
            presentation == Presentation::Download,
            60,
        );
        aim(
            &mut self.shelf_alpha,
            presentation == Presentation::Shelf,
            60,
        );
        aim(
            &mut self.shelf_card_alpha,
            presentation == Presentation::ShelfCard,
            60,
        );
        aim(
            &mut self.titles_alpha,
            presentation == Presentation::Titles && media_visible,
            60,
        );
        aim(
            &mut self.meeting_alpha,
            presentation == Presentation::Meeting,
            60,
        );
        aim(
            &mut self.meeting_card_alpha,
            presentation == Presentation::MeetingCard,
            60,
        );
        aim(
            &mut self.home_alpha,
            presentation == Presentation::HomeCard,
            60,
        );
        let Privacy { microphone, camera } = self.model.privacy;
        // The camera wins, as on iPhone.
        if camera {
            self.dot = Color::from_rgba8(0x30, 0xd1, 0x58, 255);
        } else if microphone {
            self.dot = Color::from_rgba8(0xff, 0x9f, 0x0a, 255);
        }
        aim(&mut self.dot_alpha, camera || microphone, 0);
        // A muted microphone stays in view. Otherwise it shows under the pointer,
        // to say what a click there does.
        // The home card has a button for it.
        let muted = self.model.microphone == Some(true);
        let at_home = presentation == Presentation::HomeCard;
        aim(
            &mut self.badge,
            self.model.can_mute() && (muted || on_mic) && !at_home,
            0,
        );
    }

    fn hover(&self) -> Option<Control> {
        self.pointer.and_then(|(x, y)| self.control_at(x, y))
    }

    fn card_size(&self, card: Presentation) -> (f32, f32) {
        match card {
            Presentation::TimerCard | Presentation::MeetingCard => self.stage.short_card(),
            Presentation::ShelfCard => self.stage.shelf_card(),
            Presentation::HomeCard => self.stage.home_card(),
            _ => self.stage.expanded(),
        }
    }

    fn pulse(&self, now: Instant) -> f32 {
        if self.reduced_motion {
            return 1.0;
        }
        let t = now.saturating_duration_since(self.done_since).as_secs_f32();
        0.7 + 0.3 * (t / PULSE * std::f32::consts::TAU).cos()
    }

    /// Where the alert on screen settles.
    fn alert_size(&mut self) -> (f32, f32) {
        let (mut width, height) = self.stage.alert();
        // Measured only while it is on screen, and not for every later frame.
        let shown = self.alert_alpha.value(self.stepped) > 0.0
            || matches!(self.model.presentation(), Presentation::Alert(_));
        if !shown {
            return (width, height);
        }
        let housing = self.stage.notch.is_some();
        let app = self
            .alert
            .and_then(|a| scene::about_app(a, &self.version, housing));
        let (name, ending) = match (self.alert, &self.model.output, &self.meeting) {
            _ if app.is_some() => app
                .as_ref()
                .map_or(("", ""), |(name, ending)| (name.as_str(), *ending)),
            // Room for "Connected", or for a battery.
            (Some(Alert::Output(_)), Some(output), _) => (output.name.as_str(), "Connected"),
            (Some(Alert::Meeting), _, Some(meeting)) => (meeting.title.as_str(), "in 10 min"),
            (Some(Alert::Download), ..) => {
                (self.loading.name.as_str(), self.loading.amount.as_str())
            }
            (Some(Alert::Downloaded), ..) => (self.arrived.name.as_str(), self.arrived.verb()),
            _ => ("", ""),
        };
        if !name.is_empty() {
            let bold = scene::alert_style(Color::WHITE);
            let text = self.painter.measure(name, &bold) + self.painter.measure(ending, &bold);
            width = self.stage.wide_alert(text + scene::NAMED).0;
        }
        if self.badge.to > 0.0 && self.stage.notch.is_none() {
            width += 10.0;
        }
        (width, height)
    }

    fn is_hover_change(&self, width: f32, height: f32) -> bool {
        (self.width.target - width).abs() <= 4.0 && (self.height.target - height).abs() <= 2.0
    }

    /// Takes on a new track, cross-fading from the old one.
    fn show(&mut self, media: &NowPlaying, now: Instant) {
        let same_art = self.shown.bytes == media.artwork;
        let changed = self.shown.id != media.track_id || self.shown.title != media.title;
        let art = if same_art {
            self.shown.art.clone()
        } else {
            media
                .artwork
                .as_deref()
                .and_then(Artwork::decode)
                .map(Arc::new)
        };
        let next = Shown {
            id: media.track_id.clone(),
            title: media.title.clone(),
            artist: media.artist.clone(),
            bytes: media.artwork.clone(),
            art,
        };
        let old = std::mem::replace(&mut self.shown, next);
        if changed {
            self.titles_width = self.painter.titles_width(&self.shown.track());
        }
        if changed || !same_art {
            if self.media_alpha.value(now) > 0.0 {
                self.previous = Some(old);
                self.swap = Tween::new(0.0, now);
                let duration = if self.reduced_motion { 150 } else { 250 };
                self.swap.aim(1.0, now, 0, duration);
            }
            if self.expanded_since.is_some() {
                self.expanded_since = Some(now);
                let width = self
                    .painter
                    .measure(&self.shown.title, &scene::title_style());
                self.title_overflow = (width - (scene::TITLE_RIGHT - scene::TITLE_LEFT)).max(0.0);
            }
        }
    }

    fn click(&mut self, control: Option<Control>, now: Instant) -> Option<Action> {
        match control? {
            Control::Pill => match self.model.presentation() {
                Presentation::Alert(Alert::Update) => {
                    return self.model.take_up_release().map(|_| Action::Update);
                }
                Presentation::Alert(Alert::UpdateFailed) => {
                    let page = self.model.take_up_release().map(|r| r.url.clone());
                    return page.map(Action::Open);
                }
                Presentation::Alert(Alert::Downloaded) => {
                    return self.model.open_downloaded().map(Action::file);
                }
                // The pill answers even when there has never been a session.
                _ => self.open(now),
            },
            Control::Join => return self.model.join_meeting().map(Action::Open),
            Control::Bubble => self.model.click_beside(now),
            Control::Pause => self.model.toggle_timer(now),
            Control::Cancel => self.model.cancel_timer(),
            Control::Microphone => return self.toggle_microphone(),
            Control::Focus => {
                self.model.start_focus(FOCUS, now);
                self.model.close();
            }
            Control::Timer => {
                self.model.start_timer(TIMER, now);
                self.model.close();
            }
            Control::Shelf => self.model.offer_shelf(now),
            Control::Tile(index) => {
                return match self.model.shelf.get(index)?.files.as_slice() {
                    [one] => Some(Action::file(one.clone())),
                    // Opening them all at once is rarely what is wanted.
                    several => several.first().cloned().map(Action::Reveal),
                };
            }
            Control::Remove(index) => self.model.forget(index),
            _ => {}
        }
        let media = self.model.media.as_ref()?;
        let command = match control? {
            Control::Previous if media.can_previous => Some(MediaCommand::Previous),
            Control::Next if media.can_next => Some(MediaCommand::Next),
            Control::Toggle => self.model.toggle(now_ms()),
            _ => None,
        };
        command.map(Action::Media)
    }

    fn open(&mut self, now: Instant) {
        self.model.click_pill(now);
    }

    fn control_at(&self, x: f32, y: f32) -> Option<Control> {
        let presentation = self.model.presentation();
        if !presentation.is_card() {
            if !self.hit_region().contains(x, y) {
                return None;
            }
            // The gap is split between the two shapes.
            let beside = self.model.beside().is_some();
            if beside && x >= self.bubble().x - scene::BUBBLE_GAP / 2.0 {
                return Some(Control::Bubble);
            }
            let pill = self.stage.shape((self.width.target, self.height.target));
            // With the microphone in use, muting it comes before the home card.
            let end = x >= pill.x + pill.width - scene::MIC_ZONE;
            let on_mic = end || presentation == Presentation::Idle;
            return Some(if on_mic && self.model.can_mute() {
                Control::Microphone
            } else {
                Control::Pill
            });
        }
        let card = self.stage.card();
        let (x, y) = (x - card.0, y - card.1);
        if presentation == Presentation::HomeCard {
            let near = |place: &Rect| {
                let (width, height) = (place.width + 8.0, place.height + 8.0);
                Rect::new(place.x - 4.0, place.y - 4.0, width, height).contains(x, y)
            };
            // The microphone is one of them.
            return scene::home_buttons(self.model.microphone.is_some())
                .find(|(_, place)| near(place))
                .map(|(control, _)| control);
        }
        let mic = scene::mic_on_card(presentation == Presentation::Expanded);
        if self.model.can_mute() && (x - mic.0).hypot(y - mic.1) <= 14.0 {
            return Some(Control::Microphone);
        }
        if presentation == Presentation::ShelfCard {
            let count = self.model.shelf.len();
            let near = |index: &usize| {
                let at = scene::remove_place(*index);
                (x - at.0).hypot(y - at.1) <= scene::REMOVE_RADIUS + 1.0
            };
            if let Some(index) = (0..count).find(near) {
                return Some(Control::Remove(index));
            }
            let on = |index: &usize| {
                let cell = scene::tile_place(*index);
                // Down to the name, which belongs to it.
                Rect::new(cell.x - 4.0, cell.y - 4.0, cell.width + 8.0, 72.0).contains(x, y)
            };
            return (0..count).find(on).map(Control::Tile);
        }
        if presentation == Presentation::MeetingCard {
            let (dx, dy) = ((x - scene::JOIN.0).abs(), (y - scene::JOIN.1).abs());
            let on = self.can_join() && dx <= scene::JOIN_SIZE.0 / 2.0 + 3.0 && dy <= 21.0;
            return on.then_some(Control::Join);
        }
        if presentation == Presentation::TimerCard {
            let on = |center: (f32, f32)| {
                (x - center.0).hypot(y - center.1) <= scene::BUTTON_RADIUS + 3.0
            };
            return if on(scene::PAUSE) {
                Some(Control::Pause)
            } else if on(scene::CANCEL) {
                Some(Control::Cancel)
            } else {
                None
            };
        }
        let near =
            |center: (f32, f32)| (x - center.0).abs() <= 30.0 && (y - center.1).abs() <= 22.0;
        if near(scene::PREVIOUS) {
            Some(Control::Previous)
        } else if near(scene::TOGGLE) {
            Some(Control::Toggle)
        } else if near(scene::NEXT) {
            Some(Control::Next)
        } else if (scene::PROGRESS_LEFT - 4.0..=scene::PROGRESS_RIGHT + 4.0).contains(&x)
            && (y - scene::PROGRESS_Y).abs() <= 10.0
            && self
                .model
                .media
                .as_ref()
                .is_some_and(|m| m.can_seek && m.duration_ms.is_some())
        {
            Some(Control::Progress)
        } else {
            None
        }
    }

    fn scrub_to(&mut self, x: f32) {
        if self.model.scrub.is_none() {
            return;
        }
        let Some(duration) = self.model.media.as_ref().and_then(|m| m.duration_ms) else {
            return;
        };
        let left = self.stage.card().0 + scene::PROGRESS_LEFT;
        let share = (x - left) / (scene::PROGRESS_RIGHT - scene::PROGRESS_LEFT);
        self.model.scrub = Some((f64::from(share.clamp(0.0, 1.0)) * duration as f64) as u64);
    }

    /// Seconds after expanding at which the title is back at rest.
    fn scroll_end(&self) -> f32 {
        3.0 * SCROLL_WAIT + 2.0 * self.title_overflow / SCROLL_SPEED
    }

    /// Scrolls to the end once, waits, and comes back.
    fn title_scroll(&self, now: Instant) -> f32 {
        let Some(since) = self.expanded_since else {
            return 0.0;
        };
        if self.reduced_motion {
            return 0.0;
        }
        let t = now.saturating_duration_since(since).as_secs_f32();
        let out = (t - SCROLL_WAIT) * SCROLL_SPEED;
        let back = (self.scroll_end() - SCROLL_WAIT - t) * SCROLL_SPEED;
        out.min(back).clamp(0.0, self.title_overflow)
    }
}

/// Decorative motion: two slow sines per bar, blended from the resting diamond.
fn bars(time: f32, activity: f32) -> [f32; 6] {
    let mut heights = capsule_draw::waveform::RESTING;
    for (i, height) in heights.iter_mut().enumerate() {
        let phase = i as f32 * 1.7;
        let swing = 0.62
            + 0.26 * (time * (7.1 + i as f32 * 0.6) + phase).sin()
            + 0.18 * (time * (4.3 - i as f32 * 0.3) + phase * 2.3).sin();
        let moving = (swing * (0.3 + 0.85 * *height)).clamp(0.18, 1.0);
        *height += (moving - *height) * activity;
    }
    heights
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::track;

    fn run(view: &mut IslandView, from: Instant, millis: u64) -> Instant {
        let mut pixels = vec![0; 420 * 240 * 4];
        let mut now = from;
        for _ in 0..millis / 16 {
            now += Duration::from_millis(16);
            let mut canvas = Canvas {
                width: 420,
                height: 240,
                scale: 1.0,
                pixels: &mut pixels,
            };
            view.draw(&mut canvas, now);
        }
        now
    }

    fn click(view: &mut IslandView, x: f32, y: f32, now: Instant) -> Option<Action> {
        view.pointer(PointerEvent::Down { x, y }, now);
        view.pointer(PointerEvent::Up { x, y }, now)
    }

    fn view(now: Instant) -> IslandView {
        IslandView::new(Settings::default(), false, now)
    }

    #[test]
    fn idle_and_paused_draw_nothing_further() {
        let now = Instant::now();
        let mut view = view(now);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        let mut paused = track("a");
        paused.playing = false;
        view.set_media(Some(paused), now);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    /// The middle of a button on the home card.
    fn home_button(view: &IslandView, wanted: Control) -> (f32, f32) {
        let card = view.stage.card();
        let (_, place) = scene::home_buttons(true)
            .find(|(control, _)| *control == wanted)
            .expect("a button");
        let (x, y) = (place.x + place.width / 2.0, place.y + place.height / 2.0);
        (card.0 + x, card.1 + y)
    }

    #[test]
    fn a_click_with_nothing_going_on_opens_the_home_card() {
        let now = Instant::now();
        let mut view = view(now);
        assert!(!view.at_home());
        click(&mut view, 210.0, 20.0, now);
        assert!(view.at_home());
        let now = run(&mut view, now, 5000);
        assert_eq!(view.height.value, 130.0);
        // Until the clock moves on there is nothing to draw.
        assert!(matches!(view.next_frame(now), NextFrame::At(_)));
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 2500);
        assert!(!view.at_home());
        assert_eq!(view.width.value, 58.0);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    #[test]
    fn the_home_cards_buttons_start_things() {
        let start = Instant::now();
        let press = |wanted| {
            let mut view = view(start);
            view.set_microphone(Some(false), start);
            click(&mut view, 210.0, 20.0, start);
            let now = run(&mut view, start, 1000);
            let (x, y) = home_button(&view, wanted);
            let action = click(&mut view, x, y, now);
            (view, action)
        };
        let (view, action) = press(Control::Focus);
        assert!(view.has_focus() && !view.at_home());
        assert_eq!((action, view.countdown.seconds), (None, 1500));
        let (view, action) = press(Control::Timer);
        assert!(view.has_timer() && !view.has_focus() && !view.at_home());
        assert_eq!((action, view.countdown.seconds), (None, 300));
        let (view, action) = press(Control::Shelf);
        assert_eq!(view.model.presentation(), Presentation::ShelfCard);
        assert_eq!(action, None);
        let (mut view, action) = press(Control::Microphone);
        assert_eq!(action, Some(Action::Mute(true)));
        assert!(view.at_home());
        // Without a microphone to mute, its button is not there.
        let (x, y) = home_button(&view, Control::Microphone);
        view.set_microphone(None, start);
        assert_ne!(view.control_at(x, y), Some(Control::Microphone));
    }

    fn hover_view(now: Instant) -> IslandView {
        let settings = Settings {
            open_on_hover: true,
            ..Settings::default()
        };
        IslandView::new(settings, false, now)
    }

    fn point(view: &mut IslandView, x: f32, y: f32, now: Instant) {
        view.pointer(PointerEvent::Moved { x, y }, now);
    }

    #[test]
    fn resting_on_the_pill_opens_its_card_if_asked_to() {
        let start = Instant::now();
        // Not unless it was turned on.
        let mut plain = view(start);
        point(&mut plain, 210.0, 20.0, start);
        run(&mut plain, start, 3000);
        assert_eq!(plain.model.presentation(), Presentation::Idle);

        let mut view = hover_view(start);
        point(&mut view, 210.0, 20.0, start);
        let now = run(&mut view, start, 200);
        assert!(!view.at_home());
        // Moving about on the pill does not start over.
        point(&mut view, 214.0, 22.0, now);
        let now = run(&mut view, now, 160);
        assert!(view.at_home());
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 2500);
        assert_eq!(view.model.presentation(), Presentation::Idle);
        assert_eq!(view.next_frame(now), NextFrame::Idle);

        // The song's card does the same.
        view.set_media(Some(track("a")), now);
        let now = run(&mut view, now, 5000);
        point(&mut view, 210.0, 20.0, now);
        run(&mut view, now, 500);
        assert_eq!(view.model.presentation(), Presentation::Expanded);
    }

    #[test]
    fn a_pill_that_settled_wakes_up_to_open() {
        let start = Instant::now();
        let mut view = hover_view(start);
        // With nothing to animate, only the wait is left to schedule a frame.
        view.reduced_motion = true;
        point(&mut view, 210.0, 20.0, start);
        let now = run(&mut view, start, 100);
        assert_eq!(view.next_frame(now), NextFrame::At(start + REST));
    }

    #[test]
    fn passing_over_the_pill_opens_nothing() {
        let start = Instant::now();
        let mut view = hover_view(start);
        point(&mut view, 210.0, 20.0, start);
        let now = run(&mut view, start, 150);
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.model.presentation(), Presentation::Idle);
        // Coming back waits from the beginning.
        point(&mut view, 210.0, 20.0, now);
        let now = run(&mut view, now, 200);
        assert_eq!(view.model.presentation(), Presentation::Idle);
        run(&mut view, now, 200);
        assert!(view.at_home());
    }

    #[test]
    fn resting_only_ever_opens_a_card() {
        let start = Instant::now();
        let rest = |prepare: &dyn Fn(&mut IslandView)| {
            let mut view = hover_view(start);
            prepare(&mut view);
            let now = run(&mut view, start, 100);
            let before = view.model.presentation();
            point(&mut view, 210.0, 20.0, now);
            run(&mut view, now, 1000);
            assert_eq!(view.model.presentation(), before);
            view
        };
        // A click would install this one.
        rest(&|view| {
            let release = Release {
                version: "9.0.0".into(),
                url: String::new(),
            };
            view.set_release(Some(release), start);
            view.remind(start);
        });
        rest(&|view| view.set_downloads(vec![download(45, Some(100))], start));
        // And this would mute.
        let view = rest(&|view| {
            let privacy = Privacy {
                microphone: true,
                camera: false,
            };
            view.set_privacy(privacy, start);
            view.set_microphone(Some(false), start);
        });
        assert_eq!(view.model.microphone, Some(false));
    }

    #[test]
    fn a_click_while_the_card_opens_by_itself_does_nothing_more() {
        let start = Instant::now();
        let mut view = hover_view(start);
        let files = vec!["/nowhere/a.pdf".into(), "/nowhere/b.pdf".into()];
        for file in files {
            let drop = FileDrag::Dropped {
                x: 210.0,
                y: 20.0,
                files: vec![file],
            };
            view.files(drop, start);
        }
        view.files(FileDrag::Left, start);
        let now = run(&mut view, start, 6000);
        assert_eq!(view.model.presentation(), Presentation::Shelf);
        // Where the first file will be once the card is open.
        let tile = scene::tile_place(0);
        let card = view.stage.card();
        let at = (card.0 + tile.x + 25.0, card.1 + tile.y + 20.0);
        point(&mut view, 210.0, 20.0, now);
        let now = run(&mut view, now, 330);
        assert_eq!(view.model.presentation(), Presentation::ShelfCard);
        assert_eq!(click(&mut view, at.0, at.1, now), None);
        let now = run(&mut view, now, 500);
        assert!(click(&mut view, at.0, at.1, now).is_some());

        // A click before that opens it at once, and only once.
        let mut view = hover_view(start);
        point(&mut view, 210.0, 20.0, start);
        click(&mut view, 210.0, 20.0, start);
        assert!(view.at_home());
        assert_eq!(view.open_at, None);
    }

    #[test]
    fn expands_toggles_and_seeks() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_media(Some(track("a")), now);
        let now = run(&mut view, now, 2000);
        assert!(matches!(view.next_frame(now), NextFrame::At(_)));
        click(&mut view, 210.0, 20.0, now);
        assert_eq!(view.next_frame(now), NextFrame::Now);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.height.value, 164.0);

        let card = Stage::default().shape(scene::EXPANDED);
        let (x, y) = (card.x + scene::TOGGLE.0, card.y + scene::TOGGLE.1);
        assert_eq!(
            click(&mut view, x, y, now),
            Some(Action::Media(MediaCommand::Toggle))
        );
        assert!(!view.model.playing());

        let y = card.y + scene::PROGRESS_Y;
        let start = card.x + scene::PROGRESS_LEFT;
        view.pointer(PointerEvent::Down { x: start, y }, now);
        let x = start + 100.0;
        view.pointer(PointerEvent::Moved { x, y }, now);
        assert_eq!(
            view.pointer(PointerEvent::Up { x, y }, now),
            Some(Action::Media(MediaCommand::Seek {
                position_ms: 123_000
            }))
        );
        assert_eq!(view.model.position(now_ms()), 123_000);
    }

    #[test]
    fn hit_region_shrinks_only_after_the_collapse_settles() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_media(Some(track("a")), now);
        click(&mut view, 210.0, 20.0, now);
        let now = run(&mut view, now, 2000);
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 500);
        assert!(view.hit_region().width > 126.0);
        run(&mut view, now, 2000);
        assert_eq!(view.hit_region().width, 126.0);
    }

    const NOTCH: Notch = Notch {
        width: 179.0,
        height: 32.0,
    };

    /// True when nothing but black or nothing at all is where the camera is.
    fn housing_is_clear(view: &mut IslandView, now: Instant) -> bool {
        let mut pixels = vec![0; 420 * 240 * 4];
        let mut canvas = Canvas {
            width: 420,
            height: 240,
            scale: 1.0,
            pixels: &mut pixels,
        };
        view.draw(&mut canvas, now);
        let left = ((WINDOW_WIDTH - NOTCH.width) / 2.0).ceil() as usize;
        let right = ((WINDOW_WIDTH + NOTCH.width) / 2.0) as usize;
        (0..NOTCH.height as usize).all(|y| {
            (left..right).all(|x| {
                let at = (y * 420 + x) * 4;
                pixels[at..at + 3] == [0, 0, 0]
            })
        })
    }

    #[test]
    fn the_dot_shows_beside_a_housing_even_when_idle() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_notch(Some(NOTCH), now);
        let privacy = |microphone| Privacy {
            microphone,
            camera: false,
        };
        view.set_privacy(privacy(true), now);
        let now = run(&mut view, now, 1500);
        // The dot's left edge is 8.5 in from the pill's end.
        assert!((view.width.value - NOTCH.width) / 2.0 > 8.5);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        view.set_privacy(privacy(false), now);
        run(&mut view, now, 1500);
        assert!(view.width.value < NOTCH.width);
    }

    #[test]
    fn alerts_and_the_dot_leave_the_housing_clear() {
        let mut now = Instant::now();
        let mut view = view(now);
        view.set_notch(Some(NOTCH), now);
        view.set_privacy(
            Privacy {
                microphone: true,
                camera: false,
            },
            now,
        );
        let volume = |percent| {
            Some(Volume {
                percent,
                muted: false,
            })
        };
        view.set_volume(volume(10), now);
        view.set_volume(volume(100), now);
        now = run(&mut view, now, 600);
        assert!(housing_is_clear(&mut view, now));
        let output = |kind| {
            Some(AudioOutput {
                name: "A very long name for a pair of headphones".into(),
                kind,
                wireless: true,
                battery: None,
            })
        };
        view.set_output(output(OutputKind::Other), now);
        view.set_output(output(OutputKind::Headphones), now);
        now = run(&mut view, now, 600);
        assert!(housing_is_clear(&mut view, now));
    }

    fn minutes(n: u64) -> Duration {
        Duration::from_secs(60 * n)
    }

    #[test]
    fn the_circle_opens_the_timer_and_the_pill_opens_music() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_media(Some(track("a")), now);
        view.start_timer(minutes(5), now);
        assert!(view.has_timer());
        let now = run(&mut view, now, 2000);
        let pill = Stage::default().shape(Stage::default().compact());
        let circle = view.bubble();
        assert_eq!(circle.x, pill.x + pill.width + scene::BUBBLE_GAP);
        let (x, y) = circle.center();
        let region = view.hit_region();
        assert!(region.contains(x, y) && region.contains(circle.x + 29.0, y));
        assert!(region.contains(pill.x + 1.0, y));

        click(&mut view, x, y, now);
        assert_eq!(view.model.presentation(), Presentation::TimerCard);
        view.pointer(PointerEvent::Moved { x: 210.0, y: 40.0 }, now);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.height.value, 72.0);
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 2000);
        click(&mut view, 210.0, 20.0, now);
        assert_eq!(view.model.presentation(), Presentation::Expanded);
    }

    #[test]
    fn the_card_pauses_and_cancels() {
        let now = Instant::now();
        let mut view = view(now);
        view.start_timer(minutes(5), now);
        click(&mut view, 210.0, 20.0, now);
        view.pointer(PointerEvent::Moved { x: 210.0, y: 40.0 }, now);
        let now = run(&mut view, now, 2000);
        let card = Stage::default().card();
        let at = |c: (f32, f32)| (card.0 + c.0, card.1 + c.1);
        let (x, y) = at(scene::PAUSE);
        click(&mut view, x, y, now);
        let now = run(&mut view, now, 1000);
        assert!(view.has_timer());
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        let (x, y) = at(scene::CANCEL);
        click(&mut view, x, y, now);
        assert!(!view.has_timer());
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    #[test]
    fn a_running_timer_redraws_on_the_second() {
        let start = Instant::now();
        let mut view = view(start);
        view.start_timer(minutes(5), start);
        let now = run(&mut view, start, 2500);
        let third = start + Duration::from_secs(3);
        assert_eq!(view.next_frame(now), NextFrame::At(third));
        view.set_media(Some(track("a")), now);
        click(&mut view, 210.0, 20.0, now);
        view.pointer(PointerEvent::Left, now);
        let hidden = Settings {
            show_island: false,
            ..Settings::default()
        };
        view.set_settings(hidden, now);
        let now = run(&mut view, now, 2000);
        let end = start + minutes(5);
        assert_eq!(view.next_frame(now), NextFrame::At(end));
    }

    #[test]
    fn timer_states_leave_the_housing_clear() {
        let mut now = Instant::now();
        let mut view = view(now);
        view.set_notch(Some(NOTCH), now);
        for length in [59, 90] {
            view.start_timer(minutes(length), now);
            now = run(&mut view, now, 2000);
            assert!(housing_is_clear(&mut view, now));
        }
        view.set_media(Some(track("a")), now);
        now = run(&mut view, now, 2000);
        assert!(housing_is_clear(&mut view, now));
        let (x, y) = view.bubble().center();
        click(&mut view, x, y, now);
        view.pointer(PointerEvent::Moved { x: 210.0, y: 60.0 }, now);
        now = run(&mut view, now, 2000);
        assert!(housing_is_clear(&mut view, now));
        view.start_timer(Duration::from_secs(1), now);
        view.pointer(PointerEvent::Left, now);
        now = run(&mut view, now, 2000);
        assert!(housing_is_clear(&mut view, now));
    }

    #[test]
    fn hiding_empties_the_hit_region_and_goes_idle() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_media(Some(track("a")), now);
        let hidden = Settings {
            show_island: false,
            ..Settings::default()
        };
        view.set_settings(hidden, now);
        assert_eq!(view.hit_region(), Rect::default());
        let now = run(&mut view, now, 2000);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    const T0: u64 = 1_800_000_000_000;

    fn meeting(minutes: u64, link: bool) -> Option<Meeting> {
        Some(Meeting {
            id: "standup".into(),
            title: "Design standup".into(),
            starts_at_ms: T0 + minutes * 60_000,
            ends_at_ms: T0 + (minutes + 30) * 60_000,
            day: 15,
            link: link.then(|| "https://meet.google.com/abc".into()),
        })
    }

    #[test]
    fn a_new_song_shows_its_title_for_a_moment() {
        let now = Instant::now();
        let mut view = view(now);
        // What was playing at the start is not news.
        view.set_media(Some(track("a")), now);
        let now = run(&mut view, now, 1000);
        assert_eq!(view.width.value, 118.0);
        view.set_media(Some(track("b")), now);
        let now = run(&mut view, now, 1500);
        assert!(view.width.value > 200.0 && view.width.value <= 300.0);
        // The same song again, such as after a seek, changes nothing.
        view.set_media(Some(track("b")), now);
        let now = run(&mut view, now, 3000);
        assert_eq!(view.width.value, 118.0);

        let mut quiet = track("c");
        quiet.playing = false;
        view.set_media(Some(quiet.clone()), now);
        let now = run(&mut view, now, 1000);
        assert_eq!(view.width.value, 118.0);
        quiet.playing = true;
        view.set_media(Some(quiet), now);
        let now = run(&mut view, now, 1000);
        assert!(view.width.value > 200.0);

        let settings = Settings {
            show_song_titles: false,
            ..Settings::default()
        };
        view.set_settings(settings, now);
        view.set_media(Some(track("d")), now);
        run(&mut view, now, 1000);
        assert_eq!(view.width.value, 118.0);
    }

    #[test]
    fn a_meeting_appears_counts_down_and_opens_its_call() {
        let start = Instant::now();
        let mut view = view(start);
        view.set_clock(start, T0);
        view.set_meeting(meeting(12, true), start);
        assert!(!view.can_join());
        let now = run(&mut view, start, 1000);
        assert_eq!(view.width.value, 58.0);
        // Never more than a minute ahead, in case the laptop sleeps.
        assert!(
            matches!(view.next_frame(now), NextFrame::At(t) if t <= now + Duration::from_secs(60))
        );
        // The laptop slept for two minutes, which `Instant` did not notice.
        view.set_clock(now, T0 + 121_000);
        let now = run(&mut view, now, 1000);
        assert!(view.can_join());
        assert_eq!(view.minutes, 10);
        assert_eq!(
            view.model.presentation(),
            Presentation::Alert(Alert::Meeting)
        );
        let now = run(&mut view, now, 7000);
        assert_eq!(view.model.presentation(), Presentation::Meeting);
        click(&mut view, 210.0, 20.0, now);
        view.pointer(PointerEvent::Moved { x: 210.0, y: 40.0 }, now);
        let now = run(&mut view, now, 1000);
        assert_eq!(view.height.value, 72.0);
        let card = Stage::default().card();
        let (x, y) = (card.0 + scene::JOIN.0, card.1 + scene::JOIN.1);
        assert_eq!(click(&mut view, card.0 + 60.0, y, now), None);
        assert_eq!(
            click(&mut view, x, y, now),
            Some(Action::Open("https://meet.google.com/abc".into()))
        );
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 2000);
        assert!(!view.can_join());
        assert_eq!(view.width.value, 58.0);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    #[test]
    fn a_meeting_waits_behind_music_and_leaves_by_itself() {
        let start = Instant::now();
        let mut view = view(start);
        view.set_clock(start, T0);
        view.set_media(Some(track("a")), start);
        view.set_meeting(meeting(5, false), start);
        assert_eq!(
            view.model.presentation(),
            Presentation::Alert(Alert::Meeting)
        );
        let now = run(&mut view, start, 7000);
        assert_eq!(view.model.presentation(), Presentation::Compact);
        // Its start is news again.
        view.set_clock(now, T0 + 300_000);
        let now = run(&mut view, now, 100);
        assert_eq!(
            view.model.presentation(),
            Presentation::Alert(Alert::Meeting)
        );
        assert_eq!(view.minutes, 0);
        view.set_media(None, now);
        let now = run(&mut view, now, 7000);
        assert_eq!(view.model.presentation(), Presentation::Meeting);
        view.set_clock(now, T0 + 601_000);
        let now = run(&mut view, now, 1000);
        assert_eq!(view.model.presentation(), Presentation::Idle);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    #[test]
    fn a_new_version_is_announced_once_and_installs_itself() {
        let now = Instant::now();
        let mut view = view(now);
        let release = Some(Release {
            version: "9.0.0".into(),
            url: "https://example.com/9".into(),
        });
        view.set_release(release.clone(), now);
        view.remind(now);
        assert!(view.take_reminded() && !view.take_reminded());
        let now = run(&mut view, now, 1000);
        assert_eq!(view.width.value, 190.0);
        let clicked = click(&mut view, 210.0, 20.0, now);
        assert_eq!(clicked, Some(Action::Update));

        // It counts among the downloads, whether those are shown or not.
        view.set_updating(Some(0.456), now);
        assert_eq!(view.model.presentation(), Presentation::Download);
        assert_eq!(view.loading.amount, "45%");
        view.set_downloads(vec![download(1, Some(2))], now);
        assert_eq!(view.loading.name, "2 downloads");
        view.set_downloads(Vec::new(), now);
        assert_eq!(view.loading.name, "LiveCapsule");

        view.update_failed(now);
        let failed = Presentation::Alert(Alert::UpdateFailed);
        assert_eq!(view.model.presentation(), failed);
        let page = Some(Action::Open("https://example.com/9".into()));
        assert_eq!(click(&mut view, 210.0, 20.0, now), page);
        assert_eq!(view.model.presentation(), Presentation::Idle);
        view.set_release(release, now);
        let now = run(&mut view, now, 8000);
        view.pointer(PointerEvent::Left, now);
        run(&mut view, now, 1000);
        assert_eq!(view.width.value, 58.0);
    }

    #[test]
    fn a_reminder_waits_until_it_can_be_seen() {
        let now = Instant::now();
        let mut view = view(now);
        let alert = Presentation::Alert(Alert::Update);
        view.set_release(
            Some(Release {
                version: "9.0.0".into(),
                url: String::new(),
            }),
            now,
        );
        view.set_covered(true, now);
        view.remind(now);
        let now = run(&mut view, now, 20_000);
        assert!(view.reminding() && !view.take_reminded());
        view.set_covered(false, now);
        assert!(view.take_reminded());
        assert_eq!(view.model.presentation(), alert);

        // Nor does it hide behind a card, or cut off another alert.
        let now = run(&mut view, now, 7000);
        view.open_shelf(now);
        view.remind(now);
        assert!(!view.take_reminded());
        view.clear_shelf(now);
        assert!(view.take_reminded());
        let now = run(&mut view, now, 7000);
        view.set_updated("8.0.0", now);
        view.remind(now);
        assert!(!view.take_reminded());
        run(&mut view, now, 3000);
        assert!(view.take_reminded());
        assert_eq!(view.model.presentation(), alert);
    }

    #[test]
    fn steps_aside_for_a_fullscreen_app() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_media(Some(track("a")), now);
        view.set_covered(true, now);
        assert_eq!(view.hit_region(), Rect::default());
        let now = run(&mut view, now, 2000);
        assert_eq!(view.width.value, 0.0);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        let settings = Settings {
            hide_in_fullscreen: false,
            ..Settings::default()
        };
        view.set_settings(settings, now);
        assert!(shown(&view));
        view.set_settings(Settings::default(), now);
        assert!(!shown(&view));
        view.set_covered(false, now);
        assert!(shown(&view));
    }

    #[test]
    fn a_timer_that_ends_shows_over_a_fullscreen_app() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_covered(true, now);
        view.start_timer(Duration::from_secs(60), now);
        let end = now + Duration::from_secs(60);
        let now = run(&mut view, now, 2000);
        assert!(!shown(&view));
        // It sleeps until then, and does not count down unseen.
        assert_eq!(view.next_frame(now), NextFrame::At(end));
        let now = run(&mut view, now, 59_000);
        assert!(shown(&view));
        run(&mut view, now, 8000);
        assert!(!shown(&view));
    }

    #[test]
    fn a_late_battery_reading_joins_the_alert_without_a_new_one() {
        let now = Instant::now();
        let mut view = view(now);
        let output = |name: &str, battery| {
            Some(AudioOutput {
                name: name.into(),
                kind: OutputKind::Headphones,
                wireless: true,
                battery,
            })
        };
        view.set_output(output("Speakers", None), now);
        view.set_output(output("AirPods Pro", None), now);
        let now = run(&mut view, now, 2000);
        view.set_output(output("AirPods Pro", Some(80)), now);
        // Long enough to read, though the alert was nearly over.
        let now = run(&mut view, now, 1000);
        let alert = Presentation::Alert(Alert::Output(OutputKind::Headphones));
        assert_eq!(view.model.presentation(), alert);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.model.presentation(), Presentation::Idle);
        view.set_output(output("AirPods Pro", Some(70)), now);
        assert_eq!(view.model.presentation(), Presentation::Idle);
    }

    #[test]
    fn new_activities_leave_the_housing_clear() {
        let mut now = Instant::now();
        let mut view = view(now);
        view.set_clock(now, T0);
        view.set_notch(Some(NOTCH), now);
        view.set_media(Some(track("a")), now);
        view.set_media(Some(track("b")), now);
        now = run(&mut view, now, 1500);
        assert_eq!(view.model.presentation(), Presentation::Titles);
        assert!(housing_is_clear(&mut view, now));
        view.set_media(None, now);
        view.set_meeting(meeting(9, true), now);
        now = run(&mut view, now, 1500);
        assert_eq!(
            view.model.presentation(),
            Presentation::Alert(Alert::Meeting)
        );
        assert!(housing_is_clear(&mut view, now));
        now = run(&mut view, now, 7000);
        assert_eq!(view.model.presentation(), Presentation::Meeting);
        assert!(housing_is_clear(&mut view, now));
        click(&mut view, 210.0, 20.0, now);
        view.pointer(PointerEvent::Moved { x: 210.0, y: 60.0 }, now);
        now = run(&mut view, now, 1500);
        assert_eq!(view.model.presentation(), Presentation::MeetingCard);
        assert!(housing_is_clear(&mut view, now));
    }

    fn quiet_view(now: Instant) -> IslandView {
        let settings = Settings {
            hide_when_idle: true,
            ..Settings::default()
        };
        IslandView::new(settings, false, now)
    }

    fn shown(view: &IslandView) -> bool {
        view.hit_region() != Rect::default()
    }

    #[test]
    fn hiding_when_idle_is_off_unless_asked_for() {
        let now = Instant::now();
        let mut view = view(now);
        let now = run(&mut view, now, 1000);
        assert!(shown(&view));
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    #[test]
    fn hides_when_idle_and_returns_for_music() {
        let mut view = quiet_view(Instant::now());
        let now = run(&mut view, Instant::now(), 1000);
        assert!(!shown(&view));
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        view.set_media(Some(track("a")), now);
        assert!(shown(&view));
        let now = run(&mut view, now, 1000);
        // Between two tracks it stays; after the last one it goes.
        view.set_media(None, now);
        let now = run(&mut view, now, 300);
        assert!(shown(&view));
        let now = run(&mut view, now, 2000);
        assert!(!shown(&view));
        assert_eq!((view.width.value, view.height.value), (0.0, 0.0));
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    #[test]
    fn paused_music_can_be_resumed_before_it_hides() {
        let start = Instant::now();
        let mut view = quiet_view(start);
        let mut paused = track("a");
        paused.playing = false;
        view.set_media(Some(paused.clone()), start);
        let now = run(&mut view, start, 5000);
        // Players repeat themselves, which must not start the wait over.
        view.set_media(Some(paused.clone()), now);
        assert!(shown(&view));
        assert_eq!(view.next_frame(now), NextFrame::At(start + model::PAUSED));
        // Pointing at it does.
        view.pointer(PointerEvent::Moved { x: 210.0, y: 20.0 }, now);
        let now = run(&mut view, now, 12_000);
        assert!(shown(&view));
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 12_000);
        assert!(!shown(&view));
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        paused.playing = true;
        view.set_media(Some(paused), now);
        assert!(shown(&view));
    }

    #[test]
    fn every_activity_shows_an_island_that_hides_when_idle() {
        let mut view = quiet_view(Instant::now());
        let mut now = run(&mut view, Instant::now(), 100);
        for percent in [40, 50] {
            let muted = false;
            view.set_volume(Some(Volume { percent, muted }), now);
        }
        assert!(shown(&view));
        now = run(&mut view, now, 3000);
        assert!(!shown(&view));

        let microphone = true;
        let camera = false;
        view.set_privacy(Privacy { microphone, camera }, now);
        now = run(&mut view, now, 60_000);
        assert!(shown(&view));
        view.set_privacy(Privacy::default(), now);
        assert!(!shown(&view));

        view.start_timer(Duration::from_secs(20), now);
        now = run(&mut view, now, 19_000);
        assert!(shown(&view));
        now = run(&mut view, now, 10_000);
        assert!(!shown(&view));
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    fn drop_file(view: &mut IslandView, files: &[&str], now: Instant) {
        let files = files.iter().map(Into::into).collect();
        let (x, y) = (210.0, 20.0);
        view.files(FileDrag::Over { x, y }, now);
        view.files(FileDrag::Dropped { x, y, files }, now);
    }

    /// The middle of a place on the shelf.
    fn tile(index: usize) -> (f32, f32) {
        let card = Stage::default().card();
        let (x, y) = scene::tile_place(index).center();
        (card.0 + x, card.1 + y)
    }

    #[test]
    fn files_wait_on_the_shelf_until_another_app_takes_them() {
        let now = Instant::now();
        let mut view = view(now);
        view.files(FileDrag::Over { x: 210.0, y: 20.0 }, now);
        assert_eq!(view.model.presentation(), Presentation::ShelfCard);
        drop_file(&mut view, &["/a/Report.pdf"], now);
        drop_file(&mut view, &["/a/1.png", "/a/2.png"], now);
        // Dropped again, it only moves.
        drop_file(&mut view, &["/a/Report.pdf"], now);
        assert_eq!(view.model.shelf.len(), 2);
        let now = run(&mut view, now, 4000);
        assert_eq!(view.model.presentation(), Presentation::Shelf);
        assert_eq!(view.next_frame(now), NextFrame::Idle);

        click(&mut view, 210.0, 20.0, now);
        let now = run(&mut view, now, 1000);
        assert_eq!(view.height.value, 92.0);
        let (x, y) = tile(0);
        assert_eq!(
            click(&mut view, x, y, now),
            Some(Action::Reveal("/a/1.png".into()))
        );
        let (x, y) = tile(1);
        assert_eq!(
            click(&mut view, x, y, now),
            Some(Action::OpenFile("/a/Report.pdf".into()))
        );

        // A press only becomes a drag once it travels.
        view.pointer(PointerEvent::Down { x, y }, now);
        view.pointer(PointerEvent::Moved { x: x + 2.0, y }, now);
        assert_eq!(view.take_drag(now), None);
        view.pointer(PointerEvent::Moved { x: x + 9.0, y }, now);
        assert_eq!(view.take_drag(now), Some(vec!["/a/Report.pdf".into()]));
        assert_eq!(view.take_drag(now), None);
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.model.presentation(), Presentation::ShelfCard);
        view.files(FileDrag::Ended { taken: false }, now);
        assert_eq!(view.model.shelf.len(), 2);

        view.pointer(PointerEvent::Down { x, y }, now);
        view.pointer(PointerEvent::Moved { x: x + 9.0, y }, now);
        assert!(view.take_drag(now).is_some());
        view.files(FileDrag::Ended { taken: true }, now);
        assert_eq!(view.model.shelf.len(), 1);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.model.presentation(), Presentation::Shelf);
        view.clear_shelf(now);
        assert!(!view.has_files());
        run(&mut view, now, 2000);
        assert_eq!(view.model.presentation(), Presentation::Idle);
    }

    #[test]
    fn a_stack_can_be_taken_off_and_a_full_shelf_says_so() {
        let now = Instant::now();
        let mut view = view(now);
        for name in ["/1", "/2", "/3", "/4", "/5"] {
            drop_file(&mut view, &[name], now);
        }
        assert_eq!(view.model.presentation(), Presentation::ShelfCard);
        drop_file(&mut view, &["/6"], now);
        assert_eq!(
            view.model.presentation(),
            Presentation::Alert(Alert::ShelfFull)
        );
        let now = run(&mut view, now, 4000);
        click(&mut view, 210.0, 20.0, now);
        let card = Stage::default().card();
        let (x, y) = scene::remove_place(4);
        assert_eq!(click(&mut view, card.0 + x, card.1 + y, now), None);
        assert_eq!(view.model.shelf.len(), 4);
        // The menu opens it without a pointer nearby, and it closes again.
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 2000);
        view.open_shelf(now);
        let now = run(&mut view, now, 5000);
        assert_eq!(view.model.presentation(), Presentation::ShelfCard);
        run(&mut view, now, 16_000);
        assert_eq!(view.model.presentation(), Presentation::Shelf);
    }

    fn download(received: u64, total: Option<u64>) -> Download {
        Download {
            id: "a".into(),
            name: "setup.exe".into(),
            received,
            total,
        }
    }

    #[test]
    fn news_is_drawn_once_even_if_nothing_moves() {
        let now = Instant::now();
        let mut view = view(now);
        let volume = |muted| Some(Volume { percent: 40, muted });
        view.set_volume(volume(false), now);
        view.set_volume(
            Some(Volume {
                percent: 50,
                muted: false,
            }),
            now,
        );
        view.set_volume(volume(false), now);
        let now = run(&mut view, now, 1000);
        assert_eq!(view.alert, Some(Alert::Volume));
        assert_ne!(view.next_frame(now), NextFrame::Now);
        view.set_volume(volume(true), now);
        assert_eq!(view.next_frame(now), NextFrame::Now);
        let now = run(&mut view, now, 16);
        assert_ne!(view.next_frame(now), NextFrame::Now);

        // What cannot be seen is not drawn.
        view.set_covered(true, now);
        view.set_downloads(vec![download(45, Some(100))], now);
        let now = run(&mut view, now, 3000);
        view.set_downloads(vec![download(46, Some(100))], now);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    type Step<'a> = (&'a str, Box<dyn Fn(&mut IslandView, Instant) + 'a>);

    /// Everything the island can be told, one after the other, in an order that
    /// also changes what is already on show.
    fn everything<'a>(card: (f32, f32)) -> Vec<Step<'a>> {
        fn step<'a>(name: &'a str, change: impl Fn(&mut IslandView, Instant) + 'a) -> Step<'a> {
            (name, Box::new(change))
        }
        let paused = |title: &str, position_ms| {
            let mut track = track("a");
            track.playing = false;
            track.title = title.into();
            track.position_ms = position_ms;
            Some(track)
        };
        let output = |battery| {
            Some(AudioOutput {
                name: "AirPods Pro".into(),
                kind: OutputKind::Headphones,
                wireless: true,
                battery,
            })
        };
        let power = |percent, charging| {
            Some(PowerState {
                percent,
                plugged_in: charging,
                charging,
            })
        };
        let volume = |percent, muted| Some(Volume { percent, muted });
        let sees = |microphone, camera| Privacy { microphone, camera };
        let learning = |shade, hint| {
            Some(Enrolling {
                center: false,
                directions: [false; 8],
                toward: None,
                hint,
                preview: Some(Arc::new(Preview {
                    side: 8,
                    rgb: vec![shade; 8 * 8 * 3],
                })),
            })
        };
        let bar = (card.0 + scene::PROGRESS_LEFT, card.1 + scene::PROGRESS_Y);
        let open = |view: &mut IslandView, now| {
            click(view, 210.0, 20.0, now);
        };
        let away = |view: &mut IslandView, now| {
            view.pointer(PointerEvent::Left, now);
        };
        vec![
            step("a dot", move |v, now| v.set_privacy(sees(true, false), now)),
            step("another dot", move |v, now| {
                v.set_privacy(sees(false, true), now)
            }),
            step("no dot", move |v, now| {
                v.set_privacy(sees(false, false), now)
            }),
            step("volume", move |v, now| v.set_volume(volume(40, false), now)),
            step("volume up", move |v, now| {
                v.set_volume(volume(50, false), now)
            }),
            step("volume off", move |v, now| {
                v.set_volume(volume(50, true), now)
            }),
            step("speakers", move |v, now| v.set_output(output(None), now)),
            step("headphones", move |v, now| {
                v.set_output(None, now);
                v.set_output(output(None), now);
            }),
            step("their battery", move |v, now| {
                v.set_output(output(Some(80)), now)
            }),
            step("power", move |v, now| v.set_power(power(50, false), now)),
            step("charging", move |v, now| v.set_power(power(50, true), now)),
            step("more power", move |v, now| {
                v.set_power(power(51, true), now)
            }),
            step("the home card", open),
            step("a new minute", |v, _| {
                v.set_today(Today {
                    time: "9:42".into(),
                    half: "AM".into(),
                    date: "Monday, December 7".into(),
                });
            }),
            step("less power", move |v, now| {
                v.set_power(power(19, false), now)
            }),
            step("a button to mute", |v, now| {
                v.set_microphone(Some(false), now)
            }),
            step("muted from there", |v, now| {
                v.set_microphone(Some(true), now)
            }),
            step("no button to mute", |v, now| v.set_microphone(None, now)),
            step("no home card", away),
            step("a paused song", move |v, now| {
                v.set_media(paused("One", 1000), now)
            }),
            step("its card", open),
            step("a new title", move |v, now| {
                v.set_media(paused("Two", 1000), now)
            }),
            step("a new place", move |v, now| {
                v.set_media(paused("Two", 90_000), now)
            }),
            step("the bar", move |v, now| {
                v.pointer(
                    PointerEvent::Moved {
                        x: bar.0 + 20.0,
                        y: bar.1,
                    },
                    now,
                );
            }),
            step("a press on it", move |v, now| {
                v.pointer(
                    PointerEvent::Down {
                        x: bar.0 + 20.0,
                        y: bar.1,
                    },
                    now,
                );
            }),
            step("a drag along it", move |v, now| {
                v.pointer(
                    PointerEvent::Moved {
                        x: bar.0 + 90.0,
                        y: bar.1,
                    },
                    now,
                );
            }),
            step("its end", move |v, now| {
                v.pointer(
                    PointerEvent::Up {
                        x: bar.0 + 90.0,
                        y: bar.1,
                    },
                    now,
                );
            }),
            step("a mute", |v, now| v.set_microphone(Some(false), now)),
            step("muted", |v, now| v.set_microphone(Some(true), now)),
            step("unmuted", |v, now| v.set_microphone(Some(false), now)),
            step("no mute", |v, now| v.set_microphone(None, now)),
            step("no pointer", away),
            step("no song", |v, now| v.set_media(None, now)),
            step("a download", |v, now| {
                v.set_downloads(vec![download(45, Some(100))], now)
            }),
            step("more of it", |v, now| {
                v.set_downloads(vec![download(46, Some(100))], now)
            }),
            step("an unknown size", |v, now| {
                v.set_downloads(vec![download(5_000_000, None)], now)
            }),
            step("more of that", |v, now| {
                v.set_downloads(vec![download(5_900_000, None)], now)
            }),
            step("no download", |v, now| v.set_downloads(Vec::new(), now)),
            step("an update", |v, now| v.set_updating(Some(0.2), now)),
            step("more of an update", |v, now| v.set_updating(Some(0.3), now)),
            step("no update", |v, now| v.set_updating(None, now)),
            step("a meeting", |v, now| v.set_meeting(meeting(5, true), now)),
            step("its new time", |v, now| {
                v.set_meeting(meeting(7, true), now)
            }),
            step("its card", open),
            step("a new name", |v, now| {
                let mut renamed = meeting(7, true);
                if let Some(meeting) = &mut renamed {
                    meeting.title = "Lunch".into();
                }
                v.set_meeting(renamed, now);
            }),
            step("no link", |v, now| v.set_meeting(meeting(7, false), now)),
            step("no pointer", away),
            step("no meeting", |v, now| v.set_meeting(None, now)),
            step("a timer", |v, now| {
                v.start_timer(Duration::from_secs(600), now)
            }),
            step("a longer one", |v, now| {
                v.start_timer(Duration::from_secs(900), now)
            }),
            step("its card", open),
            step("its pause", move |v, now| {
                let at = scene::PAUSE;
                click(v, card.0 + at.0, card.1 + at.1, now);
            }),
            step("no pointer", away),
            step("focus", |v, now| {
                v.start_focus(Duration::from_secs(600), Duration::from_secs(600), 4, now)
            }),
            step("its break", |v, now| v.skip_phase(now)),
            step("no timer", |v, now| v.cancel_timer(now)),
            step("files", |v, now| {
                let (x, y) = (210.0, 20.0);
                v.files(FileDrag::Over { x, y }, now);
                let files = vec!["/nowhere/a.txt".into()];
                v.files(FileDrag::Dropped { x, y, files }, now);
            }),
            step("more files", |v, now| {
                let (x, y) = (210.0, 20.0);
                v.files(FileDrag::Over { x, y }, now);
                let files = vec!["/nowhere/b.png".into()];
                v.files(FileDrag::Dropped { x, y, files }, now);
            }),
            step("no files", |v, now| v.clear_shelf(now)),
            step("a face to learn", move |v, now| {
                v.set_enrolling(learning(10, FaceHint::NoFace), now);
            }),
            step("the next picture", move |v, now| {
                v.set_enrolling(learning(200, FaceHint::NoFace), now);
            }),
            step("another hint", move |v, now| {
                v.set_enrolling(learning(200, FaceHint::MoreLight), now);
            }),
            step("no face to learn", |v, now| v.set_enrolling(None, now)),
            step("a small scan", |v, now| {
                v.set_face(FaceScan::Scanning, FaceStyle::Minimal, now);
            }),
            step("that fails", |v, now| {
                v.set_face(FaceScan::Failed, FaceStyle::Minimal, now);
            }),
            step("a large scan", |v, now| {
                v.set_face(FaceScan::Scanning, FaceStyle::Full, now);
            }),
            step("that works", |v, now| {
                v.set_face(FaceScan::Unlocked, FaceStyle::Full, now);
            }),
            step("a wrong place", |v, now| {
                v.set_face(FaceScan::Away, FaceStyle::Minimal, now);
            }),
            step("no scan", |v, now| {
                v.set_face(FaceScan::Hidden, FaceStyle::Minimal, now);
            }),
        ]
    }

    #[test]
    fn whatever_changes_is_drawn() {
        fn picture(view: &mut IslandView, now: Instant) -> Vec<u8> {
            let mut pixels = vec![0; 420 * 240 * 4];
            let mut canvas = Canvas {
                width: 420,
                height: 240,
                scale: 1.0,
                pixels: &mut pixels,
            };
            view.draw(&mut canvas, now);
            pixels
        }
        let mut lost = Vec::new();
        for (notch, reduced) in [(None, false), (Some(NOTCH), false), (None, true)] {
            let start = Instant::now();
            let mut view = IslandView::new(Settings::default(), reduced, start);
            view.set_notch(notch, start);
            view.set_clock(start, T0);
            let mut now = run(&mut view, start, 100);
            let card = view.stage.card();
            for (name, change) in everything((card.0, card.1)) {
                let before = picture(&mut view, now);
                change(&mut view, now);
                let asks = view.next_frame(now) == NextFrame::Now;
                if !asks && picture(&mut view, now) != before {
                    lost.push((name, notch.is_some(), reduced));
                }
                // As the window would, until nothing moves.
                for _ in 0..120 {
                    if view.next_frame(now) != NextFrame::Now {
                        break;
                    }
                    now = run(&mut view, now, 16);
                }
            }
        }
        assert!(lost.is_empty(), "not drawn: {lost:#?}");
    }

    #[test]
    fn a_download_counts_up_and_offers_the_file() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_downloads(vec![download(45, Some(100))], now);
        assert_eq!(view.model.presentation(), Presentation::Download);
        assert_eq!(view.loading.amount, "45%");
        let known = download(45, Some(100));
        view.set_downloads(vec![known, download(5_000_000, None)], now);
        assert_eq!(view.loading.fraction, None);
        assert_eq!(view.loading.amount, "5.0 MB");
        let now = run(&mut view, now, 2000);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        // Nothing moves when only the number changes, but it has to be drawn.
        view.set_downloads(vec![download(5_500_000, None)], now);
        assert_eq!(view.next_frame(now), NextFrame::Now);
        let now = run(&mut view, now, 100);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        click(&mut view, 210.0, 20.0, now);
        assert_eq!(
            view.model.presentation(),
            Presentation::Alert(Alert::Download)
        );
        view.set_downloads(Vec::new(), now);
        assert_eq!(view.model.presentation(), Presentation::Idle);

        let file = |name: &str| Downloaded {
            name: name.into(),
            path: format!("/d/{name}").into(),
        };
        // A program is shown in its folder, never started.
        view.set_downloaded(file("setup.exe"), now);
        assert_eq!(view.arrived.verb(), "Show");
        assert_eq!(
            click(&mut view, 210.0, 20.0, now),
            Some(Action::Reveal("/d/setup.exe".into()))
        );
        view.set_downloaded(file("paper.pdf"), now);
        assert_eq!(view.arrived.verb(), "Open");
        assert_eq!(
            click(&mut view, 210.0, 20.0, now),
            Some(Action::OpenFile("/d/paper.pdf".into()))
        );
        assert_eq!(view.model.presentation(), Presentation::Idle);
    }

    #[test]
    fn the_microphone_is_muted_at_the_pills_end_while_it_is_in_use() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_media(Some(track("a")), now);
        view.set_microphone(Some(false), now);
        // Its first reading is not news.
        assert_eq!(view.model.presentation(), Presentation::Compact);
        let now = run(&mut view, now, 1000);
        let (x, y) = (262.0, 20.0);
        view.pointer(PointerEvent::Moved { x, y }, now);
        assert_eq!(view.hover(), Some(Control::Pill));
        let privacy = |microphone| Privacy {
            microphone,
            camera: false,
        };
        view.set_privacy(privacy(true), now);
        assert_eq!(click(&mut view, x, y, now), Some(Action::Mute(true)));
        assert_eq!(view.badge.to, 1.0);
        // Nothing changes until the system says so.
        assert_eq!(view.model.presentation(), Presentation::Compact);
        view.set_microphone(Some(true), now);
        assert_eq!(
            view.model.presentation(),
            Presentation::Alert(Alert::Microphone)
        );
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 3000);
        assert_eq!(view.badge.to, 1.0);
        assert_eq!(click(&mut view, x, y, now), Some(Action::Mute(false)));
        // Everywhere else the pill opens the music, with the microphone on its card.
        click(&mut view, 180.0, y, now);
        let card = Stage::default().card();
        let mic = scene::mic_on_card(true);
        assert_eq!(
            click(&mut view, card.0 + mic.0, card.1 + mic.1, now),
            Some(Action::Mute(false))
        );
        view.set_privacy(privacy(false), now);
        assert_eq!(view.badge.to, 0.0);
    }

    #[test]
    fn a_microphone_that_cannot_be_muted_leaves_the_pill_alone() {
        let now = Instant::now();
        let mut view = view(now);
        let privacy = Privacy {
            microphone: true,
            camera: false,
        };
        view.set_privacy(privacy, now);
        view.set_microphone(None, now);
        assert_eq!(view.toggle_microphone(), None);
        assert_eq!(click(&mut view, 230.0, 20.0, now), None);
        assert_eq!(view.model.presentation(), Presentation::HomeCard);
    }

    #[test]
    fn focus_goes_on_by_itself_until_the_last_round() {
        let now = Instant::now();
        let mut view = view(now);
        let second = Duration::from_secs(1);
        view.start_focus(second * 60, second * 30, 2, now);
        assert!(view.has_focus());
        let alert =
            |view: &IslandView, alert| view.model.presentation() == Presentation::Alert(alert);
        let now = now + second * 61;
        view.step(now);
        assert!(alert(&view, Alert::Break));
        let now = now + second * 31;
        view.step(now);
        assert!(alert(&view, Alert::Focus));
        view.skip_phase(now);
        assert!(!view.has_timer() && !view.has_focus());

        view.start_focus(second * 60, second * 30, 2, now);
        view.skip_phase(now);
        view.sync(now);
        assert_eq!(view.countdown.phase, model::Phase::Break(1));
        view.skip_phase(now);
        assert_eq!(view.countdown.phase, model::Phase::Focus(2));
        view.set_covered(true, now);
        let now = now + second * 61;
        view.step(now);
        view.sync(now);
        assert!(!view.hidden, "someone asked to be told");
        assert_eq!(
            view.model.presentation(),
            Presentation::Alert(Alert::FocusDone)
        );
        assert!(!view.has_timer());
    }

    #[test]
    fn the_second_activity_gets_the_circle() {
        let now = Instant::now();
        let mut view = view(now);
        drop_file(&mut view, &["/a"], now);
        view.set_downloads(vec![download(1, None)], now);
        let now = run(&mut view, now, 3000);
        assert_eq!(view.model.presentation(), Presentation::Download);
        assert_eq!(view.model.beside(), Some(Activity::Shelf));
        view.start_timer(minutes(5), now);
        assert_eq!(view.model.presentation(), Presentation::Timer);
        assert_eq!(view.model.beside(), Some(Activity::Download));
        view.set_media(Some(track("a")), now);
        assert_eq!(view.model.beside(), Some(Activity::Timer));
        view.cancel_timer(now);
        view.set_downloads(Vec::new(), now);
        let now = run(&mut view, now, 2000);
        let (x, y) = view.bubble().center();
        click(&mut view, x, y, now);
        assert_eq!(view.model.presentation(), Presentation::ShelfCard);
    }

    fn over_the_pill(view: &mut IslandView, now: Instant) -> Option<Action> {
        view.pointer(PointerEvent::Moved { x: 210.0, y: 16.0 }, now)
    }

    fn scan(view: &mut IslandView, scan: FaceScan, now: Instant) {
        view.set_face(scan, FaceStyle::Full, now);
    }

    fn learning() -> Enrolling {
        Enrolling {
            center: false,
            directions: [false; 8],
            toward: None,
            hint: FaceHint::LookStraight,
            preview: None,
        }
    }

    #[test]
    fn the_face_unlock_takes_the_island_and_gives_it_back() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_media(Some(track("a")), now);
        view.start_timer(minutes(5), now);
        let now = run(&mut view, now, 2000);
        scan(&mut view, FaceScan::Waiting, now);
        let now = run(&mut view, now, 1000);
        assert_eq!(view.hit_region().width, 88.0);
        // Nothing of the music is there to click.
        assert_eq!(over_the_pill(&mut view, now), Some(Action::ScanFace));
        view.pointer(PointerEvent::Left, now);
        scan(&mut view, FaceScan::Scanning, now);
        let now = run(&mut view, now, 1500);
        assert_eq!(view.hit_region().width, 168.0);
        assert_eq!(click(&mut view, 210.0, 137.0, now), None);
        view.pointer(PointerEvent::Left, now);
        // Music goes on behind it.
        view.set_media(Some(track("a")), now);
        assert!(view.model.playing());
        scan(&mut view, FaceScan::Hidden, now);
        let now = run(&mut view, now, 1500);
        let pill = Stage::default().shape(Stage::default().compact());
        assert_eq!(
            view.hit_region().width,
            pill.width + 8.0 + scene::BUBBLE + 6.0
        );
        assert!(view.has_timer() && view.media_alpha.value(now) == 1.0);
    }

    #[test]
    fn a_success_plays_out_before_the_island_is_given_back() {
        let now = Instant::now();
        let mut view = view(now);
        scan(&mut view, FaceScan::Scanning, now);
        let now = run(&mut view, now, 1500);
        scan(&mut view, FaceScan::Unlocked, now);
        scan(&mut view, FaceScan::Hidden, now);
        let now = run(&mut view, now, 1600);
        assert_eq!(view.hit_region().width, 168.0);
        run(&mut view, now, 1500);
        assert_eq!(view.hit_region().width, 66.0);
    }

    #[test]
    fn a_scan_asked_for_during_a_success_follows_it() {
        let now = Instant::now();
        let mut view = view(now);
        scan(&mut view, FaceScan::Unlocked, now);
        let now = run(&mut view, now, 500);
        scan(&mut view, FaceScan::Scanning, now);
        let now = run(&mut view, now, 3000);
        assert_eq!(view.hit_region().width, 168.0);
        assert_eq!(view.next_frame(now), NextFrame::Now);
    }

    #[test]
    fn an_alert_waits_behind_the_face_unlock() {
        let now = Instant::now();
        let mut view = view(now);
        scan(&mut view, FaceScan::Waiting, now);
        view.set_updated("1.3.0", now);
        let now = run(&mut view, now, 8000);
        scan(&mut view, FaceScan::Hidden, now);
        let now = run(&mut view, now, 1000);
        assert_eq!(
            view.model.presentation(),
            Presentation::Alert(Alert::Updated)
        );
        run(&mut view, now, 3000);
        assert_eq!(view.model.presentation(), Presentation::Idle);
    }

    #[test]
    fn pointing_asks_for_one_scan() {
        let now = Instant::now();
        let mut view = view(now);
        scan(&mut view, FaceScan::Waiting, now);
        let now = run(&mut view, now, 1000);
        assert_eq!(over_the_pill(&mut view, now), Some(Action::ScanFace));
        assert_eq!(over_the_pill(&mut view, now), None);
        view.pointer(PointerEvent::Left, now);
        assert_eq!(over_the_pill(&mut view, now), Some(Action::ScanFace));
        view.pointer(PointerEvent::Left, now);
        scan(&mut view, FaceScan::Scanning, now);
        assert_eq!(over_the_pill(&mut view, now), None);
        view.pointer(PointerEvent::Left, now);
        // A failure closes by itself, and can be tried again.
        scan(&mut view, FaceScan::Failed, now);
        let now = run(&mut view, now, 6000);
        assert_eq!(view.hit_region().width, 88.0);
        assert_eq!(over_the_pill(&mut view, now), Some(Action::ScanFace));
    }

    #[test]
    fn the_face_unlock_rests_when_nothing_moves() {
        let now = Instant::now();
        let mut view = view(now);
        scan(&mut view, FaceScan::Waiting, now);
        let now = run(&mut view, now, 1000);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        scan(&mut view, FaceScan::Scanning, now);
        let now = run(&mut view, now, 3000);
        assert_eq!(view.next_frame(now), NextFrame::Now);
        scan(&mut view, FaceScan::Unlocked, now);
        let now = run(&mut view, now, 1500);
        assert!(matches!(view.next_frame(now), NextFrame::At(_)));
        let now = run(&mut view, now, 2000);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    #[test]
    fn the_styles_have_their_own_shapes() {
        let now = Instant::now();
        let shape = |style, notch: bool| {
            let mut view = view(now);
            if notch {
                view.set_notch(Some(NOTCH), now);
            }
            view.set_face(FaceScan::Scanning, style, now);
            run(&mut view, now, 1500);
            let region = view.hit_region();
            (region.width - 8.0, region.height - 8.0)
        };
        assert_eq!(shape(FaceStyle::Full, false), (160.0, 160.0));
        assert_eq!(shape(FaceStyle::Full, true), (220.0, 200.0));
        assert_eq!(shape(FaceStyle::Minimal, false), (150.0, 40.0));
        assert_eq!(shape(FaceStyle::Minimal, true), (NOTCH.width + 84.0, 44.0));

        let mut view = view(now);
        view.set_face(FaceScan::Waiting, FaceStyle::Hidden, now);
        assert_eq!(view.hit_region(), Rect::default());
        assert_eq!(over_the_pill(&mut view, now), None);
        view.set_face(FaceScan::Scanning, FaceStyle::Hidden, now);
        let mut pixels = vec![0; 420 * 240 * 4];
        let mut canvas = Canvas {
            width: 420,
            height: 240,
            scale: 1.0,
            pixels: &mut pixels,
        };
        view.draw(&mut canvas, now + Duration::from_secs(1));
        assert!(pixels.iter().all(|&p| p == 0));
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    #[test]
    fn the_notice_stays_until_it_is_told_otherwise() {
        for style in [FaceStyle::Full, FaceStyle::Hidden] {
            let now = Instant::now();
            let mut view = view(now);
            view.set_face(FaceScan::Away, style, now);
            let now = run(&mut view, now, 9000);
            // The small layout, whatever the style.
            assert_eq!(view.hit_region().width, MINIMAL_WIDTH + 8.0);
            assert_eq!(view.next_frame(now), NextFrame::Idle);
            assert_eq!(over_the_pill(&mut view, now), None);
            view.pointer(PointerEvent::Left, now);
            view.set_face(FaceScan::Waiting, style, now);
            let now = run(&mut view, now, 2000);
            assert_eq!(view.next_frame(now), NextFrame::Idle);
            let asked = over_the_pill(&mut view, now);
            if style == FaceStyle::Hidden {
                assert_eq!((asked, view.hit_region()), (None, Rect::default()));
            } else {
                assert_eq!(asked, Some(Action::ScanFace));
                view.set_face(FaceScan::Away, style, now);
                run(&mut view, now, 1500);
                assert_eq!(view.hit_region().width, MINIMAL_WIDTH + 8.0);
            }
        }
    }

    const MINIMAL_WIDTH: f32 = 150.0;

    #[test]
    fn reduced_motion_snaps_and_settles() {
        let now = Instant::now();
        let mut view = IslandView::new(Settings::default(), true, now);
        scan(&mut view, FaceScan::Scanning, now);
        let now = run(&mut view, now, 100);
        assert_eq!(view.hit_region().width, 168.0);
        let now = run(&mut view, now, 1000);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
    }

    #[test]
    fn the_enrolling_card_takes_the_island_and_can_be_cancelled() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_media(Some(track("a")), now);
        view.set_enrolling(Some(learning()), now);
        let now = run(&mut view, now, 2000);
        let card = view.hit_region();
        assert_eq!(card.width, 300.0);
        assert!(card.y + card.height <= WINDOW_HEIGHT);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        let (x, y) = (card.x + card.width - 32.0, card.y + 32.0);
        assert_eq!(click(&mut view, x, y, now), Some(Action::CancelEnrolling));
        assert_eq!(click(&mut view, 210.0, 100.0, now), None);
        view.set_enrolling(None, now);
        let now = run(&mut view, now, 1500);
        assert_eq!(view.hit_region().width, 126.0);
        assert!(matches!(view.next_frame(now), NextFrame::At(_)));
    }

    #[test]
    fn a_finished_card_stays_still_and_offers_no_cancel() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_notch(Some(NOTCH), now);
        let done = Enrolling {
            center: true,
            directions: [true; 8],
            hint: FaceHint::Done,
            ..learning()
        };
        view.set_enrolling(Some(done), now);
        let now = run(&mut view, now, 3000);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        assert!(housing_is_clear(&mut view, now));
        let card = view.hit_region();
        let (x, y) = (card.x + card.width - 32.0, NOTCH.height + 14.0);
        assert_eq!(click(&mut view, x, y, now), None);
    }

    fn ask(step: SudoStep) -> Option<SudoAsk> {
        Some(SudoAsk {
            command: "apt-get install --yes ".repeat(20),
            step,
        })
    }

    /// The two places of the buttons on a floating card.
    const PASSWORD: (f32, f32) = (130.0, 105.0);
    const ALLOW: (f32, f32) = (290.0, 105.0);

    #[test]
    fn sudo_takes_the_island_and_asks_for_a_click() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_media(Some(track("a")), now);
        view.set_sudo(ask(SudoStep::Asking), now);
        let now = run(&mut view, now, 2000);
        let card = view.hit_region();
        assert_eq!((card.width, card.height), (309.0, 132.0));
        assert_eq!(view.next_frame(now), NextFrame::Idle);
        assert_eq!(click(&mut view, 210.0, 40.0, now), None);
        view.pointer(
            PointerEvent::Moved {
                x: ALLOW.0,
                y: ALLOW.1,
            },
            now,
        );
        assert_eq!(
            click(&mut view, ALLOW.0, ALLOW.1, now),
            Some(Action::AllowSudo)
        );
        assert_eq!(click(&mut view, ALLOW.0, ALLOW.1, now), None);
        assert_eq!(
            click(&mut view, PASSWORD.0, PASSWORD.1, now),
            Some(Action::DeclineSudo)
        );
        view.set_sudo(None, now);
        let now = run(&mut view, now, 1500);
        assert_eq!(view.hit_region().width, 126.0);
        assert!(matches!(view.next_frame(now), NextFrame::At(_)));
    }

    #[test]
    fn a_press_as_the_sudo_card_opens_does_nothing() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_sudo(ask(SudoStep::Asking), now);
        let now = run(&mut view, now, 400);
        assert_eq!(click(&mut view, ALLOW.0, ALLOW.1, now), None);
        let now = run(&mut view, now, 200);
        assert_eq!(
            click(&mut view, ALLOW.0, ALLOW.1, now),
            Some(Action::AllowSudo)
        );
        // Nor does the second click of a double one, on the button that moved.
        view.set_sudo(ask(SudoStep::Scanning), now);
        assert_eq!(click(&mut view, ALLOW.0, ALLOW.1, now), None);
        let now = run(&mut view, now, 600);
        assert_eq!(view.next_frame(now), NextFrame::Now);
        assert_eq!(
            click(&mut view, ALLOW.0, ALLOW.1, now),
            Some(Action::DeclineSudo)
        );
    }

    #[test]
    fn a_sudo_result_plays_out_and_the_card_rests() {
        for (step, shown, gone) in [
            (SudoStep::Allowed, 1500, 2600),
            (SudoStep::Failed, 3500, 5000),
        ] {
            let now = Instant::now();
            let mut view = view(now);
            view.set_sudo(ask(SudoStep::Scanning), now);
            let now = run(&mut view, now, 1000);
            view.set_sudo(ask(step), now);
            view.set_sudo(None, now);
            let later = run(&mut view, now, shown);
            assert_eq!(view.hit_region().height, 88.0);
            assert!(matches!(view.next_frame(later), NextFrame::At(_)));
            run(&mut view, later, gone - shown);
            assert_eq!(view.hit_region().width, 66.0);
        }
    }

    #[test]
    fn sudo_shows_on_an_island_that_is_off_and_clears_the_housing() {
        let now = Instant::now();
        let mut view = view(now);
        view.set_settings(
            Settings {
                show_island: false,
                ..Settings::default()
            },
            now,
        );
        view.set_notch(Some(NOTCH), now);
        view.set_sudo(ask(SudoStep::Asking), now);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.hit_region().width, 309.0);
        assert!(housing_is_clear(&mut view, now));
        view.set_enrolling(Some(learning()), now);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.hit_region().width, 300.0);
        view.set_enrolling(None, now);
        run(&mut view, now, 1500);
        assert_eq!(view.hit_region().width, 309.0);
    }
}
