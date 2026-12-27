// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The face unlock as the island shows it on the lock screen: a closed pill
//! that opens while a scan runs, and closes again. While it is up nothing else
//! is drawn, so that nothing private is ever on a locked screen.

use crate::scene::{Stage, TOP};
use crate::spring::Spring;
use crate::tween::Tween;
use crate::Action;
use capsule_core::{Canvas, FaceScan, FaceStyle, NextFrame, PointerEvent, Rect, WINDOW_WIDTH};
use capsule_draw::{
    animation::{self, Scan},
    glyph::{self, Glyph},
    shape, Color, Path, Pixmap, PixmapMut, Transform,
};
use std::time::{Duration, Instant};
use tiny_skia::PathBuilder;

/// How long each result stays open: the animation and a beat to read its end,
/// or long enough to point at it and try again.
const SUCCESS_HOLD: Duration = Duration::from_millis(1700);
const FAILURE_HOLD: Duration = Duration::from_secs(5);
/// Long enough for the closing spring to settle.
const COLLAPSE: Duration = Duration::from_millis(700);

/// The floating pill slides in, and only then opens; it closes, and only then
/// slides away.
const SLIDE: Duration = Duration::from_millis(250);
const EXPAND_DELAY: Duration = Duration::from_millis(160);
const SLIDE_OUT_DELAY: Duration = Duration::from_millis(180);
/// How far above the screen's edge it waits.
const OFFSCREEN: f32 = 20.0;

const OPEN: (f32, f32) = (0.45, 0.75);
const CLOSE: (f32, f32) = (0.45, 1.0);
/// The content settles without the bounce of the shape around it.
const CONTENT: (f32, f32) = (0.45, 0.9);
/// The picture stays tipped back for a moment, so that the swing is seen.
const TILT_DELAY: Duration = Duration::from_millis(100);
const PILL_TILT_DELAY: Duration = Duration::from_millis(130);
const TILT: (f32, f32) = (0.42, 0.9);
/// The picture starts tipping back this long before the shape closes.
const TILT_LEAD: Duration = Duration::from_millis(60);
const PERSPECTIVE: f32 = 300.0;
/// Blur at full tilt, gone by the time the tilt is down to the cutoff.
const TILT_BLUR: f32 = 3.0;
const TILT_BLUR_CUTOFF: f32 = 0.35;

/// Breathing while it looks.
const PULSE_DELAY: Duration = Duration::from_millis(600);
const PULSE_HALF: f32 = 0.4;
const PULSE_HOLD: f32 = 0.05;
const PULSE_SCALE: f32 = 0.97;
const PULSE_OPACITY: f32 = 0.65;
const PULSE_SETTLE: f32 = 0.2;

/// How long after it is asked for the notice crosses its arrow out.
const CROSS_DELAY: Duration = Duration::from_millis(450);

const HOVER_BUMP: f32 = 6.0;
const HIT_PADDING: f32 = 4.0;
/// Full-style content starts this high and drifts into place.
const ENTRY_RISE: f32 = 16.0;
const ENTRY_SCALE: f32 = 0.3;
const ENTRY_BLUR: f32 = 40.0;
const REDUCED_FADE: u64 = 150;

/// The closed pill on a display without a camera housing.
const CLOSED: (f32, f32) = (80.0, 24.0);
const FULL: (f32, f32) = (160.0, 160.0);
const FULL_RADIUS: f32 = 48.0;
/// Beside a housing: the whole panel, and its flare and corner radii.
const NOTCH_FULL: (f32, f32) = (220.0, 200.0);
const MINIMAL: (f32, f32) = (150.0, 40.0);
const MINIMAL_FLANK: f32 = 42.0;
const MINIMAL_DROP: f32 = 12.0;

/// The island's black shape: a floating one, or one that grows out of the
/// screen's edge with its top corners flaring into it.
pub(crate) struct Silhouette {
    pub body: Rect,
    /// Of each top corner beside a housing; zero for a floating shape.
    pub flare: f32,
    pub radius: f32,
}

