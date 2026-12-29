// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The card that asks whether `sudo` may have the person's face: the command,
//! two buttons, and then the same scan as on the lock screen.

use crate::face::Silhouette;
use crate::scene::{Stage, TOP};
use crate::spring::Spring;
use crate::tween::Tween;
use crate::Action;
use capsule_core::{
    Canvas, NextFrame, PointerEvent, Rect, SudoAsk, SudoStep, WINDOW_HEIGHT, WINDOW_WIDTH,
};
use capsule_draw::{
    animation::{self, Scan},
    glyph::{self, Glyph},
    shape,
    text::{Style, TextEngine},
    Color, Pixmap, PixmapMut, Transform,
};
use std::time::{Duration, Instant};

const WIDTH: f32 = 309.0;
const RADIUS: f32 = 33.0;
/// With buttons under the text, and without.
const ASKING: f32 = 132.0;
const ANSWERED: f32 = 88.0;
/// The buttons' round ends are concentric with the card's corners, as on the
/// home card.
const INSET: f32 = 15.0;
const BUTTON: f32 = 36.0;
const GAP: f32 = 8.0;
/// The picture on the left, and the column of text beside it.
const PICTURE: (f32, f32) = (44.0, 44.0);
const SIDE: f32 = 52.0;
const LEFT: f32 = 84.0;
const COLUMN: f32 = WIDTH - LEFT - 18.0;
const TITLE_Y: f32 = 28.0;
const FIRST_LINE: f32 = 49.0;
const LINE: f32 = 16.0;

/// The card opens under the pointer, so a click that was on its way somewhere
/// else must not press anything.
const DEAF: Duration = Duration::from_millis(500);
const SUCCESS_HOLD: Duration = Duration::from_millis(1700);
const FAILURE_HOLD: Duration = Duration::from_secs(4);
const COLLAPSE: Duration = Duration::from_millis(700);
const OPEN: (f32, f32) = (0.42, 0.8);
const CLOSE: (f32, f32) = (0.38, 0.9);

/// Breathing while it looks, as on the lock screen.
const BREATH: f32 = 0.9;
const WRONG_PLACE: &str = "Type your password in the terminal";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Button {
    Password,
    Allow,
}

pub(crate) struct Card {
    ask: Option<SudoAsk>,
    active: bool,
    stage: Stage,
    reduced: bool,
    width: Spring,
    height: Spring,
    shown: Tween,
    /// Of what the current step shows.
    words: Tween,
    /// When the current step came up.
    since: Instant,
    hold_until: Option<Instant>,
    release_at: Option<Instant>,
    stepped: Instant,
    hover: Option<Button>,
    pressed: Option<Button>,
    /// Allow was clicked, and the scan has not begun yet.
    allowed: bool,
    stale: bool,
    /// The command, cut into the lines that fit.
    lines: Option<Vec<String>>,
    layer: Option<Pixmap>,
}

impl Card {
    pub fn new(now: Instant) -> Self {
        let clear = Tween::new(0.0, now);
        Self {
            ask: None,
            active: false,
            stage: Stage::default(),
            reduced: false,
            width: Spring::new(0.0),
            height: Spring::new(0.0),
            shown: clear,
            words: clear,
            since: now,
            hold_until: None,
            release_at: None,
            stepped: now,
            hover: None,
            pressed: None,
            allowed: false,
            stale: false,
            lines: None,
            layer: None,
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
        ask: Option<SudoAsk>,
        stage: Stage,
        from: (f32, f32),
        reduced: bool,
        now: Instant,
    ) {
        self.advance(now);
        self.stage = stage;
        self.reduced = reduced;
        let Some(ask) = ask else {
            // A result plays out first, and closes by itself.
            if self.active && self.release_at.is_none() && self.hold_until.is_none() {
                self.close(now);
            }
            return;
        };
        if self.ask.as_ref() == Some(&ask) && self.release_at.is_none() && self.active {
            return;
        }
        let result = matches!(ask.step, SudoStep::Allowed | SudoStep::Failed);
        // Told again about a result that has already been shown.
        if result && self.ask.as_ref() == Some(&ask) {
            return;
        }
        if !self.active {
            *self = Self {
                width: Spring::new(from.0),
                height: Spring::new(from.1),
                stage,
                reduced,
                layer: self.layer.take(),
                ..Self::new(now)
            };
        }
        if !self.active || self.release_at.is_some() {
            self.shown
                .aim(1.0, now, 60, if reduced { 150 } else { 400 });
        }
        self.active = true;
        self.release_at = None;
        self.hover = None;
        self.pressed = None;
        self.allowed = false;
        self.stale = true;
        self.since = now;
        self.words = Tween::new(0.0, now);
        self.words.aim(1.0, now, 0, if reduced { 150 } else { 200 });
        self.hold_until = match ask.step {
            SudoStep::Allowed => Some(now + SUCCESS_HOLD),
            SudoStep::Failed => Some(now + FAILURE_HOLD),
            _ => None,
        };
        if self
            .ask
            .as_ref()
            .is_none_or(|old| old.command != ask.command)
        {
            self.lines = None;
        }
        self.ask = Some(ask);
        self.width.retarget(WIDTH, OPEN.0, OPEN.1);
        self.height.retarget(self.tall(), OPEN.0, OPEN.1);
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
            self.width = Spring::new(WIDTH);
            self.height = Spring::new(self.tall());
        }
    }

