// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The card that learns a face: the person in a circle, a ring of ticks that
//! fills as they turn their head, and a check mark at the end.

use crate::face::Silhouette;
use crate::scene::{Stage, TOP};
use crate::spring::Spring;
use crate::tween::Tween;
use crate::Action;
use capsule_core::{
    Canvas, Enrolling, FaceHint, NextFrame, PointerEvent, Preview, Rect, WINDOW_HEIGHT,
    WINDOW_WIDTH,
};
use capsule_draw::{
    animation::{self, Scan},
    glyph::{self, Glyph},
    shape,
    text::{Style, TextEngine},
    Color, Pixmap, PixmapMut, Transform,
};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tiny_skia::{
    FillRule, FilterQuality, GradientStop, IntSize, LineCap, LinearGradient, Paint, PathBuilder,
    Pattern, Point, SpreadMode, Stroke,
};

const WIDTH: f32 = 300.0;
const RADIUS: f32 = 51.5;
/// Room under the ring for two lines of text.
const TEXT: f32 = 44.0;
const LINE: f32 = 17.0;

const OPEN: (f32, f32) = (0.42, 0.8);
const CLOSE: (f32, f32) = (0.38, 0.9);
const COLLAPSE: Duration = Duration::from_millis(700);

/// Sizes on a ring 200 across; the card scales them to fit.
const RING: f32 = 100.0;
const CAMERA: f32 = 185.0;
const TICKS: usize = 80;
const TICK: f32 = 2.4;
const SHORT: f32 = 12.0;
const LIT: f32 = 20.0;
const POINTER: f32 = 28.0;
const POINTER_BOOST: f32 = 1.2;
/// How far the head may turn past the ring before the pointer stops growing.
const REACH: f32 = 1.8;
const PLACEHOLDER: f32 = 11.0;

/// Seconds. The ring draws itself tick by tick once straight ahead is done.
const TICK_STAGGER: f32 = 0.012;
const TICK_REVEAL: f32 = 0.22;
const SECTOR_STAGGER: f32 = 0.008;
const SECTOR_FILL: f32 = 0.3;
const CAMERA_DELAY: f32 = 0.15;
const CAMERA_FADE: f32 = 0.3;
/// The finish, counted from the last pose.
const MERGE_AT: f32 = 0.5;
const MERGE: f32 = 0.45;
const HANDOFF: f32 = 0.15;
const SHARPEN: f32 = 0.3;
const PREVIEW_OUT_AT: f32 = 0.85;
const PREVIEW_OUT: f32 = 0.4;
const CHECK_AT: f32 = 1.45;
const CHECK_DRAW: f32 = 0.28;

/// Where the cancel button sits, in from the card's top right corner.
const CANCEL_IN: f32 = 32.0;
const CANCEL_RADIUS: f32 = 14.0;

fn said(hint: FaceHint) -> &'static str {
    match hint {
        FaceHint::NoFace => "Look at the camera",
        FaceHint::MoveCloser => "Come a little closer",
        FaceHint::LookStraight => "Look straight ahead",
        FaceHint::TurnAround => "Slowly move your head\nto fill the circle",
        FaceHint::TurnBack => "A bit too far,\nturn back a little",
        FaceHint::HoldStill => "Hold still",
        FaceHint::MoreLight => "Find some more light",
        FaceHint::Done => "Face captured",
    }
}

/// 0 before `from`, 1 after `length` more, eased at both ends.
fn ramp(t: f32, from: f32, length: f32) -> f32 {
    let t = ((t - from) / length).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let at = |a: f32, b: f32| a + (b - a) * t;
    Color::from_rgba(
        at(a.red(), b.red()),
        at(a.green(), b.green()),
        at(a.blue(), b.blue()),
        at(a.alpha(), b.alpha()),
    )
    .unwrap_or(a)
}

fn faded(mut color: Color, alpha: f32) -> Color {
    color.set_alpha((color.alpha() * alpha).clamp(0.0, 1.0));
    color
}

/// Where everything is, from the card's top.
struct Layout {
    height: f32,
    /// Of the ring's sizes.
    scale: f32,
    center: f32,
    text: f32,
}