impl Silhouette {
    /// Paints the shadow, key line and shape, and returns what clips the content.
    pub fn draw(&self, canvas: &mut PixmapMut, shadow: f32, ts: Transform) -> Option<Path> {
        let Rect {
            x,
            y,
            width,
            height,
        } = self.body;
        if width < 2.0 || height < 2.0 {
            return None;
        }
        // A shape on the screen's edge has no top corners to see.
        let above = if self.flare > 0.0 { 120.0 } else { 0.0 };
        if shadow > 0.0 {
            let color = Color::from_rgba8(0, 0, 0, (shadow.min(1.0) * 255.0) as u8);
            shape::shadow(canvas, self.body, self.radius, 0.0, 18.0, color, ts);
        }
        let outline = Rect::new(x, y - above, width, height + above);
        let rim = Rect::new(
            outline.x - 0.5,
            outline.y - 0.5,
            outline.width + 1.0,
            outline.height + 1.0,
        );
        if let Some(path) = shape::continuous_rect(rim, self.radius + 0.5) {
            let line = Color::from_rgba8(255, 255, 255, 20);
            shape::fill(canvas, &path, line, ts);
        }
        let path = shape::continuous_rect(outline, self.radius)?;
        shape::fill(canvas, &path, Color::BLACK, ts);
        let f = self.flare;
        for (edge, out) in [(x, -1.0), (x + width, 1.0)] {
            let mut pb = PathBuilder::new();
            pb.move_to(edge + out * f, y);
            pb.quad_to(edge, y, edge, y + f);
            pb.line_to(edge, y);
            pb.close();
            if let Some(wedge) = pb.finish() {
                shape::fill(canvas, &wedge, Color::BLACK, ts);
            }
        }
        Some(path)
    }
}

pub(crate) struct Face {
    /// What was asked for last.
    asked: FaceScan,
    /// What is on the screen, which lags while a success plays out.
    shown: FaceScan,
    style: FaceStyle,
    stage: Stage,
    reduced: bool,
    /// The island is the face unlock's.
    active: bool,
    open: bool,
    width: Spring,
    height: Spring,
    content: Spring,
    /// 1 is tipped back, 0 flat.
    depth: Spring,
    /// The minimal style's padlock, 0 closed.
    lock: Spring,
    /// The notice is on the island: scanning is paused in this place.
    notice: bool,
    /// How much of the notice's arrow is struck through.
    cross: Spring,
    cross_at: Option<Instant>,
    /// 0 above the screen, 1 in place.
    slide: Tween,
    bump: Tween,
    /// Stands in for every movement when motion is reduced.
    veil: Tween,
    presence: Tween,
    media: Scan,
    media_since: Instant,
    pulse_from: Option<Instant>,
    /// How dim the pulse was when the scan ended, and when that was.
    pulse_left: Option<(f32, Instant)>,

    expand_at: Option<Instant>,
    tilt_at: Option<Instant>,
    hold_until: Option<Instant>,
    collapse_at: Option<Instant>,
    rest_at: Option<Instant>,
    slide_out_at: Option<Instant>,
    release_at: Option<Instant>,

    inside: bool,
    /// Told something new since the last frame.
    stale: bool,
    stepped: Instant,
    layer: Option<Pixmap>,
    picture: Option<Pixmap>,
}

impl Face {
    pub fn new(now: Instant) -> Self {
        let clear = Tween::new(0.0, now);
        Self {
            asked: FaceScan::Hidden,
            shown: FaceScan::Hidden,
            style: FaceStyle::default(),
            stage: Stage::default(),
            reduced: false,
            active: false,
            open: false,
            width: Spring::new(CLOSED.0),
            height: Spring::new(CLOSED.1),
            content: Spring::new(0.0),
            depth: Spring::new(1.0),
            lock: Spring::new(0.0),
            notice: false,
            cross: Spring::new(0.0),
            cross_at: None,
            slide: clear,
            bump: clear,
            veil: clear,
            presence: clear,
            media: Scan::Still,
            media_since: now,
            pulse_from: None,
            pulse_left: None,
            expand_at: None,
            tilt_at: None,
            hold_until: None,
            collapse_at: None,
            rest_at: None,
            slide_out_at: None,
            release_at: None,
            inside: false,
            stale: false,
            stepped: now,
            layer: None,
            picture: None,
        }
    }