    fn step(&self) -> SudoStep {
        self.ask.as_ref().map_or(SudoStep::Asking, |a| a.step)
    }

    /// How far the content moves down to clear the housing.
    fn drop(&self) -> f32 {
        self.stage.notch.map_or(0.0, |n| (n.height - 8.0).max(0.0))
    }

    fn tall(&self) -> f32 {
        let card = match self.step() {
            SudoStep::Asking | SudoStep::Scanning => ASKING,
            SudoStep::Allowed | SudoStep::Failed => ANSWERED,
        };
        (card + self.drop()).min(WINDOW_HEIGHT - TOP)
    }

    fn close(&mut self, at: Instant) {
        self.hover = None;
        self.pressed = None;
        self.hold_until = None;
        self.shown.aim(0.0, at, 0, 120);
        let idle = self.stage.idle();
        self.width.retarget(idle.0, CLOSE.0, CLOSE.1);
        self.height.retarget(idle.1, CLOSE.0, CLOSE.1);
        let wait = if self.reduced {
            Duration::from_millis(150)
        } else {
            COLLAPSE
        };
        self.release_at = Some(at + wait);
    }

    fn snap(&mut self) {
        self.width.snap();
        self.height.snap();
    }

    fn move_to(&mut self, at: Instant) {
        let seconds = at.saturating_duration_since(self.stepped).as_secs_f32();
        self.stepped = self.stepped.max(at);
        self.width.advance(seconds);
        self.height.advance(seconds);
    }