pub(crate) struct Card {
    state: Option<Enrolling>,
    active: bool,
    stage: Stage,
    reduced: bool,
    width: Spring,
    height: Spring,
    shown: Tween,
    /// Of the line of text that last changed.
    words: Tween,
    previous: Option<FaceHint>,
    toward: (Spring, Spring),
    pointing: Spring,
    lit: [Option<Instant>; 8],
    centered: Option<Instant>,
    done: Option<Instant>,
    seeing: Option<Instant>,
    hinted: Instant,
    preview: Option<(Arc<Preview>, Pixmap)>,
    release_at: Option<Instant>,
    stepped: Instant,
    hover: bool,
    pressed: bool,
    /// Told something new since the last frame.
    stale: bool,
    layer: Option<Pixmap>,
    merged: Option<Pixmap>,
}

impl Card {
    pub fn new(now: Instant) -> Self {
        let clear = Tween::new(0.0, now);
        Self {
            state: None,
            active: false,
            stage: Stage::default(),
            reduced: false,
            width: Spring::new(0.0),
            height: Spring::new(0.0),
            shown: clear,
            words: clear,
            previous: None,
            toward: (Spring::new(0.0), Spring::new(0.0)),
            pointing: Spring::new(0.0),
            lit: [None; 8],
            centered: None,
            done: None,
            seeing: None,
            hinted: now,
            preview: None,
            release_at: None,
            stepped: now,
            hover: false,
            pressed: false,
            stale: false,
            layer: None,
            merged: None,
        }
    }

    pub fn owns(&self) -> bool {
        self.active
    }

    pub fn size(&self) -> (f32, f32) {
        (self.width.value, self.height.value)
    }

    /// `from` is the island's size right now.
    pub fn set(
        &mut self,
        state: Option<Enrolling>,
        stage: Stage,
        from: (f32, f32),
        reduced: bool,
        now: Instant,
    ) {
        self.advance(now);
        self.stage = stage;
        self.reduced = reduced;
        let Some(state) = state else {
            if self.active && self.release_at.is_none() {
                self.close(now);
            }
            return;
        };
        if !self.active || self.release_at.is_some() {
            if !self.active {
                *self = Self {
                    width: Spring::new(from.0),
                    height: Spring::new(from.1),
                    stage,
                    reduced,
                    layer: self.layer.take(),
                    merged: self.merged.take(),
                    ..Self::new(now)
                };
            }
            self.active = true;
            self.release_at = None;
            self.shown
                .aim(1.0, now, 60, if reduced { 150 } else { 600 });
        }
        // A new picture from the camera moves nothing by itself.
        self.stale |= self.state.as_ref() != Some(&state);
        let layout = self.layout();
        self.width.retarget(WIDTH, OPEN.0, OPEN.1);
        self.height.retarget(layout.height, OPEN.0, OPEN.1);

        let before = self.state.as_ref().map(|s| s.hint);
        if before != Some(state.hint) {
            self.previous = before;
            self.words = Tween::new(0.0, now);
            self.words.aim(1.0, now, 0, if reduced { 150 } else { 200 });
            self.hinted = now;
        }
        for (since, lit) in self.lit.iter_mut().zip(state.directions) {
            *since = lit.then(|| since.unwrap_or(now));
        }
        self.centered = state.center.then(|| self.centered.unwrap_or(now));
        let finished = state.hint == FaceHint::Done;
        self.done = finished.then(|| self.done.unwrap_or(now));
        if let Some((x, y)) = state.toward.filter(|_| !finished) {
            self.toward.0.retarget(x, 0.15, 1.0);
            self.toward.1.retarget(y, 0.15, 1.0);
            self.pointing.retarget(1.0, 0.15, 1.0);
        } else {
            self.pointing.retarget(0.0, 0.15, 1.0);
        }
        match &state.preview {
            Some(preview) => {
                let same = self
                    .preview
                    .as_ref()
                    .is_some_and(|(old, _)| Arc::ptr_eq(old, preview));
                if !same {
                    if let Some(picture) = picture(preview) {
                        self.seeing.get_or_insert(now);
                        self.preview = Some((preview.clone(), picture));
                    }
                }
            }
            None => {
                self.preview = None;
                self.seeing = None;
            }
        }
        self.state = Some(state);
        if reduced {
            self.snap();
        }
    }