    pub fn owns(&self) -> bool {
        self.active
    }

    /// The size to carry on from when the island is given back.
    pub fn size(&self) -> (f32, f32) {
        match self.stage.notch {
            Some(_) => (self.width.value, self.height.value),
            None => (0.0, 0.0),
        }
    }

    /// Takes on a scan's state. `from` is the island's size right now.
    pub fn set(
        &mut self,
        scan: FaceScan,
        style: FaceStyle,
        stage: Stage,
        from: (f32, f32),
        reduced: bool,
        now: Instant,
    ) {
        self.advance(now);
        self.stage = stage;
        self.reduced = reduced;
        if scan == self.asked && (self.active || scan == FaceScan::Hidden) {
            return;
        }
        self.asked = scan;
        self.stale = true;
        // A success that is playing is not interrupted; what was asked for in
        // the meantime follows it.
        if self.shown == FaceScan::Unlocked
            && self.hold_until.is_some()
            && scan != FaceScan::Unlocked
        {
            return;
        }
        if !self.active {
            if scan == FaceScan::Hidden {
                return;
            }
            self.style = style;
            self.arrive(from, now);
        } else if scan != FaceScan::Hidden {
            // A scan keeps the style it began with.
            if matches!(
                scan,
                FaceScan::Scanning | FaceScan::Waiting | FaceScan::Away
            ) {
                self.style = style;
            }
        }
        // A hidden scan shows nothing. The notice shows all the same, and
        // closes as it does otherwise.
        let looks = matches!(
            scan,
            FaceScan::Scanning | FaceScan::Unlocked | FaceScan::Failed
        );
        if self.style == FaceStyle::Hidden && scan != FaceScan::Away && (!self.notice || looks) {
            self.notice = false;
            self.expand_at = None;
            self.cross_at = None;
            self.collapse_at = None;
            self.rest_at = None;
            self.slide_out_at = None;
            self.release_at = None;
            self.shown = scan;
            self.open = false;
            self.hold_until = None;
            self.active = scan != FaceScan::Hidden;
            return;
        }
        match scan {
            FaceScan::Hidden => self.leave(now),
            FaceScan::Waiting => {
                self.stay(now);
                self.shown = scan;
                self.close(now);
            }
            FaceScan::Scanning => self.start_scan(now),
            FaceScan::Away => self.start_notice(now),
            FaceScan::Unlocked | FaceScan::Failed => {
                self.settle_pulse(now);
                self.notice = false;
                self.cross_at = None;
                self.shown = scan;
                self.open_up(now);
                let won = scan == FaceScan::Unlocked;
                self.media = if won { Scan::Success } else { Scan::Failure };
                self.media_since = now;
                self.hold_until = Some(now + if won { SUCCESS_HOLD } else { FAILURE_HOLD });
                self.lock.retarget(if won { 1.0 } else { 0.0 }, 0.4, 1.0);
            }
        }
        self.still();
    }

    /// Stays until something else is asked for.
    fn start_notice(&mut self, now: Instant) {
        self.settle_pulse(now);
        self.shown = FaceScan::Away;
        self.media = Scan::Still;
        self.hold_until = None;
        self.notice = true;
        self.cross = Spring::new(0.0);
        // The shape may have to change from another layout's.
        self.open = false;
        self.open_up(now);
        let lead = match self.stage.notch {
            None => EXPAND_DELAY,
            Some(_) => Duration::ZERO,
        };
        self.cross_at = Some(now + lead + CROSS_DELAY);
    }

    fn start_scan(&mut self, now: Instant) {
        self.notice = false;
        self.cross_at = None;
        self.shown = FaceScan::Scanning;
        self.media = Scan::Still;
        self.hold_until = None;
        self.open_up(now);
        // The floating pill has to open first.
        let lead = match self.stage.notch {
            None => EXPAND_DELAY,
            Some(_) => Duration::ZERO,
        };
        self.pulse_from = Some(now + lead + PULSE_DELAY);
        self.pulse_left = None;
        self.lock.retarget(0.0, 0.4, 1.0);
    }

