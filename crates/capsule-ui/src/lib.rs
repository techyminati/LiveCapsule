// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The island itself: which presentation to show, how it moves, what it draws.

mod model;
mod scene;
mod spring;
mod tween;

use capsule_core::*;
use capsule_draw::artwork::Artwork;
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

pub struct IslandView {
    stage: Stage,
    settings: Settings,
    reduced_motion: bool,
    model: Model,
    painter: Painter,

    width: Spring,
    height: Spring,
    press: Spring,
    bar: Spring,
    activity: Spring,
    /// When the springs were last advanced.
    stepped: Instant,
    born: Instant,

    media_alpha: Tween,
    card_alpha: Tween,
    alert_alpha: Tween,
    note_alpha: Tween,
    swap: Tween,

    shown: Shown,
    previous: Option<Shown>,
    alert: Option<Alert>,
    pointer: Option<(f32, f32)>,
    pressed: Option<Control>,
    expanded_since: Option<Instant>,
    title_overflow: f32,
}

impl IslandView {
    pub fn new(settings: Settings, reduced_motion: bool, now: Instant) -> Self {
        let hidden = Tween::new(0.0, now);
        let mut view = Self {
            stage: Stage::default(),
            settings,
            reduced_motion,
            model: Model::default(),
            painter: Painter::new(),
            width: Spring::new(58.0),
            height: Spring::new(30.0),
            press: Spring::new(1.0),
            bar: Spring::new(0.0),
            activity: Spring::new(0.0),
            stepped: now,
            born: now,
            media_alpha: hidden,
            card_alpha: hidden,
            alert_alpha: hidden,
            note_alpha: hidden,
            swap: Tween::new(1.0, now),
            shown: Shown::default(),
            previous: None,
            alert: None,
            pointer: None,
            pressed: None,
            expanded_since: None,
            title_overflow: 0.0,
        };
        if !settings.show_island {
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

    pub fn set_volume(&mut self, _volume: Option<Volume>, _now: Instant) {}

    pub fn set_output(&mut self, _output: Option<AudioOutput>, _now: Instant) {}

    pub fn set_privacy(&mut self, _privacy: Privacy, _now: Instant) {}

    /// Replaces any running timer.
    pub fn start_timer(&mut self, _length: Duration, _now: Instant) {}

    pub fn cancel_timer(&mut self, _now: Instant) {}

    /// True while a timer runs or is paused.
    pub fn has_timer(&self) -> bool {
        false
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
        self.sync(now);
    }

    /// Returns the command to send to the player, if the event triggered one.
    pub fn pointer(&mut self, event: PointerEvent, now: Instant) -> Option<MediaCommand> {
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
                    command = self.model.finish_scrub(now_ms());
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
            note_alpha: self.note_alpha.value(now),
            bars: bars(time, activity),
            position_ms: self.model.position(now_ms()),
            title_scroll: self.title_scroll(now),
            hover: match presentation {
                Presentation::Expanded => self.pointer.and_then(|(x, y)| self.control_at(x, y)),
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
        ];
        let tweens = [
            &self.media_alpha,
            &self.card_alpha,
            &self.alert_alpha,
            &self.note_alpha,
            &self.swap,
        ];
        if springs.iter().any(|s| !s.settled()) || tweens.iter().any(|t| !t.done(now)) {
            return NextFrame::Now;
        }
        if !self.settings.show_island {
            return NextFrame::Idle;
        }
        let presentation = self.model.presentation();
        let mut next = self.model.next_deadline();
        let mut at = |time: Instant| next = Some(next.map_or(time, |n| n.min(time)));
        let visible = matches!(presentation, Presentation::Compact | Presentation::Expanded);
        if self.model.playing() && visible {
            if !self.reduced_motion {
                at(now + WAVE_FRAME);
            } else if presentation == Presentation::Expanded {
                at(now + CLOCK_FRAME);
            }
        }
        if let Some(since) = self.expanded_since.filter(|_| self.title_overflow > 0.0) {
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

    pub fn hit_region(&self) -> Rect {
        if !self.settings.show_island {
            return Rect::default();
        }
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
        ] {
            spring.advance(seconds);
        }
        self.model.tick(now);
    }

    /// Points every animation at what the model now says.
    fn sync(&mut self, now: Instant) {
        let presentation = self.model.presentation();
        let expanded = presentation == Presentation::Expanded;
        let hovered = !expanded
            && self
                .pointer
                .is_some_and(|(x, y)| self.hit_region().contains(x, y));

        let (mut w, mut h) = match presentation {
            Presentation::Idle => self.stage.idle(),
            Presentation::Compact => self.stage.compact(),
            Presentation::Expanded => self.stage.expanded(),
            Presentation::Alert(_) => self.stage.alert(),
            Presentation::NotPlaying => self.stage.note(),
        };
        let was_expanded = self.expanded_since.is_some();
        let (response, damping) = if expanded {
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
        if !self.settings.show_island {
            (w, h) = (0.0, 0.0);
        }
        if (w, h) != (self.width.target, self.height.target) {
            self.width.retarget(w, response, damping);
            self.height.retarget(h, response, damping);
        }

        let pressing = matches!(
            self.pressed,
            Some(Control::Previous | Control::Toggle | Control::Next)
        );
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
            ] {
                spring.snap();
            }
        }

        let visible = expanded || presentation == Presentation::Compact;
        self.fade(now, visible);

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
        aim(&mut self.media_alpha, media_visible, 0);
        aim(
            &mut self.card_alpha,
            presentation == Presentation::Expanded,
            60,
        );
        if let Presentation::Alert(alert) = presentation {
            self.alert = Some(alert);
        }
        aim(
            &mut self.alert_alpha,
            matches!(presentation, Presentation::Alert(_)),
            60,
        );
        aim(
            &mut self.note_alpha,
            presentation == Presentation::NotPlaying,
            60,
        );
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

    fn click(&mut self, control: Option<Control>, now: Instant) -> Option<MediaCommand> {
        // The pill answers even when there has never been a session.
        if control == Some(Control::Pill) {
            self.open(now);
            return None;
        }
        let media = self.model.media.as_ref()?;
        match control? {
            Control::Previous if media.can_previous => Some(MediaCommand::Previous),
            Control::Next if media.can_next => Some(MediaCommand::Next),
            Control::Toggle => self.model.toggle(now_ms()),
            _ => None,
        }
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
        if self.model.presentation() != Presentation::Expanded {
            return self.hit_region().contains(x, y).then_some(Control::Pill);
        }
        let card = self.stage.card();
        let (x, y) = (x - card.0, y - card.1);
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

    fn click(view: &mut IslandView, x: f32, y: f32, now: Instant) -> Option<MediaCommand> {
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
        assert_eq!(click(&mut view, x, y, now), Some(MediaCommand::Toggle));
        assert!(!view.model.playing());

        let y = card.y + scene::PROGRESS_Y;
        let start = card.x + scene::PROGRESS_LEFT;
        view.pointer(PointerEvent::Down { x: start, y }, now);
        let x = start + 100.0;
        view.pointer(PointerEvent::Moved { x, y }, now);
        assert_eq!(
            view.pointer(PointerEvent::Up { x, y }, now),
            Some(MediaCommand::Seek {
                position_ms: 123_000
            })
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
}