    pub fn place(&mut self, stage: Stage, reduced: bool) {
        if self.stage == stage && self.reduced == reduced {
            return;
        }
        self.stage = stage;
        self.reduced = reduced;
        if self.active && self.release_at.is_none() {
            let layout = self.layout();
            self.width = Spring::new(WIDTH);
            self.height = Spring::new(layout.height);
        }
    }

    fn close(&mut self, now: Instant) {
        self.hover = false;
        self.pressed = false;
        // Nothing of the person is kept once the card is put away.
        self.preview = None;
        self.seeing = None;
        self.shown.aim(0.0, now, 0, 120);
        let idle = self.stage.idle();
        self.width.retarget(idle.0, CLOSE.0, CLOSE.1);
        self.height.retarget(idle.1, CLOSE.0, CLOSE.1);
        let wait = if self.reduced {
            Duration::from_millis(150)
        } else {
            COLLAPSE
        };
        self.release_at = Some(now + wait);
        if self.reduced {
            self.snap_shape();
        }
    }

    fn snap(&mut self) {
        self.snap_shape();
        self.toward.0.snap();
        self.toward.1.snap();
        self.pointing.snap();
    }

    fn snap_shape(&mut self) {
        // A card on its way out fades where it is.
        if self.release_at.is_none() {
            self.width.snap();
            self.height.snap();
        }
    }

    pub fn advance(&mut self, now: Instant) {
        let seconds = now.saturating_duration_since(self.stepped).as_secs_f32();
        self.stepped = self.stepped.max(now);
        for spring in [
            &mut self.width,
            &mut self.height,
            &mut self.toward.0,
            &mut self.toward.1,
            &mut self.pointing,
        ] {
            spring.advance(seconds);
        }
        if self.release_at.is_some_and(|t| now >= t) {
            self.release_at = None;
            self.active = false;
            self.state = None;
        }
    }

    fn layout(&self) -> Layout {
        let (top, height) = match self.stage.notch {
            // Under the camera housing, down to the window's edge.
            Some(n) => (n.height, WINDOW_HEIGHT),
            None => (8.0, WINDOW_HEIGHT - TOP - 6.0),
        };
        let room = height - top - TEXT;
        // The lit ticks reach 120 from the center, and the pointer a bit more.
        let scale = (room / 248.0).min(0.73);
        Layout {
            height,
            scale,
            center: top + room / 2.0,
            text: height - TEXT / 2.0 - 6.0,
        }
    }

    fn body(&self) -> Rect {
        let top = if self.stage.notch.is_some() { 0.0 } else { TOP };
        Rect::new(
            (WINDOW_WIDTH - self.width.value) / 2.0,
            top,
            self.width.value,
            self.height.value,
        )
    }

    fn cancel_place(&self) -> (f32, f32) {
        let top = if self.stage.notch.is_some() {
            // Level with the ring's upper part, clear of the housing.
            self.stage.notch.map_or(0.0, |n| n.height) + CANCEL_RADIUS
        } else {
            TOP + CANCEL_IN
        };
        ((WINDOW_WIDTH + WIDTH) / 2.0 - CANCEL_IN, top)
    }

    fn can_cancel(&self) -> bool {
        self.release_at.is_none() && self.done.is_none()
    }

    pub fn hit_region(&self) -> Rect {
        self.body()
    }

    pub fn pointer(&mut self, event: PointerEvent, now: Instant) -> Option<Action> {
        self.advance(now);
        let at = self.cancel_place();
        let on = |x: f32, y: f32| (x - at.0).hypot(y - at.1) <= CANCEL_RADIUS + 2.0;
        let possible = self.can_cancel();
        match event {
            PointerEvent::Moved { x, y } => self.hover = possible && on(x, y),
            PointerEvent::Left => {
                self.hover = false;
                self.pressed = false;
            }
            PointerEvent::Down { x, y } => {
                self.pressed = possible && on(x, y);
                self.hover = self.pressed;
            }
            PointerEvent::Up { x, y } => {
                if std::mem::take(&mut self.pressed) && possible && on(x, y) {
                    return Some(Action::CancelEnrolling);
                }
            }
        }
        None
    }