    /// Another display, or a change to the motion setting.
    pub fn place(&mut self, stage: Stage, reduced: bool) {
        if self.stage == stage && self.reduced == reduced {
            return;
        }
        self.stage = stage;
        self.reduced = reduced;
        let (w, h) = if self.open {
            self.open_size()
        } else {
            self.closed()
        };
        self.width = Spring::new(w);
        self.height = Spring::new(h);
    }

    fn arrive(&mut self, from: (f32, f32), now: Instant) {
        let closed = self.closed();
        let start = match self.stage.notch {
            Some(_) => from,
            None => closed,
        };
        self.active = true;
        self.open = false;
        self.inside = false;
        self.shown = FaceScan::Waiting;
        self.width = Spring::new(start.0);
        self.height = Spring::new(start.1);
        self.width.retarget(closed.0, CLOSE.0, CLOSE.1);
        self.height.retarget(closed.1, CLOSE.0, CLOSE.1);
        self.content = Spring::new(0.0);
        self.depth = Spring::new(1.0);
        self.lock = Spring::new(0.0);
        self.notice = false;
        self.cross = Spring::new(0.0);
        self.cross_at = None;
        self.media = Scan::Still;
        self.slide = Tween::new(0.0, now);
        self.bump = Tween::new(0.0, now);
        self.veil = Tween::new(0.0, now);
        self.presence = Tween::new(0.0, now);
        self.stay(now);
    }

    /// Cancels a departure, and comes into place if it is not there.
    fn stay(&mut self, now: Instant) {
        self.slide_out_at = None;
        self.release_at = None;
        if self.reduced {
            self.slide = Tween::new(1.0, now);
            self.presence.aim(1.0, now, 0, REDUCED_FADE);
        } else {
            self.presence = Tween::new(1.0, now);
            self.slide.aim(1.0, now, 0, SLIDE.as_millis() as u64);
        }
    }

    fn open_up(&mut self, now: Instant) {
        let entering = self.stage.notch.is_none() && self.slide.value(now) < 0.5;
        self.stay(now);
        self.collapse_at = None;
        self.rest_at = None;
        if !self.open {
            self.open = true;
            let wait = if entering && !self.reduced {
                EXPAND_DELAY
            } else {
                Duration::ZERO
            };
            self.expand_at = Some(now + wait);
        }
    }

    fn close(&mut self, now: Instant) {
        self.hold_until = None;
        self.expand_at = None;
        self.tilt_at = None;
        self.cross_at = None;
        self.settle_pulse(now);
        if !self.open {
            return;
        }
        self.open = false;
        let mut lead = Duration::ZERO;
        if self.reduced {
            self.veil.aim(0.0, now, 0, REDUCED_FADE);
            lead = Duration::from_millis(REDUCED_FADE);
        } else if self.layout() == FaceStyle::Full {
            self.depth.retarget(1.0, CLOSE.0, CLOSE.1);
            lead = TILT_LEAD;
        }
        self.collapse_at = Some(now + lead);
        // With nothing to leave behind, the notice's pill goes as it came.
        if self.style == FaceStyle::Hidden {
            if self.reduced {
                self.presence.aim(0.0, now, REDUCED_FADE, REDUCED_FADE);
            } else if self.stage.notch.is_none() {
                self.slide_out_at = Some(now + lead + SLIDE_OUT_DELAY);
            }
        }
    }

    /// Closes, slides away, and gives the island back.
    fn leave(&mut self, now: Instant) {
        self.close(now);
        self.shown = FaceScan::Hidden;
        let closing = self.collapse_at;
        match self.stage.notch {
            _ if self.reduced => {
                let start = closing.unwrap_or(now);
                let delay = start.saturating_duration_since(now).as_millis() as u64;
                self.presence.aim(0.0, now, delay, REDUCED_FADE);
                self.release_at = Some(start + Duration::from_millis(REDUCED_FADE));
            }
            Some(_) => {
                self.release_at = Some(closing.map_or(now, |at| at + COLLAPSE));
            }
            None => {
                let at = closing.map_or(now, |at| at + SLIDE_OUT_DELAY);
                self.slide_out_at = Some(at);
                self.release_at = Some(at + SLIDE);
            }
        }
    }