    pub fn advance(&mut self, now: Instant) {
        if let Some(at) = self.hold_until.filter(|t| *t <= now) {
            self.move_to(at);
            self.close(at);
        }
        self.move_to(now);
        if self.release_at.is_some_and(|t| now >= t) {
            self.release_at = None;
            self.active = false;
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

    pub fn hit_region(&self) -> Rect {
        self.body()
    }

    /// The top left corner of the content once the card has its size.
    fn origin(&self) -> (f32, f32) {
        let top = if self.stage.notch.is_some() { 0.0 } else { TOP };
        ((WINDOW_WIDTH - WIDTH) / 2.0, top + self.drop())
    }

    fn buttons(&self) -> impl Iterator<Item = (Button, Rect)> {
        let (x, y) = self.origin();
        let y = y + ASKING - INSET - BUTTON;
        let row = WIDTH - 2.0 * INSET;
        let half = (row - GAP) / 2.0;
        let all = match self.step() {
            SudoStep::Asking => [
                Some((Button::Password, Rect::new(x + INSET, y, half, BUTTON))),
                Some((
                    Button::Allow,
                    Rect::new(x + INSET + half + GAP, y, half, BUTTON),
                )),
            ],
            SudoStep::Scanning => [
                Some((Button::Password, Rect::new(x + INSET, y, row, BUTTON))),
                None,
            ],
            SudoStep::Allowed | SudoStep::Failed => [None, None],
        };
        all.into_iter().flatten()
    }

    fn button_at(&self, x: f32, y: f32) -> Option<Button> {
        if self.release_at.is_some() {
            return None;
        }
        self.buttons()
            .find(|(_, place)| place.contains(x, y))
            .map(|(button, _)| button)
    }

    pub fn pointer(&mut self, event: PointerEvent, now: Instant) -> Option<Action> {
        self.advance(now);
        let before = (self.hover, self.pressed);
        let mut action = None;
        match event {
            PointerEvent::Moved { x, y } => self.hover = self.button_at(x, y),
            PointerEvent::Left => {
                self.hover = None;
                self.pressed = None;
            }
            PointerEvent::Down { x, y } => {
                let deaf = now.saturating_duration_since(self.since) < DEAF;
                self.hover = self.button_at(x, y);
                self.pressed = self.hover.filter(|_| !deaf);
            }
            PointerEvent::Up { x, y } => {
                let pressed = self.pressed.take();
                if pressed.is_some() && pressed == self.button_at(x, y) {
                    action = match pressed {
                        Some(Button::Password) => Some(Action::DeclineSudo),
                        Some(Button::Allow) if !self.allowed => {
                            self.allowed = true;
                            Some(Action::AllowSudo)
                        }
                        _ => None,
                    };
                }
            }
        }
        self.stale |= before != (self.hover, self.pressed);
        action
    }

    pub fn next_frame(&self, now: Instant) -> NextFrame {
        let playing = match self.step() {
            SudoStep::Asking => false,
            SudoStep::Scanning => true,
            SudoStep::Allowed => now < self.since + Scan::Success.length(),
            SudoStep::Failed => now < self.since + Scan::Failure.length(),
        };
        if self.stale
            || !self.width.settled()
            || !self.height.settled()
            || !self.shown.done(now)
            || !self.words.done(now)
            || playing && !self.reduced && self.release_at.is_none()
        {
            return NextFrame::Now;
        }
        match self.release_at.or(self.hold_until) {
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
        let grown = ((body.height - 30.0) / (ANSWERED - 30.0)).clamp(0.0, 1.0);
        let notch = self.stage.notch.is_some();
        let small = if notch { 12.0 } else { 15.0 };
        let silhouette = Silhouette {
            body,
            flare: if notch { 8.0 + 8.0 * grown } else { 0.0 },
            radius: (small + (RADIUS - small) * grown).min(body.width.min(body.height) / 2.0),
        };
        let Some(clip) = silhouette.draw(&mut target, 0.35 * grown, ts) else {
            return;
        };
        let shown = self.shown.value(now);
        let change = self.words.value(now);
        if shown <= 0.001 || change <= 0.001 {
            return;
        }
        if self
            .layer
            .as_ref()
            .is_none_or(|l| l.width() != width || l.height() != height)
        {
            self.layer = Pixmap::new(width, height);
        }
        let step = self.step();
        let (x, y) = self.origin();
        let small_style = Style {
            size: 13.0,
            weight: 500,
            color: Color::from_rgba8(0x98, 0x98, 0x9d, 255),
            tracking: 0.0,
            tabular: false,
        };
        if self.lines.is_none() {
            let command = self.ask.as_ref().map_or("", |a| &a.command);
            self.lines = Some(wrap(text, command, &small_style, COLUMN));
        }
        let buttons: Vec<(Button, Rect)> = self.buttons().collect();
        let (hover, pressed, since) = (self.hover, self.pressed, self.since);
        let reduced = self.reduced;
        let Some(layer) = &mut self.layer else { return };
        layer.fill(Color::TRANSPARENT);
        let mut pixmap = layer.as_mut();

        let center = (x + PICTURE.0, y + PICTURE.1);
        let elapsed = now.saturating_duration_since(since);
        match step {
            SudoStep::Asking => {
                let lock = Glyph::Lock { open: 0.0 };
                glyph::draw(&mut pixmap, lock, center, 2.2, Color::WHITE, ts);
            }
            _ => {
                let (scan, elapsed) = match step {
                    SudoStep::Allowed => (Scan::Success, elapsed),
                    SudoStep::Failed => (Scan::Failure, elapsed),
                    _ => (Scan::Still, Duration::ZERO),
                };
                let elapsed = if reduced { scan.length() } else { elapsed };
                let breath = if step == SudoStep::Scanning && !reduced {
                    let turn = elapsed.as_secs_f32() / BREATH * std::f32::consts::TAU;
                    0.5 - 0.5 * turn.cos()
                } else {
                    0.0
                };
                let side = SIDE * (1.0 - 0.03 * breath);
                let square = Rect::new(center.0 - side / 2.0, center.1 - side / 2.0, side, side);
                animation::draw(&mut pixmap, scan, elapsed, square, ts);
                if breath > 0.0 {
                    let dim = (0.35 * breath * 255.0) as u8;
                    if let Some(path) = shape::continuous_rect(square, 1.0) {
                        shape::fill(&mut pixmap, &path, Color::from_rgba8(0, 0, 0, dim), ts);
                    }
                }
            }
        }

        let title = match step {
            SudoStep::Asking => "Allow sudo?",
            SudoStep::Scanning => "Look at the camera",
            SudoStep::Allowed => "Allowed",
            SudoStep::Failed => "Not Recognized",
        };
        let bold = Style {
            size: 14.5,
            weight: 700,
            color: Color::WHITE,
            tracking: -0.01,
            tabular: false,
        };
        text.draw(&mut pixmap, title, &bold, x + LEFT, y + TITLE_Y, None, ts);
        let lines = if step == SudoStep::Failed {
            wrap(text, WRONG_PLACE, &small_style, COLUMN)
        } else {
            self.lines.clone().unwrap_or_default()
        };
        for (i, line) in lines.iter().enumerate() {
            let at = y + FIRST_LINE + i as f32 * LINE;
            text.draw(&mut pixmap, line, &small_style, x + LEFT, at, None, ts);
        }

        for (button, place) in buttons {
            let held = pressed == Some(button) && hover == Some(button);
            let over = hover == Some(button);
            let (label, back, ink) = match button {
                Button::Password => {
                    let gray = if held {
                        0x52
                    } else if over {
                        0x45
                    } else {
                        0x33
                    };
                    let back = Color::from_rgba8(gray, gray, gray + 3, 255);
                    ("Use Password", back, Color::WHITE)
                }
                Button::Allow => {
                    let strength = if held {
                        0.75
                    } else if over {
                        1.0
                    } else {
                        0.9
                    };
                    ("Allow", animation::accent(strength), Color::BLACK)
                }
            };
            if let Some(path) = shape::continuous_rect(place, BUTTON / 2.0) {
                shape::fill(&mut pixmap, &path, back, ts);
            }
            let style = Style {
                size: 13.5,
                weight: 600,
                color: ink,
                tracking: 0.0,
                tabular: false,
            };
            let (cx, cy) = place.center();
            let left = cx - text.measure(label, &style) / 2.0;
            text.draw(&mut pixmap, label, &style, left, cy, None, ts);
        }

        let blur = if reduced {
            0.0
        } else {
            8.0 * (1.0 - shown) * scale
        };
        shape::composite(&mut target, layer, shown * change, blur, Some(&clip), ts);
    }
}

/// The command in at most two lines. It is another program's text: nothing in it
/// may reorder or hide what is read, and what does not fit ends in an ellipsis.
fn wrap(text: &mut TextEngine, command: &str, style: &Style, room: f32) -> Vec<String> {
    let plain: String = command
        .chars()
        .filter(|c| {
            !matches!(c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}' | '\u{feff}')
        })
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect();
    let mut rest: Vec<char> = plain.trim().chars().collect();
    let mut lines = Vec::new();
    while !rest.is_empty() && lines.len() < 2 {
        let fits = |text: &mut TextEngine, count: usize, tail: &str| {
            let line: String = rest[..count]
                .iter()
                .chain(tail.chars().collect::<Vec<_>>().iter())
                .collect();
            text.measure(&line, style) <= room
        };
        if fits(text, rest.len(), "") {
            lines.push(rest.iter().collect());
            break;
        }
        let last = lines.len() == 1;
        let tail = if last { "\u{2026}" } else { "" };
        let (mut low, mut high) = (1, rest.len());
        while low < high {
            let middle = (low + high).div_ceil(2);
            if fits(text, middle, tail) {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        // Between words, unless one word is longer than a line.
        let cut = if last {
            low
        } else {
            rest[..=low.min(rest.len() - 1)]
                .iter()
                .rposition(|c| *c == ' ')
                .filter(|at| *at > 0)
                .unwrap_or(low)
        };
        let line: String = rest[..cut].iter().collect();
        lines.push(format!("{}{tail}", line.trim_end()));
        rest.drain(..cut);
        while rest.first() == Some(&' ') {
            rest.remove(0);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_command_takes_two_lines_and_stays_inside() {
        let mut text = TextEngine::new();
        let style = Style {
            size: 13.0,
            weight: 500,
            color: Color::WHITE,
            tracking: 0.0,
            tabular: false,
        };
        for command in [
            "apt update".to_string(),
            "apt-get install --yes ".repeat(40),
            "x".repeat(1000),
        ] {
            let lines = wrap(&mut text, &command, &style, COLUMN);
            assert!((1..=2).contains(&lines.len()));
            assert!(lines.iter().all(|l| text.measure(l, &style) <= COLUMN));
            assert_eq!(
                command.len() > 60,
                lines.last().unwrap().ends_with('\u{2026}')
            );
        }
        assert_eq!(
            wrap(&mut text, "rm \u{202e}-rf\n/", &style, COLUMN),
            ["rm -rf /"]
        );
    }
}