    pub fn next_frame(&self, now: Instant) -> NextFrame {
        let springs = [
            &self.width,
            &self.height,
            &self.toward.0,
            &self.toward.1,
            &self.pointing,
        ];
        let within = |since: Option<Instant>, length: f32| {
            since.is_some_and(|s| now.saturating_duration_since(s).as_secs_f32() < length)
        };
        let ring = TICKS as f32 * TICK_STAGGER + TICK_REVEAL;
        let moving = !self.reduced
            && (within(self.centered, ring)
                || self
                    .lit
                    .iter()
                    .any(|&s| within(s, 10.0 * SECTOR_STAGGER + SECTOR_FILL))
                || self.release_at.is_none()
                    && self
                        .state
                        .as_ref()
                        .is_some_and(|s| s.hint == FaceHint::MoveCloser));
        if self.stale
            || springs.iter().any(|s| !s.settled())
            || !self.shown.done(now)
            || !self.words.done(now)
            || moving
            || within(self.seeing, CAMERA_DELAY + CAMERA_FADE)
            || within(self.done, CHECK_AT + CHECK_DRAW)
        {
            return NextFrame::Now;
        }
        match self.release_at {
            None => NextFrame::Idle,
            Some(at) if at <= now => NextFrame::Now,
            Some(at) => NextFrame::At(at),
        }
    }

    pub fn draw(&mut self, canvas: &mut Canvas<'_>, text: &mut TextEngine, now: Instant) {
        self.advance(now);
        self.stale = false;
        canvas.pixels.fill(0);
        let (width, height, scale) = (canvas.width, canvas.height, canvas.scale);
        let Some(mut target) = PixmapMut::from_bytes(canvas.pixels, width, height) else {
            return;
        };
        let ts = Transform::from_scale(scale, scale);
        let body = self.body();
        let layout = self.layout();
        let grown = ((body.height - 30.0) / (layout.height - 30.0)).clamp(0.0, 1.0);
        let flare = if self.stage.notch.is_some() {
            8.0 + 8.0 * grown
        } else {
            0.0
        };
        let small = if self.stage.notch.is_some() {
            12.0
        } else {
            15.0
        };
        let silhouette = Silhouette {
            body,
            flare,
            radius: (small + (RADIUS - small) * grown).min(body.width.min(body.height) / 2.0),
        };
        let Some(clip) = silhouette.draw(&mut target, 0.35 * grown, ts) else {
            return;
        };
        let shown = self.shown.value(now);
        if shown <= 0.001 {
            return;
        }
        for layer in [&mut self.layer, &mut self.merged] {
            if layer
                .as_ref()
                .is_none_or(|l| l.width() != width || l.height() != height)
            {
                *layer = Pixmap::new(width, height);
            }
        }
        let center = (WINDOW_WIDTH / 2.0, body.y + layout.center);
        self.ring(&mut target, center, layout.scale, shown, &clip, ts, now);
        self.person(&mut target, center, layout.scale, shown, &clip, ts, now);

        let blur = if self.reduced {
            0.0
        } else {
            10.0 * (1.0 - shown) * scale
        };
        let finished = self.done;
        let hint = self.state.as_ref().map(|s| s.hint);
        let change = self.words.value(now);
        let cancel = self.cancel_place();
        let closing = self.release_at.is_some();
        let hover = self.hover;
        let pressed = self.pressed;
        let Some(layer) = &mut self.layer else { return };
        layer.fill(Color::TRANSPARENT);
        let y = body.y + layout.text;
        for (hint, alpha) in [(self.previous, 1.0 - change), (hint, change)] {
            let Some(hint) = hint.filter(|_| alpha > 0.001) else {
                continue;
            };
            let style = Style {
                size: 13.5,
                weight: 500,
                color: faded(Color::WHITE, alpha),
                tracking: 0.0,
                tabular: false,
            };
            let lines: Vec<&str> = said(hint).split('\n').collect();
            let first = y - (lines.len() - 1) as f32 * LINE / 2.0;
            for (i, line) in lines.iter().enumerate() {
                let x = center.0 - text.measure(line, &style) / 2.0;
                let y = first + i as f32 * LINE;
                text.draw(&mut layer.as_mut(), line, &style, x, y, None, ts);
            }
        }
        if finished.is_none() || closing {
            let strength = if hover { 1.0 } else { 0.8 };
            if hover {
                let r = CANCEL_RADIUS;
                let disc = Rect::new(cancel.0 - r, cancel.1 - r, 2.0 * r, 2.0 * r);
                if let Some(path) = shape::continuous_rect(disc, r) {
                    let alpha = if pressed { 0.18 } else { 0.1 };
                    let white = faded(Color::WHITE, alpha);
                    shape::fill(&mut layer.as_mut(), &path, white, ts);
                }
            }
            let color = faded(Color::WHITE, strength);
            glyph::draw(&mut layer.as_mut(), Glyph::Xmark, cancel, 0.75, color, ts);
        }
        shape::composite(&mut target, layer, shown, blur, Some(&clip), ts);
    }