    fn settle_pulse(&mut self, now: Instant) {
        if self.pulse_from.is_some() {
            self.pulse_left = Some((self.pulse(now), now));
            self.pulse_from = None;
        }
    }

    /// With reduced motion nothing travels: sizes snap and the picture is flat.
    fn still(&mut self) {
        if self.reduced {
            for spring in [
                &mut self.width,
                &mut self.height,
                &mut self.content,
                &mut self.lock,
                &mut self.cross,
            ] {
                spring.snap();
            }
            self.depth = Spring::new(0.0);
        }
    }

    fn springs(&mut self) -> [&mut Spring; 6] {
        [
            &mut self.width,
            &mut self.height,
            &mut self.content,
            &mut self.depth,
            &mut self.lock,
            &mut self.cross,
        ]
    }

    fn move_to(&mut self, at: Instant) {
        let seconds = at.saturating_duration_since(self.stepped).as_secs_f32();
        self.stepped = self.stepped.max(at);
        for spring in self.springs() {
            spring.advance(seconds);
        }
    }

    fn deadlines(&self) -> [Option<Instant>; 8] {
        [
            self.expand_at,
            self.tilt_at,
            self.cross_at,
            self.hold_until,
            self.collapse_at,
            self.rest_at,
            self.slide_out_at,
            self.release_at,
        ]
    }

    /// Runs everything that has come due, each at its own moment.
    pub fn advance(&mut self, now: Instant) {
        while self.active {
            let Some(at) = self
                .deadlines()
                .into_iter()
                .flatten()
                .min()
                .filter(|at| *at <= now)
            else {
                break;
            };
            self.move_to(at);
            self.event(at);
            self.still();
        }
        self.move_to(now);
    }

    fn event(&mut self, at: Instant) {
        let due = |deadline: &mut Option<Instant>| {
            let due = deadline.is_some_and(|d| d <= at);
            if due {
                *deadline = None;
            }
            due
        };
        if due(&mut self.expand_at) {
            let (w, h) = self.open_size();
            self.width.retarget(w, OPEN.0, OPEN.1);
            self.height.retarget(h, OPEN.0, OPEN.1);
            self.content.retarget(1.0, CONTENT.0, CONTENT.1);
            self.veil.aim(1.0, at, 0, REDUCED_FADE);
            self.tilt_at = Some(
                at + match self.stage.notch {
                    None => PILL_TILT_DELAY,
                    Some(_) => TILT_DELAY,
                },
            );
        } else if due(&mut self.tilt_at) {
            self.depth.retarget(0.0, TILT.0, TILT.1);
        } else if due(&mut self.cross_at) {
            self.cross.retarget(1.0, 0.4, 1.0);
        } else if due(&mut self.hold_until) {
            // What was asked for during the success happens now.
            match self.asked {
                FaceScan::Hidden => self.leave(at),
                // Locked again while the success was still playing.
                FaceScan::Scanning => self.start_scan(at),
                FaceScan::Away => self.start_notice(at),
                _ => self.close(at),
            }
        } else if due(&mut self.collapse_at) {
            let (w, h) = self.closed();
            self.width.retarget(w, CLOSE.0, CLOSE.1);
            self.height.retarget(h, CLOSE.0, CLOSE.1);
            self.content.retarget(0.0, CLOSE.0, CLOSE.1);
            self.bump.aim(0.0, at, 0, 180);
            self.rest_at = Some(at + COLLAPSE);
        } else if due(&mut self.rest_at) {
            self.media = Scan::Still;
            self.notice = false;
            self.cross = Spring::new(0.0);
            self.lock = Spring::new(0.0);
            self.depth = Spring::new(1.0);
        } else if due(&mut self.slide_out_at) {
            self.slide.aim(0.0, at, 0, SLIDE.as_millis() as u64);
        } else if due(&mut self.release_at) {
            self.active = false;
        }
    }

