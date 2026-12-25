// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The island itself: which presentation to show, how it moves, what it draws.

mod model;
mod scene;
mod spring;
mod tween;

use capsule_core::*;
use capsule_draw::{artwork::Artwork, Color};
use model::{Alert, Model, Presentation};
use scene::{Control, Painter, Stage};
use spring::Spring;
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

/// What a click asks of the rest of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Media(MediaCommand),
    /// An address for the browser.
    Open(String),
}

pub struct IslandView {
    stage: Stage,
    settings: Settings,
    /// Off the screen, by choice or for want of anything to show.
    hidden: bool,
    /// Behind someone else's fullscreen window.
    covered: bool,
    reduced_motion: bool,
    model: Model,
    painter: Painter,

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
    note_alpha: Tween,
    dot_alpha: Tween,
    timer_alpha: Tween,
    timer_card_alpha: Tween,
    bubble_alpha: Tween,
    titles_alpha: Tween,
    meeting_alpha: Tween,
    meeting_card_alpha: Tween,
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
    /// The open card, or the last one, is one of the short ones.
    short_card: bool,
    done_since: Instant,
    pointer: Option<(f32, f32)>,
    pressed: Option<Control>,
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
            covered: false,
            model: Model::default(),
            painter: Painter::new(),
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
            note_alpha: clear,
            dot_alpha: clear,
            timer_alpha: clear,
            timer_card_alpha: clear,
            bubble_alpha: clear,
            titles_alpha: clear,
            meeting_alpha: clear,
            meeting_card_alpha: clear,
            swap: Tween::new(1.0, now),
            shown: Shown::default(),
            previous: None,
            alert: None,
            dot: Color::TRANSPARENT,
            countdown: scene::Countdown::default(),
            meeting: None,
            minutes: 0,
            titles_width: 0.0,
            short_card: false,
            done_since: now,
            pointer: None,
            pressed: None,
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
        self.model.set_media(media, now);
        self.sync(now);
    }

    pub fn set_power(&mut self, power: Option<PowerState>, now: Instant) {
        self.step(now);
        self.model.set_power(power, now);
        self.sync(now);
    }

    pub fn set_volume(&mut self, volume: Option<Volume>, now: Instant) {
        self.step(now);
        let showing = self.alert_alpha.value(now) > 0.0 && self.alert == Some(Alert::Volume);
        // A bar that is arriving starts where the level was.
        if let Some(old) = self.model.volume.filter(|_| !showing) {
            self.level = Spring::new(f32::from(old.percent));
        }
        self.model.set_volume(volume, now);
        self.sync(now);
    }

    pub fn set_output(&mut self, output: Option<AudioOutput>, now: Instant) {
        self.step(now);
        self.model.set_output(output, now);
        self.sync(now);
    }

    pub fn set_privacy(&mut self, privacy: Privacy, now: Instant) {
        self.step(now);
        self.model.set_privacy(privacy);
        self.sync(now);
    }

    /// Call with the wall clock before anything else on each event.
    pub fn set_clock(&mut self, now: Instant, now_ms: u64) {
        self.model.set_clock(now, now_ms);
    }

    pub fn set_meeting(&mut self, meeting: Option<Meeting>, now: Instant) {
        self.step(now);
        self.model.set_meeting(meeting, now);
        self.sync(now);
    }

    /// True while a meeting that can be joined is on show.
    pub fn can_join(&self) -> bool {
        self.model.meeting().is_some_and(|m| m.link.is_some())
    }

    /// Returns the call's address, and puts the meeting away.
    pub fn join_meeting(&mut self, now: Instant) -> Option<String> {
        self.step(now);
        let link = self.model.join_meeting();
        self.sync(now);
        link
    }

    pub fn set_release(&mut self, release: Option<Release>, now: Instant) {
        self.step(now);
        self.model.set_release(release, now);
        self.sync(now);
    }

    /// Whether a fullscreen app covers the display.
    pub fn set_covered(&mut self, covered: bool, now: Instant) {
        self.step(now);
        self.covered = covered;
        self.sync(now);
    }

    /// Replaces any running timer.
    pub fn start_timer(&mut self, length: Duration, now: Instant) {
        self.step(now);
        self.model.start_timer(length, now);
        self.sync(now);
    }

    pub fn cancel_timer(&mut self, now: Instant) {
        self.step(now);
        self.model.cancel_timer();
        self.sync(now);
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
        self.sync(now);
        // Another display is not something to animate between.
        self.width.snap();
        self.height.snap();
    }

    pub fn set_settings(&mut self, settings: Settings, now: Instant) {
        self.step(now);
        self.settings = settings;
        self.model.show_titles = settings.show_song_titles;
        self.sync(now);
    }

    pub fn pointer(&mut self, event: PointerEvent, now: Instant) -> Option<Action> {
        self.step(now);
        let mut command = None;
        match event {
            PointerEvent::Moved { x, y } => {
                self.pointer = Some((x, y));
                self.scrub_to(x);
                let inside = self.hit_region().contains(x, y);
                self.model.pointer_inside(inside, now);
            }
            PointerEvent::Left => {
                self.pointer = None;
                self.pressed = None;
                self.model.pointer_inside(false, now);
            }
            PointerEvent::Down { x, y } => {
                self.pointer = Some((x, y));
                self.pressed = self.control_at(x, y);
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
        self.sync(now);
        command
    }

    pub fn draw(&mut self, canvas: &mut Canvas<'_>, now: Instant) {
        self.step(now);
        self.sync(now);
        if self.swap.done(now) {
            self.previous = None;
        }
        let time = now.saturating_duration_since(self.born).as_secs_f32();
        let activity = self.activity.value.clamp(0.0, 1.0);
        let presentation = self.model.presentation();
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
            version: self.model.release.as_ref().map_or("", |r| &r.version),
            titles_alpha: self.titles_alpha.value(now),
            titles_size: self.stage.titles(self.titles_width),
            meeting: self.meeting.as_ref(),
            minutes: self.minutes,
            meeting_alpha: self.meeting_alpha.value(now),
            meeting_card_alpha: self.meeting_card_alpha.value(now),
            dot: self.dot,
            dot_alpha: self.dot_alpha.value(now),
            note_alpha: self.note_alpha.value(now),
            short_card: self.short_card,
            countdown: self.countdown,
            timer_alpha: self.timer_alpha.value(now),
            timer_card_alpha: self.timer_card_alpha.value(now),
            split: self.split.value,
            bubble_alpha: self.bubble_alpha.value(now),
            pulse: self.pulse(now),
            bars: bars(time, activity),
            position_ms: self.model.position(now_ms()),
            title_scroll: self.title_scroll(now),
            hover: match presentation {
                Presentation::Expanded | Presentation::MeetingCard => {
                    self.pointer.and_then(|(x, y)| self.control_at(x, y))
                }
                _ => None,
            },
            press: self.press.value,
            pressed: self.pressed,
            bar_grow: self.bar.value.clamp(0.0, 1.0),
            lens: self.settings.show_lens,
            blur: !self.reduced_motion,
        };
        self.painter.draw(canvas, &frame);
    }

    pub fn next_frame(&self, now: Instant) -> NextFrame {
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
            &self.note_alpha,
            &self.dot_alpha,
            &self.timer_alpha,
            &self.timer_card_alpha,
            &self.bubble_alpha,
            &self.titles_alpha,
            &self.meeting_alpha,
            &self.meeting_card_alpha,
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
        let presentation = self.model.presentation();
        let mut next = self.model.next_deadline(now);
        let mut at = |time: Instant| next = Some(next.map_or(time, |n| n.min(time)));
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
            || self.model.minimal();
        if let Some(change) = self.model.timer.and_then(|t| t.next_change(now)) {
            if counting {
                at(change);
            }
        }
        if presentation == Presentation::Alert(Alert::TimerDone) && !self.reduced_motion {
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

    /// Hidden whatever happens. Only a timer that ends still shows over a
    /// fullscreen app, because someone asked to be told.
    fn off(&self) -> bool {
        let done = self.model.presentation() == Presentation::Alert(Alert::TimerDone);
        !self.settings.show_island || self.covered && self.settings.hide_in_fullscreen && !done
    }

    pub fn hit_region(&self) -> Rect {
        if self.hidden {
            return Rect::default();
        }
        let pill = self.pill_region();
        if !self.model.minimal() {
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
        self.model.tick(now);
    }

    /// Points every animation at what the model now says.
    fn sync(&mut self, now: Instant) {
        let presentation = self.model.presentation();
        let region = self.hit_region();
        let held = self.pointer.is_some_and(|(x, y)| region.contains(x, y));
        self.model.note_pause(held, now);
        self.hidden = self.off() || self.settings.hide_when_idle && self.model.quiet(now);
        if self.hidden {
            // It may come back under a pointer that has long moved on.
            self.pointer = None;
        }
        let visible = !self.hidden && presentation.shows_music();
        if let Some(meeting) = self.model.meeting() {
            self.minutes = self.model.meeting_minutes(now);
            if self.meeting.as_ref() != Some(meeting) {
                self.meeting = Some(meeting.clone());
            }
        }
        if let Some(timer) = self.model.timer {
            self.countdown = scene::Countdown {
                seconds: timer.seconds(now),
                fraction: timer.fraction(now),
                paused: timer.paused(),
            };
        }
        // First, so that the alert is known when the pill is sized for it.
        self.fade(now, visible);
        let expanded = presentation.is_card();
        if expanded {
            self.short_card = presentation != Presentation::Expanded;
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
            Presentation::Expanded => self.stage.expanded(),
            Presentation::Alert(_) => self.alert_size(),
            Presentation::NotPlaying => self.stage.note(),
            Presentation::Timer => self.stage.timer(self.countdown.seconds >= 3600),
            Presentation::Meeting => self.stage.timer(false),
            Presentation::TimerCard | Presentation::MeetingCard => self.stage.short_card(),
        };
        let was_expanded = self.expanded_since.is_some();
        let (response, damping) = if self.hidden {
            (0.35, 1.0)
        } else if expanded {
            (0.42, 0.76)
        } else if was_expanded || self.height.value > self.stage.note().1 + 10.0 {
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
            )
        );
        // Without motion the circle stays put and only fades.
        let out = self.model.minimal() || self.reduced_motion;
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
        aim(&mut self.bubble_alpha, self.model.minimal(), 60);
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
            &mut self.note_alpha,
            presentation == Presentation::NotPlaying,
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
        match (self.alert, &self.model.output) {
            // Measured only while it is on screen, and not for every later frame.
            (Some(Alert::Output(_)), Some(output))
                if self.alert_alpha.value(self.stepped) > 0.0
                    || matches!(self.model.presentation(), Presentation::Alert(_)) =>
            {
                let style = scene::alert_style(Color::WHITE);
                let width = self.painter.measure(&output.name, &style);
                self.stage.wide_alert(width + 134.0)
            }
            (Some(Alert::Meeting), _)
                if self.alert_alpha.value(self.stepped) > 0.0
                    || matches!(self.model.presentation(), Presentation::Alert(_)) =>
            {
                let title = self.meeting.as_ref().map_or("", |m| &m.title);
                let width = self
                    .painter
                    .measure(title, &scene::alert_style(Color::WHITE));
                self.stage.wide_alert(width + 104.0)
            }
            _ => self.stage.alert(),
        }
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
        match control {
            Some(Control::Pill)
                if self.model.presentation() == Presentation::Alert(Alert::Update) =>
            {
                return self.model.open_release().map(Action::Open);
            }
            Some(Control::Join) => return self.model.join_meeting().map(Action::Open),
            // The pill answers even when there has never been a session.
            Some(Control::Pill) => self.open(now),
            Some(Control::Bubble) => self.model.open_timer(),
            Some(Control::Pause) => self.model.toggle_timer(now),
            Some(Control::Cancel) => self.model.cancel_timer(),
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
        let idle = self.model.presentation() == Presentation::Idle;
        self.model.click_pill(now);
        if idle && !self.reduced_motion {
            // The squish before "Not Playing".
            self.width.velocity = -160.0;
            self.height.velocity = -60.0;
        }
    }

    fn control_at(&self, x: f32, y: f32) -> Option<Control> {
        let presentation = self.model.presentation();
        if !presentation.is_card() {
            if !self.hit_region().contains(x, y) {
                return None;
            }
            // The gap is split between the two shapes.
            let beside = self.model.minimal() && x >= self.bubble().x - scene::BUBBLE_GAP / 2.0;
            return Some(if beside {
                Control::Bubble
            } else {
                Control::Pill
            });
        }
        let card = self.stage.card();
        let (x, y) = (x - card.0, y - card.1);
        if presentation == Presentation::MeetingCard {
            let (dx, dy) = ((x - scene::JOIN.0).abs(), (y - scene::JOIN.1).abs());
            let on = self.can_join() && dx <= scene::JOIN_SIZE.0 / 2.0 + 3.0 && dy <= 22.0;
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

    #[test]
    fn clicking_the_idle_pill_says_nothing_is_playing() {
        let now = Instant::now();
        let mut view = view(now);
        click(&mut view, 210.0, 20.0, now);
        view.pointer(PointerEvent::Left, now);
        let now = run(&mut view, now, 800);
        assert_eq!(view.width.target, 150.0);
        let now = run(&mut view, now, 2000);
        assert_eq!(view.width.value, 58.0);
        assert_eq!(view.next_frame(now), NextFrame::Idle);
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
        assert_eq!(view.height.value, 84.0);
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
        assert_eq!(view.height.value, 84.0);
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
    fn a_new_version_is_announced_once_and_opens_its_page() {
        let now = Instant::now();
        let mut view = view(now);
        let release = Some(Release {
            version: "9.0.0".into(),
            url: "https://example.com/9".into(),
        });
        view.set_release(release.clone(), now);
        let now = run(&mut view, now, 1000);
        assert_eq!(view.width.value, 190.0);
        let open = Some(Action::Open("https://example.com/9".into()));
        assert_eq!(click(&mut view, 210.0, 20.0, now), open);
        view.set_release(release, now);
        let now = run(&mut view, now, 8000);
        view.pointer(PointerEvent::Left, now);
        run(&mut view, now, 1000);
        assert_eq!(view.width.value, 58.0);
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
}