    /// The ticks, and the solid ring that they become.
    #[allow(clippy::too_many_arguments)]
    fn ring(
        &mut self,
        canvas: &mut PixmapMut,
        center: (f32, f32),
        size: f32,
        shown: f32,
        clip: &capsule_draw::Path,
        ts: Transform,
        now: Instant,
    ) {
        let seconds =
            |since: Option<Instant>| since.map(|s| now.saturating_duration_since(s).as_secs_f32());
        let centered = seconds(self.centered);
        let done = seconds(self.done);
        // Without motion the end is simply there.
        let (merge, hand) = match done {
            Some(t) if self.reduced => (1.0, ramp(t, 0.0, 0.15)),
            Some(t) => (ramp(t, MERGE_AT, MERGE), ramp(t, MERGE_AT + MERGE, HANDOFF)),
            None => (0.0, 0.0),
        };
        let at = ts.pre_translate(center.0, center.1).pre_scale(size, size);
        // A quiet circle marks the place until the ring takes over.
        let waiting = match centered {
            None => 1.0,
            Some(_) if self.reduced => 0.0,
            Some(t) => 1.0 - ramp(t, 0.0, 0.45),
        };
        if waiting > 0.001 {
            let radius = CAMERA / 2.0 + 9.0 + PLACEHOLDER / 2.0;
            let grey = faded(Color::from_rgba8(0x32, 0x32, 0x32, 255), waiting * shown);
            circle(canvas, radius, PLACEHOLDER, grey, at);
        }
        let Some(layer) = &mut self.merged else {
            return;
        };
        layer.fill(Color::TRANSPARENT);
        if let Some(since) = centered {
            let turn = (self.toward.0.value, self.toward.1.value);
            let strength = self.pointing.value.clamp(0.0, 1.0);
            let far = turn.0.hypot(turn.1).min(REACH);
            let too_far = self
                .state
                .as_ref()
                .is_some_and(|s| s.hint == FaceHint::TurnBack);
            let progress = if too_far { REACH } else { far } * strength;
            // Clockwise from the top; x is right and y is down.
            let heading = turn.0.atan2(-turn.1);
            let growth = (progress / REACH).min(1.0);
            let span = 18.0 + 18.0 * growth;
            for i in 0..TICKS {
                let angle = i as f32 * TAU / TICKS as f32;
                let sector = (i as f32 / 10.0).round() as usize % 8;
                let lit = seconds(self.lit[sector]).map_or(0.0, |t| {
                    let delay = (i % 10) as f32 * SECTOR_STAGGER;
                    if self.reduced {
                        1.0
                    } else {
                        ramp(t, delay, SECTOR_FILL)
                    }
                });
                let mut away = (angle - heading).rem_euclid(TAU);
                if away > PI {
                    away = TAU - away;
                }
                let ticks = away / (TAU / TICKS as f32);
                let intensity = if ticks < span / 2.0 && progress > 0.15 {
                    progress * 0.5 * (1.0 + (PI * ticks / (span / 2.0)).cos())
                } else {
                    0.0
                };
                let pointed = SHORT + (POINTER - SHORT) / REACH * intensity;
                let length = (SHORT + (LIT - SHORT) * lit).max(pointed);
                let width = TICK + POINTER_BOOST * (intensity / REACH).min(1.0);
                // Merged, the ticks thicken until they overlap into a band.
                let length = length + (18.0 - length) * merge;
                let width = width + (TAU * RING / TICKS as f32 * 1.2 - width) * merge;
                let color = mix(Color::WHITE, animation::accent(1.0), intensity.max(lit));
                let color = mix(color, animation::accent(1.0), merge);
                let reveal = if self.reduced {
                    1.0
                } else {
                    ramp(since, i as f32 * TICK_STAGGER, TICK_REVEAL)
                };
                if reveal <= 0.001 {
                    continue;
                }
                let red = if too_far && progress > 0.0 {
                    (intensity / progress).min(1.0) * (1.0 - merge)
                } else {
                    0.0
                };
                let spot = at.pre_concat(Transform::from_rotate(angle.to_degrees()));
                tick(
                    layer,
                    length * reveal,
                    width,
                    faded(color, reveal),
                    red,
                    spot,
                );
            }
        }
        let soft = if self.reduced {
            0.0
        } else {
            3.0 * merge * ts.sx
        };
        shape::composite(canvas, layer, shown * (1.0 - hand), soft, Some(clip), ts);
        if hand > 0.001 {
            let sharp = done.map_or(0.0, |t| ramp(t, MERGE_AT + MERGE, SHARPEN));
            let soft = if self.reduced {
                0.0
            } else {
                3.0 * (1.0 - sharp) * ts.sx
            };
            layer.fill(Color::TRANSPARENT);
            let color = animation::accent(1.0);
            circle(&mut layer.as_mut(), RING + 11.0, 15.0, color, at);
            shape::composite(canvas, layer, shown * hand, soft, Some(clip), ts);
        }
    }