    pub fn pointer(&mut self, event: PointerEvent, now: Instant) -> Option<Action> {
        self.advance(now);
        let inside = match event {
            PointerEvent::Moved { x, y }
            | PointerEvent::Down { x, y }
            | PointerEvent::Up { x, y } => self.hit_region().contains(x, y),
            PointerEvent::Left => false,
        };
        let entered = inside && !self.inside;
        self.inside = inside;
        if !self.reduced {
            let bump = if inside && self.open { HOVER_BUMP } else { 0.0 };
            self.bump.aim(bump, now, 0, 180);
        }
        let asks = matches!(self.asked, FaceScan::Waiting | FaceScan::Failed);
        (entered && asks).then_some(Action::ScanFace)
    }

    /// A hidden scan leaves nothing on the island, not even to point at.
    fn unseen(&self) -> bool {
        self.style == FaceStyle::Hidden && !self.notice
    }

    /// The notice is always the small one.
    fn layout(&self) -> FaceStyle {
        if self.notice {
            FaceStyle::Minimal
        } else {
            self.style
        }
    }

    pub fn hit_region(&self) -> Rect {
        if self.unseen() {
            return Rect::default();
        }
        // While closing, stay large until the shape has arrived.
        let size = |s: &Spring| {
            if s.settled() {
                s.target
            } else {
                s.target.max(s.value)
            }
        };
        let (width, height) = (size(&self.width), size(&self.height));
        let top = if self.stage.notch.is_some() { 0.0 } else { TOP };
        Rect::new(
            (WINDOW_WIDTH - width) / 2.0 - HIT_PADDING,
            top - HIT_PADDING,
            width + 2.0 * HIT_PADDING,
            height + 2.0 * HIT_PADDING,
        )
    }

    pub fn next_frame(&self, now: Instant) -> NextFrame {
        if self.unseen() {
            return NextFrame::Idle;
        }
        let springs = [
            &self.width,
            &self.height,
            &self.content,
            &self.depth,
            &self.lock,
            &self.cross,
        ];
        let tweens = [&self.slide, &self.bump, &self.veil, &self.presence];
        let playing = self.media != Scan::Still
            && !self.reduced
            && now < self.media_since + self.media.length();
        let breathing = !self.reduced && self.pulse_from.is_some_and(|t| t <= now);
        let settling = self
            .pulse_left
            .is_some_and(|(d, t)| d > 0.0 && (now - t).as_secs_f32() < PULSE_SETTLE);
        if self.stale
            || springs.iter().any(|s| !s.settled())
            || tweens.iter().any(|t| !t.done(now))
            || playing
            || breathing
            || settling
        {
            return NextFrame::Now;
        }
        let pulse = self.pulse_from.filter(|_| !self.reduced);
        match self.deadlines().into_iter().chain([pulse]).flatten().min() {
            None => NextFrame::Idle,
            Some(at) if at <= now => NextFrame::Now,
            Some(at) => NextFrame::At(at),
        }
    }

    /// How far into the dim end of a breath, 0 to 1.
    fn pulse(&self, now: Instant) -> f32 {
        if self.reduced {
            return 0.0;
        }
        if let Some((from, at)) = self.pulse_left {
            let t = now.saturating_duration_since(at).as_secs_f32() / PULSE_SETTLE;
            return from * (1.0 - t.min(1.0)).powi(2);
        }
        let Some(since) = self.pulse_from.filter(|t| *t <= now) else {
            return 0.0;
        };
        let half = PULSE_HALF + PULSE_HOLD;
        let t = (now - since).as_secs_f32() % (2.0 * half);
        let ease = |t: f32| {
            let t = (t / PULSE_HALF).min(1.0);
            t * t * (3.0 - 2.0 * t)
        };
        if t < half {
            ease(t)
        } else {
            1.0 - ease(t - half)
        }
    }

    fn closed(&self) -> (f32, f32) {
        self.stage.notch.map_or(CLOSED, |n| (n.width, n.height))
    }

    fn open_size(&self) -> (f32, f32) {
        match (self.layout(), self.stage.notch) {
            (FaceStyle::Minimal, None) => MINIMAL,
            (FaceStyle::Minimal, Some(n)) => {
                (n.width + 2.0 * MINIMAL_FLANK, n.height + MINIMAL_DROP)
            }
            (_, None) => FULL,
            (_, Some(n)) => (NOTCH_FULL.0.max(n.width + 24.0), NOTCH_FULL.1),
        }
    }

    /// The open shape's flare and bottom radius, or its corner radius.
    fn open_corners(&self) -> (f32, f32) {
        match (self.layout(), self.stage.notch) {
            (FaceStyle::Minimal, None) => (0.0, MINIMAL.1 / 2.0),
            (FaceStyle::Minimal, Some(_)) => (12.0, 22.0),
            (_, None) => (0.0, FULL_RADIUS),
            (_, Some(_)) => (16.0, 60.0),
        }
    }

    pub fn draw(&mut self, canvas: &mut Canvas<'_>, now: Instant) {
        self.advance(now);
        self.stale = false;
        canvas.pixels.fill(0);
        if !self.active || self.unseen() {
            return;
        }
        let (width, height, scale) = (canvas.width, canvas.height, canvas.scale);
        let Some(mut target) = PixmapMut::from_bytes(canvas.pixels, width, height) else {
            return;
        };
        let ts = Transform::from_scale(scale, scale);
        let presence = self.presence.value(now);
        let bump = self.bump.value(now);
        let size = (self.width.value + bump, self.height.value + bump);
        let (closed, open) = (self.closed(), self.open_size());
        let grown = ((self.height.value - closed.1) / (open.1 - closed.1).max(1.0)).clamp(0.0, 1.0);
        let lerp = |a: f32, b: f32| a + (b - a) * grown;
        let (flare, corner) = self.open_corners();
        let (y, flare, radius) = match self.stage.notch {
            Some(_) => (0.0, lerp(8.0, flare), lerp(12.0, corner)),
            None => {
                let above = -(closed.1 + OFFSCREEN);
                let y = above + (TOP - above) * self.slide.value(now);
                (y, 0.0, lerp(closed.1 / 2.0, corner))
            }
        };
        let body = Rect::new((WINDOW_WIDTH - size.0) / 2.0, y, size.0, size.1);
        let silhouette = Silhouette {
            body,
            flare,
            radius: radius.min(size.0.min(size.1) / 2.0),
        };
        let content = self.content.value;
        let shadow = if self.inside { 0.55 } else { 0.3 } * content.clamp(0.0, 1.0);
        let Some(clip) = silhouette.draw(&mut target, shadow * presence, ts) else {
            return;
        };
        let (opacity, zoom, rise, blur) = if self.reduced {
            (self.veil.value(now), 1.0, 0.0, 0.0)
        } else {
            let c = content.clamp(0.0, 1.0);
            let rise = if self.style == FaceStyle::Full {
                ENTRY_RISE * (1.0 - c)
            } else {
                0.0
            };
            (
                c,
                ENTRY_SCALE + (1.0 - ENTRY_SCALE) * content,
                rise,
                ENTRY_BLUR * (1.0 - c),
            )
        };
        let opacity = opacity * presence;
        if opacity <= 0.001 {
            return;
        }
        if self
            .layer
            .as_ref()
            .is_none_or(|l| l.width() != width || l.height() != height)
        {
            self.layer = Pixmap::new(width, height);
        }
        // Laid out at the settled size, so that nothing rides the spring's
        // overshoot; the shape clips it instead.
        let settled = if self.inside && !self.reduced {
            HOVER_BUMP
        } else {
            0.0
        };
        let flare = self.open_corners().0;
        let frame = Rect::new(
            (WINDOW_WIDTH - open.0 - settled) / 2.0 - flare,
            y,
            open.0 + settled + 2.0 * flare,
            open.1 + settled,
        );
        // Where a point of the layout lands while the content is on its way.
        let (cx, cy) = frame.center();
        let place = |x: f32, y: f32| (cx + (x - cx) * zoom, cy + (y - cy) * zoom - rise);
        let elapsed = if self.reduced {
            self.media.length()
        } else {
            now.saturating_duration_since(self.media_since)
        };
        let pulse = self.pulse(now);
        let dim = 1.0 - (1.0 - PULSE_OPACITY) * pulse;
        let shrink = 1.0 - (1.0 - PULSE_SCALE) * pulse;
        let blur = blur * scale;
        let media = self.media;
        if self.layout() == FaceStyle::Minimal {
            let notch = self.stage.notch.is_some();
            let edge = 4.0 + flare;
            let (slot, inset, icon) = if notch {
                (40.0, 11.0, 16.0 / 14.0)
            } else {
                (34.0, 8.0, 1.0)
            };
            if self.notice {
                let crossed = self.cross.value;
                let mark = place(frame.x + edge + 2.0 + slot / 2.0, cy);
                let arrow = place(frame.x + frame.width - edge - slot / 2.0, cy);
                let size = icon * zoom;
                let Some(layer) = &mut self.layer else { return };
                layer.fill(Color::TRANSPARENT);
                let mut picture = layer.as_mut();
                glyph::draw(&mut picture, Glyph::Pill, mark, size, Color::WHITE, ts);
                let location = Glyph::Location { crossed };
                glyph::draw(&mut picture, location, arrow, size, Color::WHITE, ts);
                shape::composite(&mut target, layer, opacity, blur, Some(&clip), ts);
                return;
            }
            let open = self.lock.value;
            let at = place(frame.x + edge + slot / 2.0, cy);
            let Some(layer) = &mut self.layer else { return };
            layer.fill(Color::TRANSPARENT);
            let lock = Glyph::Lock { open };
            glyph::draw(&mut layer.as_mut(), lock, at, icon * zoom, Color::WHITE, ts);
            shape::composite(&mut target, layer, opacity, blur, Some(&clip), ts);
            let side = slot.min(frame.height - 2.0 * inset) * zoom * shrink;
            let (x, y) = place(frame.x + frame.width - edge - 4.0 - slot / 2.0, cy);
            let square = Rect::new(x - side / 2.0, y - side / 2.0, side, side);
            layer.fill(Color::TRANSPARENT);
            animation::draw(&mut layer.as_mut(), media, elapsed, square, ts);
            shape::composite(&mut target, layer, opacity * dim, blur, Some(&clip), ts);
            return;
        }
        let (top, sides, bottom) = if self.stage.notch.is_some() {
            (26.0, 40.0, 30.0)
        } else {
            (28.0, 28.0, 28.0)
        };
        let room = (frame.width - 2.0 * sides, frame.height - top - bottom);
        let side = room.0.min(room.1) * zoom * shrink;
        let (x, y) = place(cx, frame.y + top + room.1 / 2.0);
        let square = Rect::new(x - side / 2.0, y - side / 2.0, side, side);
        let depth = self.depth.value.clamp(0.0, 1.0);
        let Some(layer) = &mut self.layer else { return };
        layer.fill(Color::TRANSPARENT);
        let mut soft = 0.0;
        if depth > 0.001 {
            let pixels = (side * scale).round().max(1.0) as u32;
            if self.picture.as_ref().is_none_or(|p| p.width() != pixels) {
                self.picture = Pixmap::new(pixels, pixels);
            }
            if let Some(picture) = &mut self.picture {
                picture.fill(Color::TRANSPARENT);
                let whole = Rect::new(0.0, 0.0, pixels as f32, pixels as f32);
                let still = Transform::identity();
                animation::draw(&mut picture.as_mut(), media, elapsed, whole, still);
                let at = (square.x * scale, square.y * scale);
                let distance = PERSPECTIVE * scale * zoom;
                animation::tilt(&mut layer.as_mut(), picture, at, depth, distance);
            }
            let past = (depth - TILT_BLUR_CUTOFF) / (1.0 - TILT_BLUR_CUTOFF);
            soft = TILT_BLUR * past.max(0.0) * scale;
        } else {
            animation::draw(&mut layer.as_mut(), media, elapsed, square, ts);
        }
        let blur = blur.max(soft);
        shape::composite(&mut target, layer, opacity * dim, blur, Some(&clip), ts);
    }
}