    /// The preview, what is over it, and the check mark that takes its place.
    #[allow(clippy::too_many_arguments)]
    fn person(
        &mut self,
        canvas: &mut PixmapMut,
        center: (f32, f32),
        size: f32,
        shown: f32,
        clip: &capsule_draw::Path,
        ts: Transform,
        now: Instant,
    ) {
        let done = self
            .done
            .map(|s| now.saturating_duration_since(s).as_secs_f32());
        let leaving = done.map_or(1.0, |t| {
            if self.reduced {
                1.0 - ramp(t, 0.0, 0.15)
            } else {
                1.0 - ramp(t, PREVIEW_OUT_AT, PREVIEW_OUT)
            }
        });
        let seeing = self.seeing.map_or(0.0, |s| {
            if self.reduced {
                1.0
            } else {
                let t = now.saturating_duration_since(s).as_secs_f32();
                ramp(t, CAMERA_DELAY, CAMERA_FADE)
            }
        });
        let across = CAMERA * size;
        let Some(layer) = &mut self.layer else { return };
        if seeing < 1.0 && leaving > 0.0 {
            // A face at rest until the camera has one.
            let side = across * 0.5;
            let square = Rect::new(center.0 - side / 2.0, center.1 - side / 2.0, side, side);
            layer.fill(Color::TRANSPARENT);
            animation::draw(&mut layer.as_mut(), Scan::Still, Duration::ZERO, square, ts);
            let alpha = 0.6 * (1.0 - seeing) * leaving * shown;
            shape::composite(canvas, layer, alpha, 0.0, Some(clip), ts);
        }
        if let Some((_, picture)) = &self.preview {
            let alpha = seeing * leaving;
            let zoom = if self.reduced {
                1.0
            } else {
                0.94 + 0.06 * seeing
            };
            let radius = across * zoom / 2.0;
            if alpha > 0.001 {
                layer.fill(Color::TRANSPARENT);
                let per = 2.0 * radius / picture.width() as f32;
                let mut paint = Paint {
                    anti_alias: true,
                    ..Paint::default()
                };
                paint.shader = Pattern::new(
                    picture.as_ref(),
                    SpreadMode::Pad,
                    FilterQuality::Bilinear,
                    1.0,
                    Transform::from_row(per, 0.0, 0.0, per, center.0 - radius, center.1 - radius),
                );
                if let Some(path) = PathBuilder::from_circle(center.0, center.1, radius) {
                    let mut pixmap = layer.as_mut();
                    pixmap.fill_path(&path, &paint, FillRule::Winding, ts, None);
                }
                let soft = if self.reduced {
                    0.0
                } else {
                    24.0 * (1.0 - alpha) * ts.sx
                };
                shape::composite(canvas, layer, alpha * shown, soft, Some(clip), ts);
            }
        }
        let closer = self
            .state
            .as_ref()
            .is_some_and(|s| s.hint == FaceHint::MoveCloser);
        if closer && done.is_none() && self.release_at.is_none() {
            let t = now.saturating_duration_since(self.hinted).as_secs_f32();
            let hop = if self.reduced {
                0.0
            } else {
                -4.0 * (t * PI / 0.7).sin().abs()
            };
            let at = ts
                .pre_translate(center.0, center.1 + hop)
                .pre_scale(size, size);
            for (offset, color) in [(2.0, faded(Color::BLACK, 0.45)), (0.0, Color::WHITE)] {
                let mut pb = PathBuilder::new();
                for y in [-9.0, 7.0] {
                    pb.move_to(-17.0, y + 8.0);
                    pb.line_to(0.0, y - 7.0);
                    pb.line_to(17.0, y + 8.0);
                }
                stroke(
                    canvas,
                    pb,
                    6.0,
                    faded(color, shown),
                    at.pre_translate(0.0, offset),
                );
            }
        }
        let drawn = done.map_or(0.0, |t| {
            if self.reduced {
                1.0
            } else {
                // Slow at both ends.
                ramp(t, CHECK_AT, CHECK_DRAW)
            }
        });
        if drawn > 0.0 {
            // 88 by 74 on the full ring, with a 10 wide line.
            let at = ts
                .pre_translate(center.0, center.1 + 4.0 * size)
                .pre_scale(size, size)
                .pre_translate(-44.0, -37.0);
            let points = [(14.1_f32, 38.5_f32), (35.2, 57.7), (75.7, 16.3)];
            let first = (points[1].0 - points[0].0).hypot(points[1].1 - points[0].1);
            let second = (points[2].0 - points[1].0).hypot(points[2].1 - points[1].1);
            let length = drawn * (first + second);
            let along = |a: (f32, f32), b: (f32, f32), t: f32| {
                (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
            };
            let mut pb = PathBuilder::new();
            pb.move_to(points[0].0, points[0].1);
            let end = along(points[0], points[1], (length / first).min(1.0));
            pb.line_to(end.0, end.1);
            if length > first {
                let end = along(points[1], points[2], (length - first) / second);
                pb.line_to(end.0, end.1);
            }
            let alpha = if self.reduced {
                done.map_or(0.0, |t| ramp(t, 0.0, 0.15))
            } else {
                1.0
            };
            stroke(canvas, pb, 10.0, animation::accent(alpha * shown), at);
        }
    }
}

/// The camera's picture as something to paint with.
fn picture(preview: &Preview) -> Option<Pixmap> {
    let side = preview.side;
    let pixels = (side as usize).checked_mul(side as usize)?;
    if side == 0 || preview.rgb.len() != pixels.checked_mul(3)? {
        return None;
    }
    let rgba = preview
        .rgb
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    Pixmap::from_vec(rgba, IntSize::from_wh(side, side)?)
}

fn stroke(canvas: &mut PixmapMut, pb: PathBuilder, width: f32, color: Color, ts: Transform) {
    let Some(path) = pb.finish() else { return };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Stroke::default()
    };
    canvas.stroke_path(&path, &paint, &stroke, ts, None);
}

/// A circle around the origin.
fn circle(canvas: &mut PixmapMut, radius: f32, width: f32, color: Color, ts: Transform) {
    let mut pb = PathBuilder::new();
    pb.push_circle(0.0, 0.0, radius);
    stroke(canvas, pb, width, color, ts);
}

/// A capsule standing on the ring at twelve o'clock, `red` toward its tip.
fn tick(layer: &mut Pixmap, length: f32, width: f32, color: Color, red: f32, ts: Transform) {
    let width = width.min(length).max(0.1);
    let (inner, outer) = (-RING - width / 2.0, -RING - length + width / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(0.0, inner);
    pb.line_to(0.0, outer.min(inner - 0.01));
    let Some(path) = pb.finish() else { return };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(color);
    if red > 0.01 {
        let tip = mix(color, Color::from_rgba8(0xff, 0x45, 0x3a, 255), red);
        let stops = vec![GradientStop::new(0.45, color), GradientStop::new(0.8, tip)];
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(0.0, -RING),
            Point::from_xy(0.0, -RING - length),
            stops,
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            paint.shader = shader;
        }
    }
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    layer.as_mut().stroke_path(&path, &paint, &stroke, ts, None);
}
