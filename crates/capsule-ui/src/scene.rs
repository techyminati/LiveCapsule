// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Layout and drawing. Takes a finished description of one frame.

use crate::model::Alert;
use capsule_core::{Canvas, Meeting, Notch, NowPlaying, OutputKind, Rect, Volume, WINDOW_WIDTH};
use capsule_draw::{
    artwork::Artwork,
    glyph::{self, Glyph},
    shape,
    text::{Clip, Style, TextEngine},
    waveform, Color, Path, Pixmap, PixmapMut, Transform,
};
use tiny_skia::{FillRule, GradientStop, Paint, PathBuilder, Point, RadialGradient, SpreadMode};

pub const TOP: f32 = 6.0;
pub const EXPANDED: (f32, f32) = (309.0, 164.0);
const EXPANDED_RADIUS: f32 = 33.0;

/// Transport glyph centers from the card's top-left corner.
pub const PREVIOUS: (f32, f32) = (73.0, 131.0);
pub const TOGGLE: (f32, f32) = (154.0, 131.0);
pub const NEXT: (f32, f32) = (235.0, 131.0);
pub const PROGRESS_LEFT: f32 = 51.0;
pub const PROGRESS_RIGHT: f32 = EXPANDED.0 - 58.0;
pub const PROGRESS_Y: f32 = 92.0;
pub const TITLE_LEFT: f32 = 82.0;
pub const TITLE_RIGHT: f32 = 258.0;
/// The cards of the timer and the meeting.
const SHORT_HEIGHT: f32 = 84.0;
/// The timer card's round buttons.
pub const PAUSE: (f32, f32) = (39.0, 42.0);
pub const CANCEL: (f32, f32) = (93.0, 42.0);
pub const BUTTON_RADIUS: f32 = 22.0;
/// The meeting card's button.
pub const JOIN: (f32, f32) = (257.0, 42.0);
pub const JOIN_SIZE: (f32, f32) = (64.0, 34.0);
/// What the artwork and the waveform take from a pill with titles.
const TITLES_LEFT: f32 = 36.0;
const TITLES_RIGHT: f32 = 35.0;
const TITLES_GAP: f32 = 6.0;
/// The circle beside the pill, and the gap between them.
pub const BUBBLE: f32 = 30.0;
pub const BUBBLE_GAP: f32 = 6.0;

/// Sizes that depend on the display. Without a camera housing the island floats
/// just below the bezel. With one, it hides behind it, and grows out of it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stage {
    pub notch: Option<Notch>,
}

impl Stage {
    /// Height of every pill.
    pub fn rest(&self) -> f32 {
        self.notch.map_or(30.0, |n| n.height)
    }

    pub fn idle(&self) -> (f32, f32) {
        // A little smaller than the housing, so that no edge shows around it.
        self.notch
            .map_or((58.0, 30.0), |n| (n.width - 3.0, n.height - 2.0))
    }

    /// Idle while the microphone or camera dot is on. Behind a housing the dot
    /// would be hidden, so the pill reaches out just far enough to show it.
    pub fn idle_with_dot(&self) -> (f32, f32) {
        self.notch
            .map_or(self.idle(), |n| (n.width + 32.0, n.height))
    }

    pub fn compact(&self) -> (f32, f32) {
        // Room for the artwork on one side and the waveform on the other.
        self.notch
            .map_or((118.0, 30.0), |n| (n.width + 80.0, n.height))
    }

    pub fn alert(&self) -> (f32, f32) {
        self.notch.map_or((190.0, 30.0), |n| {
            ((n.width + 200.0).min(WINDOW_WIDTH - 12.0), n.height)
        })
    }

    /// An alert that names something. A floating pill widens a little for it;
    /// one beside a housing has no more room to give.
    pub fn wide_alert(&self, wanted: f32) -> (f32, f32) {
        let (width, height) = self.alert();
        match self.notch {
            Some(_) => (width, height),
            None => (wanted.clamp(width, 250.0), height),
        }
    }

    /// Compact, with a title and artist that are `text` wide side by side.
    pub fn titles(&self, text: f32) -> (f32, f32) {
        match self.notch {
            Some(_) => self.alert(),
            None => (
                (text + TITLES_LEFT + TITLES_RIGHT).clamp(self.compact().0, 300.0),
                self.rest(),
            ),
        }
    }

    pub fn note(&self) -> (f32, f32) {
        self.notch
            .map_or((150.0, 30.0), |n| (n.width + 12.0, n.height + 28.0))
    }

    pub fn expanded(&self) -> (f32, f32) {
        (EXPANDED.0, EXPANDED.1 + self.drop())
    }

    pub fn short_card(&self) -> (f32, f32) {
        (EXPANDED.0, SHORT_HEIGHT + self.drop())
    }

    /// A pill holding only the timer. It widens for a count in hours, and
    /// beside a housing it needs more than the artwork does for "59:59".
    pub fn timer(&self, hours: bool) -> (f32, f32) {
        let extra = if hours { 18.0 } else { 0.0 };
        match self.notch {
            None => (self.compact().0 + extra, self.rest()),
            Some(n) => (n.width + 104.0 + extra, n.height),
        }
    }

    /// The circle that is `split` of the way out from the right end of `pill`.
    pub fn bubble(&self, pill: Rect, split: f32) -> Rect {
        let x = (pill.x + pill.width - BUBBLE + split).min(WINDOW_WIDTH - BUBBLE - 1.0);
        Rect::new(x, pill.y + (self.rest() - BUBBLE) / 2.0, BUBBLE, BUBBLE)
    }

    /// How far the card's content moves down to clear the housing.
    fn drop(&self) -> f32 {
        self.notch.map_or(0.0, |n| (n.height - 10.0).max(0.0))
    }

    pub fn shape(&self, (width, height): (f32, f32)) -> Rect {
        let top = if self.notch.is_some() { 0.0 } else { TOP };
        Rect::new((WINDOW_WIDTH - width) / 2.0, top, width, height)
    }

    /// Top-left corner that the expanded card's coordinates count from.
    pub fn card(&self) -> (f32, f32) {
        let shape = self.shape(self.expanded());
        (shape.x, shape.y + self.drop())
    }

    /// 0 for a pill, 1 for a card `full` tall.
    fn grown(&self, height: f32, full: f32) -> f32 {
        let pill = self.rest() + 2.0;
        ((height - pill) / (full - pill)).clamp(0.0, 1.0)
    }

    fn radius(&self, (width, height): (f32, f32), full: f32) -> f32 {
        let small = if self.notch.is_some() { 10.0 } else { 16.0 };
        let half = width.min(height) / 2.0;
        half.min(lerp(small, EXPANDED_RADIUS, self.grown(height, full)))
    }

    /// What is painted: flush with the screen's top edge beside a housing.
    fn outline(&self, shape: Rect) -> Rect {
        let above = if self.notch.is_some() { 60.0 } else { 0.0 };
        Rect::new(shape.x, shape.y - above, shape.width, shape.height + above)
    }
}

pub struct Track<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub art: Option<&'a Artwork>,
}

impl Track<'_> {
    fn accent(&self) -> Color {
        self.art.map_or(gray(0x8e), Artwork::accent)
    }
}

/// What the timer reads.
#[derive(Debug, Clone, Copy, Default)]
pub struct Countdown {
    pub seconds: u64,
    pub fraction: f32,
    pub paused: bool,
}

pub struct Frame<'a> {
    pub stage: Stage,
    pub width: f32,
    pub height: f32,
    pub media: Option<&'a NowPlaying>,
    pub track: Track<'a>,
    pub previous_track: Option<Track<'a>>,
    /// 0 shows the previous track, 1 the current one.
    pub swap: f32,
    pub media_alpha: f32,
    pub card_alpha: f32,
    pub alert: Option<Alert>,
    pub alert_alpha: f32,
    /// The alert's settled size, where its content is laid out.
    pub alert_size: (f32, f32),
    pub volume: Volume,
    /// The volume bar's animated value, 0 to 100.
    pub level: f32,
    pub output_name: &'a str,
    pub output_battery: Option<u8>,
    /// Of the newer release.
    pub version: &'a str,
    pub titles_alpha: f32,
    /// The settled size of a pill with titles.
    pub titles_size: (f32, f32),
    pub meeting: Option<&'a Meeting>,
    /// Until the meeting starts; negative after.
    pub minutes: i64,
    pub meeting_alpha: f32,
    pub meeting_card_alpha: f32,
    pub dot: Color,
    pub dot_alpha: f32,
    pub note_alpha: f32,
    /// The open card, or the last one, is one of the short ones.
    pub short_card: bool,
    pub countdown: Countdown,
    pub timer_alpha: f32,
    pub timer_card_alpha: f32,
    /// How far the circle beside the pill has moved out, in points.
    pub split: f32,
    /// Opacity of the circle's ring, and of the circle itself without motion.
    pub bubble_alpha: f32,
    /// Opacity of "Timer Done" as it pulses.
    pub pulse: f32,
    pub bars: [f32; 6],
    pub position_ms: u64,
    pub title_scroll: f32,
    pub hover: Option<Control>,
    pub press: f32,
    pub pressed: Option<Control>,
    /// 0 resting, 1 hovered or scrubbing.
    pub bar_grow: f32,
    pub lens: bool,
    pub blur: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Previous,
    Toggle,
    Next,
    Progress,
    Pill,
    Bubble,
    Pause,
    Cancel,
    Join,
}

pub struct Painter {
    text: TextEngine,
    layer: Option<Pixmap>,
}

fn gray(v: u8) -> Color {
    Color::from_rgba8(v, v, v, 255)
}

fn with_alpha(mut color: Color, alpha: f32) -> Color {
    color.set_alpha((color.alpha() * alpha).clamp(0.0, 1.0));
    color
}

fn style(size: f32, weight: u16, color: Color) -> Style {
    Style {
        size,
        weight,
        color,
        tracking: 0.0,
        tabular: false,
    }
}

pub fn alert_style(color: Color) -> Style {
    style(12.5, 600, color)
}

pub fn title_style() -> Style {
    Style {
        tracking: -0.01,
        ..style(14.5, 700, Color::WHITE)
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::new(
        lerp(a.x, b.x, t),
        lerp(a.y, b.y, t),
        lerp(a.width, b.width, t),
        lerp(a.height, b.height, t),
    )
}

fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn fill_rect(canvas: &mut PixmapMut, rect: Rect, radius: f32, color: Color, ts: Transform) {
    if let Some(path) = shape::continuous_rect(rect, radius) {
        shape::fill(canvas, &path, color, ts);
    }
}

fn blue() -> Color {
    Color::from_rgba8(0x0a, 0x84, 0xff, 255)
}

fn green() -> Color {
    Color::from_rgba8(0x30, 0xd1, 0x58, 255)
}

fn red() -> Color {
    Color::from_rgba8(0xff, 0x45, 0x3a, 255)
}

fn orange() -> Color {
    Color::from_rgba8(0xff, 0x9f, 0x0a, 255)
}

/// The timer's own circle, drawn first so that it emerges from under the pill.
fn bubble(canvas: &mut PixmapMut, frame: &Frame<'_>, rect: Rect, ts: Transform) {
    // Without motion there is no travel to hide it, so it fades instead.
    let alpha = if frame.blur { 1.0 } else { frame.bubble_alpha };
    let rim = Rect::new(rect.x - 0.5, rect.y - 0.5, BUBBLE + 1.0, BUBBLE + 1.0);
    let white = with_alpha(Color::from_rgba8(255, 255, 255, 20), alpha);
    fill_rect(canvas, rim, BUBBLE / 2.0 + 0.5, white, ts);
    let black = with_alpha(Color::BLACK, alpha);
    fill_rect(canvas, rect, BUBBLE / 2.0, black, ts);
    let ring = Glyph::Ring {
        fraction: frame.countdown.fraction,
    };
    let color = with_alpha(orange(), frame.bubble_alpha);
    glyph::draw(canvas, ring, rect.center(), 1.0, color, ts);
}

fn lens(canvas: &mut PixmapMut, x: f32, y: f32, ts: Transform) {
    let center = Point::from_xy(x, y);
    let stops = vec![
        GradientStop::new(0.0, Color::from_rgba8(0x1b, 0x24, 0x40, 255)),
        GradientStop::new(0.45, Color::from_rgba8(0x14, 0x1b, 0x30, 255)),
        GradientStop::new(1.0, Color::BLACK),
    ];
    let shader = RadialGradient::new(
        center,
        0.0,
        center,
        3.5,
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    );
    if let (Some(shader), Some(path)) = (shader, PathBuilder::from_circle(x, y, 3.5)) {
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        canvas.fill_path(&path, &paint, FillRule::Winding, ts, None);
    }
}

impl Painter {
    pub fn new() -> Self {
        Self {
            text: TextEngine::new(),
            layer: None,
        }
    }

    pub fn measure(&mut self, text: &str, style: &Style) -> f32 {
        self.text.measure(text, style)
    }

    pub fn draw(&mut self, canvas: &mut Canvas<'_>, frame: &Frame<'_>) {
        canvas.pixels.fill(0);
        if frame.width < 2.0 || frame.height < 2.0 {
            return;
        }
        let (width, scale) = (canvas.width, canvas.scale);
        let stage = frame.stage;
        let shape = stage.shape((frame.width, frame.height));
        let full = if frame.short_card {
            stage.short_card().1
        } else {
            stage.expanded().1
        };
        let radius = stage.radius((frame.width, frame.height), full);
        let grown = stage.grown(shape.height, full);
        let shown = frame.bubble_alpha > 0.001 || (frame.blur && frame.split > 0.5);
        let circle = shown.then(|| stage.bubble(shape, frame.split));
        // A pill has no shadow, so only the rows it covers need any work. It
        // redraws for hours while music plays, and this is most of its cost.
        let height = if grown > 0.0 {
            canvas.height
        } else {
            let mut bottom = shape.y + shape.height;
            if let Some(circle) = circle {
                bottom = bottom.max(circle.y + circle.height);
            }
            (((bottom + 1.0) * scale).ceil() as u32).min(canvas.height)
        };
        let rows = width as usize * height as usize * 4;
        let Some(mut target) = canvas
            .pixels
            .get_mut(..rows)
            .and_then(|pixels| PixmapMut::from_bytes(pixels, width, height))
        else {
            return;
        };
        let ts = Transform::from_scale(scale, scale);
        if grown > 0.0 {
            let color = Color::from_rgba8(0, 0, 0, (89.0 * grown) as u8);
            shape::shadow(&mut target, shape, radius, 10.0, 28.0, color, ts);
        }
        if let Some(circle) = circle {
            bubble(&mut target, frame, circle, ts);
        }
        // The key line that keeps the edge visible on dark desktops.
        let outline = stage.outline(shape);
        let rim = Rect::new(
            outline.x - 0.5,
            outline.y - 0.5,
            outline.width + 1.0,
            outline.height + 1.0,
        );
        let white = Color::from_rgba8(255, 255, 255, 20);
        fill_rect(&mut target, rim, radius + 0.5, white, ts);
        let Some(path) = shape::continuous_rect(outline, radius) else {
            return;
        };
        shape::fill(&mut target, &path, Color::BLACK, ts);
        // "Not Playing" is centered right over it.
        // Some alerts have content where the lens sits.
        // From ten minutes up, the digits reach the lens.
        let long = frame.timer_alpha >= 0.5 && frame.countdown.seconds >= 600;
        let covered = long
            || frame.titles_alpha >= 0.5
            || frame.alert_alpha >= 0.5
                && matches!(
                    frame.alert,
                    Some(
                        Alert::Volume
                            | Alert::Output(_)
                            | Alert::FullyCharged
                            | Alert::Charging(100)
                            | Alert::OnBattery(100)
                            | Alert::TimerDone
                            | Alert::Meeting
                    )
                );
        // An island on its way in or out can be too small for it.
        let room = shape.width >= 40.0 && shape.height >= 8.0;
        if frame.lens && room && frame.note_alpha < 0.5 && !covered && stage.notch.is_none() {
            let y = shape.y + lerp(shape.height.min(30.0) / 2.0, 19.0, grown);
            lens(&mut target, WINDOW_WIDTH / 2.0 + 13.5, y, ts);
        }
        if self
            .layer
            .as_ref()
            .is_none_or(|l| l.width() != width || l.height() != height)
        {
            self.layer = Pixmap::new(width, height);
        }
        // The travelling artwork stays above content that is still arriving.
        self.card(&mut target, frame, &path, ts);
        // The artwork does not travel into the timer's card.
        let travel = if frame.short_card { 0.0 } else { grown };
        self.shared(&mut target, frame, shape, travel, &path, ts);
        self.timer_card(&mut target, frame, &path, ts);
        self.meeting_card(&mut target, frame, &path, ts);
        self.activities(&mut target, frame, shape, &path, ts);
        indicator(&mut target, frame, shape, grown, ts);
    }

    /// Draws into the scratch layer, then composites it clipped to the island.
    fn layered(
        &mut self,
        canvas: &mut PixmapMut,
        opacity: f32,
        blur: f32,
        clip: &Path,
        ts: Transform,
        paint: impl FnOnce(&mut TextEngine, &mut PixmapMut),
    ) {
        let Some(layer) = &mut self.layer else { return };
        layer.fill(Color::TRANSPARENT);
        paint(&mut self.text, &mut layer.as_mut());
        shape::composite(canvas, layer, opacity, blur, Some(clip), ts);
    }

    /// Artwork and waveform travel between their compact and expanded places.
    fn shared(
        &mut self,
        canvas: &mut PixmapMut,
        frame: &Frame<'_>,
        shape: Rect,
        grown: f32,
        clip: &Path,
        ts: Transform,
    ) {
        if frame.media_alpha <= 0.001 {
            return;
        }
        let middle = shape.y + shape.height / 2.0;
        let right = shape.x + shape.width;
        let drop = frame.stage.drop();
        let art = lerp_rect(
            Rect::new(shape.x + 10.0, middle - 9.0, 18.0, 18.0),
            Rect::new(shape.x + 17.0, shape.y + drop + 17.0, 54.0, 54.0),
            grown,
        );
        // Room for the indicator dot beside it.
        let aside = 3.0 * frame.dot_alpha;
        let wave = lerp_rect(
            Rect::new(right - 25.5 - aside, middle - 6.0, 15.0, 12.0),
            Rect::new(shape.x + 269.0, shape.y + drop + 38.0, 18.0, 12.0),
            grown,
        );
        let radius = lerp(4.5, 10.0, grown);
        self.layered(canvas, frame.media_alpha, 0.0, clip, ts, |_, layer| {
            let mut accent = frame.track.accent();
            if let Some(old) = frame.previous_track.as_ref() {
                artwork(layer, old, art, radius, 1.0, ts);
                let from = old.accent();
                accent = Color::from_rgba(
                    lerp(from.red(), accent.red(), frame.swap),
                    lerp(from.green(), accent.green(), frame.swap),
                    lerp(from.blue(), accent.blue(), frame.swap),
                    1.0,
                )
                .unwrap_or(accent);
            }
            artwork(layer, &frame.track, art, radius, frame.swap, ts);
            waveform::draw(layer, wave, frame.bars, accent, ts);
        });
    }

    fn card(&mut self, canvas: &mut PixmapMut, frame: &Frame<'_>, clip: &Path, ts: Transform) {
        let alpha = frame.card_alpha;
        let Some(media) = frame.media.filter(|_| alpha > 0.001) else {
            return;
        };
        let (blur, zoom) = if frame.blur {
            (6.0 * (1.0 - alpha) * ts.sx, 0.92 + 0.08 * alpha)
        } else {
            (0.0, 1.0)
        };
        // Content is laid out on the settled card and scales about its top center.
        let (x, y) = frame.stage.card();
        let inner = ts
            .pre_translate(WINDOW_WIDTH / 2.0, y)
            .pre_scale(zoom, zoom)
            .pre_translate(-WINDOW_WIDTH / 2.0, -y);
        self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
            titles(text, layer, frame, (x, y), inner);
            progress(text, layer, frame, media, (x, y), inner);
            let toggle = if media.playing {
                Glyph::Pause
            } else {
                Glyph::Play
            };
            for (control, glyph, center, enabled) in [
                (
                    Control::Previous,
                    Glyph::Previous,
                    PREVIOUS,
                    media.can_previous,
                ),
                (Control::Toggle, toggle, TOGGLE, true),
                (Control::Next, Glyph::Next, NEXT, media.can_next),
            ] {
                let color = if !enabled {
                    gray(0x55)
                } else if frame.hover == Some(control) {
                    Color::WHITE
                } else {
                    gray(0xdc)
                };
                let size = if frame.pressed == Some(control) {
                    frame.press
                } else {
                    1.0
                };
                let at = (x + center.0, y + center.1);
                glyph::draw(layer, glyph, at, size, color, inner);
            }
        });
    }

    fn timer_card(
        &mut self,
        canvas: &mut PixmapMut,
        frame: &Frame<'_>,
        clip: &Path,
        ts: Transform,
    ) {
        let alpha = frame.timer_card_alpha;
        if alpha <= 0.001 {
            return;
        }
        let (blur, zoom) = arriving(frame, alpha, ts);
        let (x, y) = frame.stage.card();
        let inner = ts
            .pre_translate(WINDOW_WIDTH / 2.0, y)
            .pre_scale(zoom, zoom)
            .pre_translate(-WINDOW_WIDTH / 2.0, -y);
        self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
            let pause = if frame.countdown.paused {
                Glyph::Play
            } else {
                Glyph::Pause
            };
            for (control, glyph, size, center, back, tint) in [
                (
                    Control::Pause,
                    pause,
                    0.55,
                    PAUSE,
                    Color::from_rgba8(0x4a, 0x2f, 0x05, 255),
                    orange(),
                ),
                (
                    Control::Cancel,
                    Glyph::Xmark,
                    1.0,
                    CANCEL,
                    Color::from_rgba8(0x33, 0x33, 0x36, 255),
                    Color::WHITE,
                ),
            ] {
                let scale = if frame.pressed == Some(control) {
                    frame.press
                } else {
                    1.0
                };
                let at = (x + center.0, y + center.1);
                let radius = BUTTON_RADIUS * scale;
                let disc = Rect::new(at.0 - radius, at.1 - radius, 2.0 * radius, 2.0 * radius);
                fill_rect(layer, disc, radius, back, inner);
                glyph::draw(layer, glyph, at, size * scale, tint, inner);
            }
            let big = Style {
                tabular: true,
                ..style(34.0, 400, orange())
            };
            let value = clock(frame.countdown.seconds);
            let start = x + EXPANDED.0 - 22.0 - text.measure(&value, &big);
            text.draw(layer, &value, &big, start, y + PAUSE.1, None, inner);
            let small = style(14.5, 600, orange());
            let label = start - 8.0 - text.measure("Timer", &small);
            // On the same baseline as the digits.
            text.draw(
                layer,
                "Timer",
                &small,
                label,
                y + PAUSE.1 + 7.0,
                None,
                inner,
            );
        });
    }

    fn meeting_card(
        &mut self,
        canvas: &mut PixmapMut,
        frame: &Frame<'_>,
        clip: &Path,
        ts: Transform,
    ) {
        let alpha = frame.meeting_card_alpha;
        let Some(meeting) = frame.meeting.filter(|_| alpha > 0.001) else {
            return;
        };
        let (blur, zoom) = arriving(frame, alpha, ts);
        let (x, y) = frame.stage.card();
        let inner = ts
            .pre_translate(WINDOW_WIDTH / 2.0, y)
            .pre_scale(zoom, zoom)
            .pre_translate(-WINDOW_WIDTH / 2.0, -y);
        self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
            let mut right = x + EXPANDED.0 - 22.0;
            if meeting.link.is_some() {
                let on = frame.pressed == Some(Control::Join);
                let size = if on { frame.press } else { 1.0 };
                let (width, height) = (JOIN_SIZE.0 * size, JOIN_SIZE.1 * size);
                let (cx, cy) = (x + JOIN.0, y + JOIN.1);
                let button = Rect::new(cx - width / 2.0, cy - height / 2.0, width, height);
                let bright = frame.hover == Some(Control::Join);
                let back = with_alpha(green(), if bright { 1.0 } else { 0.9 });
                fill_rect(layer, button, height / 2.0, back, inner);
                let word = style(14.5 * size, 600, Color::BLACK);
                let start = cx - text.measure("Join", &word) / 2.0;
                text.draw(layer, "Join", &word, start, cy, None, inner);
                right = x + JOIN.0 - JOIN_SIZE.0 / 2.0 - 12.0;
            }
            let when = match frame.minutes {
                0 => "Starting now".to_string(),
                m if m > 0 => format!("In {m} min"),
                m => format!("Started {} min ago", -m),
            };
            let left = x + 22.0;
            for (value, style, middle) in [
                (meeting.title.as_str(), title_style(), 33.0),
                (when.as_str(), style(13.0, 400, gray(0x98)), 52.5),
            ] {
                let long = text.measure(value, &style) > right - left;
                let clip = Clip {
                    left,
                    right,
                    fade_left: 0.0,
                    fade_right: if long { 18.0 } else { 0.0 },
                };
                text.draw(layer, value, &style, left, y + middle, Some(clip), inner);
            }
        });
    }

    /// Points that a title and artist take up side by side.
    pub fn titles_width(&mut self, track: &Track<'_>) -> f32 {
        let title = self.text.measure(track.title, &alert_style(Color::WHITE));
        if track.artist.is_empty() {
            return title;
        }
        title + TITLES_GAP + self.text.measure(track.artist, &quiet_style())
    }

    fn activities(
        &mut self,
        canvas: &mut PixmapMut,
        frame: &Frame<'_>,
        shape: Rect,
        clip: &Path,
        ts: Transform,
    ) {
        let middle = shape.y + shape.height / 2.0;
        if frame.titles_alpha > 0.001 {
            let alpha = frame.titles_alpha;
            let (blur, _) = arriving(frame, alpha, ts);
            let settled = frame.stage.shape(frame.titles_size);
            self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
                if let Some(old) = &frame.previous_track {
                    side_by_side(text, layer, frame, old, 1.0 - frame.swap, settled, ts);
                }
                side_by_side(text, layer, frame, &frame.track, frame.swap, settled, ts);
            });
        }
        if frame.meeting_alpha > 0.001 {
            let alpha = frame.meeting_alpha;
            let (blur, _) = arriving(frame, alpha, ts);
            self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
                let at = (shape.x + 19.0, middle);
                glyph::draw(layer, Glyph::Calendar, at, 0.94, blue(), ts);
                let digits = Style {
                    tabular: true,
                    ..alert_style(Color::WHITE)
                };
                let value = match frame.minutes {
                    m if m > 0 => format!("{m}m"),
                    _ => "Now".to_string(),
                };
                let end = shape.x + shape.width - 12.0 - 2.0 * frame.dot_alpha;
                let start = end - text.measure(&value, &digits);
                text.draw(layer, &value, &digits, start, middle, None, ts);
            });
        }
        if frame.timer_alpha > 0.001 {
            let alpha = frame.timer_alpha;
            let (blur, _) = arriving(frame, alpha, ts);
            self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
                let ring = Glyph::Ring {
                    fraction: frame.countdown.fraction,
                };
                let at = (shape.x + 18.0, middle);
                glyph::draw(layer, ring, at, 1.0, orange(), ts);
                let digits = Style {
                    tabular: true,
                    ..style(12.5, 600, orange())
                };
                let value = clock(frame.countdown.seconds);
                // Room for the indicator dot beside it.
                let end = shape.x + shape.width - 11.0 - 2.0 * frame.dot_alpha;
                let start = end - text.measure(&value, &digits);
                text.draw(layer, &value, &digits, start, middle, None, ts);
            });
        }
        if let Some(alert) = frame.alert.filter(|_| frame.alert_alpha > 0.001) {
            let settled = frame.stage.shape(frame.alert_size);
            let (blur, zoom) = arriving(frame, frame.alert_alpha, ts);
            let inner = ts
                .pre_translate(WINDOW_WIDTH / 2.0, middle)
                .pre_scale(zoom, zoom)
                .pre_translate(-WINDOW_WIDTH / 2.0, -middle);
            let pulse = match alert {
                Alert::TimerDone => frame.pulse,
                _ => 1.0,
            };
            let opacity = frame.alert_alpha * pulse;
            self.layered(canvas, opacity, blur, clip, ts, |text, layer| {
                alert_content(text, layer, frame, alert, (settled, middle), inner);
            });
        }
        if frame.note_alpha > 0.001 {
            self.layered(canvas, frame.note_alpha, 0.0, clip, ts, |text, layer| {
                let white = style(12.5, 600, Color::WHITE);
                let x = (WINDOW_WIDTH - text.measure("Not Playing", &white)) / 2.0;
                let below = frame.stage.notch.map(|n| shape.y + n.height + 11.0);
                text.draw(
                    layer,
                    "Not Playing",
                    &white,
                    x,
                    below.unwrap_or(middle),
                    None,
                    ts,
                );
            });
        }
    }
}

/// Blur in physical pixels and scale for content that is `alpha` of the way in.
fn arriving(frame: &Frame<'_>, alpha: f32, ts: Transform) -> (f32, f32) {
    if frame.blur {
        (6.0 * (1.0 - alpha) * ts.sx, 0.92 + 0.08 * alpha)
    } else {
        (0.0, 1.0)
    }
}

const PADDING: f32 = 14.0;

fn quiet_style() -> Style {
    style(12.5, 400, gray(0x8e))
}

/// Title and artist between the artwork and the waveform. Beside a housing
/// the title goes on its left and the artist on its right.
fn side_by_side(
    text: &mut TextEngine,
    canvas: &mut PixmapMut,
    frame: &Frame<'_>,
    track: &Track<'_>,
    alpha: f32,
    pill: Rect,
    ts: Transform,
) {
    let middle = pill.y + pill.height / 2.0;
    let left = pill.x + TITLES_LEFT;
    let right = pill.x + pill.width - TITLES_RIGHT - 3.0 * frame.dot_alpha;
    let mut title = alert_style(Color::WHITE);
    let mut artist = quiet_style();
    title.color = with_alpha(title.color, alpha);
    artist.color = with_alpha(artist.color, alpha);
    let mut line = |value: &str, style: &Style, (from, to): (f32, f32), start: f32| {
        let long = start + text.measure(value, style) > to + 0.5;
        let clip = Clip {
            left: from,
            right: to,
            fade_left: 0.0,
            fade_right: if long { 16.0 } else { 0.0 },
        };
        text.draw(canvas, value, style, start, middle, Some(clip), ts);
        start + text.measure(value, style)
    };
    if let Some(n) = frame.stage.notch {
        let (near, far) = (
            (WINDOW_WIDTH - n.width) / 2.0,
            (WINDOW_WIDTH + n.width) / 2.0,
        );
        line(track.title, &title, (left, near - 6.0), left);
        line(track.artist, &artist, (far + 8.0, right), far + 8.0);
        return;
    }
    let end = line(track.title, &title, (left, right), left) + TITLES_GAP;
    if end < right {
        line(track.artist, &artist, (end, right), end);
    }
}

fn alert_content(
    text: &mut TextEngine,
    canvas: &mut PixmapMut,
    frame: &Frame<'_>,
    alert: Alert,
    (pill, middle): (Rect, f32),
    ts: Transform,
) {
    let (left, right) = (pill.x + PADDING, pill.x + pill.width - PADDING);
    let (green, red) = (green(), red());
    let label = alert_style;
    let (words, percent, words_color, color) = match alert {
        Alert::Charging(p) => ("Charging", p, Color::WHITE, green),
        Alert::LowBattery(p) => ("Low Battery", p, Color::WHITE, red),
        Alert::OnBattery(p) => ("On Battery", p, Color::WHITE, Color::WHITE),
        Alert::FullyCharged => ("Fully Charged", 100, green, green),
        Alert::Update => {
            let white = label(Color::WHITE);
            text.draw(canvas, "New Version", &white, left, middle, None, ts);
            let blue = label(blue());
            let start = right - text.measure(frame.version, &blue);
            text.draw(canvas, frame.version, &blue, start, middle, None, ts);
            return;
        }
        Alert::Meeting => {
            glyph::draw(
                canvas,
                Glyph::Calendar,
                (left + 8.0, middle),
                0.94,
                blue(),
                ts,
            );
            let when = match frame.minutes {
                m if m > 0 => format!("in {m} min"),
                _ => "Now".to_string(),
            };
            let quiet = quiet_style();
            let end = right - text.measure(&when, &quiet);
            text.draw(canvas, &when, &quiet, end, middle, None, ts);
            let title = frame.meeting.map_or("", |m| m.title.as_str());
            let start = left + 16.0 + 8.0;
            let limit = match frame.stage.notch {
                Some(n) => (WINDOW_WIDTH - n.width) / 2.0 - 6.0,
                None => end - 8.0,
            };
            let white = label(Color::WHITE);
            let long = text.measure(title, &white) > limit - start;
            let clip = Clip {
                left: start,
                right: limit,
                fade_left: 0.0,
                fade_right: if long { 16.0 } else { 0.0 },
            };
            text.draw(canvas, title, &white, start, middle, Some(clip), ts);
            return;
        }
        Alert::TimerDone => {
            let ring = Glyph::Ring { fraction: 1.0 };
            glyph::draw(canvas, ring, (left + 9.0, middle), 1.0, orange(), ts);
            let words = label(orange());
            let start = right - text.measure("Timer Done", &words);
            text.draw(canvas, "Timer Done", &words, start, middle, None, ts);
            return;
        }
        Alert::Volume => {
            let Volume { percent, muted } = frame.volume;
            let waves = match percent {
                0 => 0,
                1..=33 => 1,
                34..=66 => 2,
                _ => 3,
            };
            let icon = Glyph::Speaker { waves, muted };
            glyph::draw(canvas, icon, (left + 9.0, middle), 1.0, Color::WHITE, ts);
            // Beside a housing there is less than the full length.
            let room = frame.stage.notch.map_or(90.0, |n| {
                ((pill.width - n.width) / 2.0 - PADDING - 6.0).clamp(0.0, 90.0)
            });
            let bar = Rect::new(right - room, middle - 2.75, room, 5.5);
            fill_rect(canvas, bar, 2.75, Color::from_rgba8(255, 255, 255, 31), ts);
            let width = bar.width * (frame.level / 100.0).clamp(0.0, 1.0);
            if width > 0.5 {
                let fill = Rect::new(bar.x, bar.y, width.max(bar.height), bar.height);
                let color = if muted { gray(0x8e) } else { Color::WHITE };
                fill_rect(canvas, fill, 2.75, color, ts);
            }
            return;
        }
        Alert::Output(kind) => {
            let icon = if kind == OutputKind::Headphones {
                Glyph::Headphones
            } else {
                Glyph::Speaker {
                    waves: 3,
                    muted: false,
                }
            };
            glyph::draw(canvas, icon, (left + 9.0, middle), 1.0, Color::WHITE, ts);
            let connected = match frame.output_battery {
                Some(percent) => {
                    let color = if percent <= 20 { red } else { Color::WHITE };
                    charge(text, canvas, percent, color, (right, middle), ts)
                }
                None => {
                    let quiet = quiet_style();
                    let start = right - text.measure("Connected", &quiet);
                    text.draw(canvas, "Connected", &quiet, start, middle, None, ts);
                    start
                }
            };
            let white = label(Color::WHITE);
            let start = left + 18.0 + 8.0;
            let limit = match frame.stage.notch {
                Some(n) => (WINDOW_WIDTH - n.width) / 2.0 - 6.0,
                None => connected - 8.0,
            };
            let long = text.measure(frame.output_name, &white) > limit - start;
            // Beside a housing a cut-off name says less than none.
            if !(long && frame.stage.notch.is_some()) {
                let clip = Clip {
                    left: start,
                    right: limit,
                    fade_left: 0.0,
                    fade_right: if long { 16.0 } else { 0.0 },
                };
                text.draw(
                    canvas,
                    frame.output_name,
                    &white,
                    start,
                    middle,
                    Some(clip),
                    ts,
                );
            }
            return;
        }
    };
    text.draw(canvas, words, &label(words_color), left, middle, None, ts);
    charge(text, canvas, percent, color, (right, middle), ts);
}

/// A battery and its percentage, ending at `right`. Returns where it starts.
fn charge(
    text: &mut TextEngine,
    canvas: &mut PixmapMut,
    percent: u8,
    color: Color,
    (right, middle): (f32, f32),
    ts: Transform,
) -> f32 {
    let center = (right - 12.5, middle);
    glyph::draw(canvas, Glyph::Battery { percent }, center, 1.0, color, ts);
    let value = format!("{percent}%");
    let tinted = Style {
        tabular: true,
        ..alert_style(color)
    };
    let x = center.0 - 12.5 - 6.0 - text.measure(&value, &tinted);
    text.draw(canvas, &value, &tinted, x, middle, None, ts);
    x
}

/// The microphone or camera dot: at the right end of a pill, and at the top
/// right of a card.
fn indicator(canvas: &mut PixmapMut, frame: &Frame<'_>, shape: Rect, grown: f32, ts: Transform) {
    if frame.dot_alpha <= 0.001 {
        return;
    }
    let mut middle = shape.y + shape.height / 2.0;
    if let Some(n) = frame.stage.notch.filter(|_| frame.note_alpha >= 0.5) {
        middle = shape.y + n.height + 11.0;
    }
    let right = shape.x + shape.width;
    let x = right - lerp(6.0, 20.0, grown);
    let y = lerp(middle, shape.y + frame.stage.drop() + 18.0, grown);
    // Nothing is drawn where the camera housing is.
    let hidden = frame
        .stage
        .notch
        .is_some_and(|n| x - 2.5 < (WINDOW_WIDTH + n.width) / 2.0 && y - 2.5 < n.height);
    if !hidden {
        if let Some(path) = PathBuilder::from_circle(x, y, 2.5) {
            shape::fill(canvas, &path, with_alpha(frame.dot, frame.dot_alpha), ts);
        }
    }
}

fn artwork(
    canvas: &mut PixmapMut,
    track: &Track<'_>,
    rect: Rect,
    radius: f32,
    opacity: f32,
    ts: Transform,
) {
    match track.art {
        Some(art) => art.draw(canvas, rect, radius, opacity, ts),
        None => {
            let tile = Color::from_rgba8(0x1c, 0x1c, 0x1e, 255);
            fill_rect(canvas, rect, radius, with_alpha(tile, opacity), ts);
            let note = with_alpha(gray(0x8e), opacity);
            let size = rect.height / 36.0;
            glyph::draw(canvas, Glyph::MusicNote, rect.center(), size, note, ts);
        }
    }
}

fn titles(
    text: &mut TextEngine,
    canvas: &mut PixmapMut,
    frame: &Frame<'_>,
    (x, y): (f32, f32),
    ts: Transform,
) {
    let mut line = |track: &Track<'_>, alpha: f32, scroll: f32| {
        for (value, mut style, center, scroll) in [
            (track.title, title_style(), 45.5, scroll),
            (track.artist, style(14.5, 400, gray(0x8e)), 63.0, 0.0),
        ] {
            style.color = with_alpha(style.color, alpha);
            let overflows = text.measure(value, &style) > TITLE_RIGHT - TITLE_LEFT;
            let clip = Clip {
                left: x + TITLE_LEFT,
                right: x + TITLE_RIGHT,
                fade_left: if scroll > 0.0 { 12.0 } else { 0.0 },
                fade_right: if overflows { 18.0 } else { 0.0 },
            };
            let start = x + TITLE_LEFT - scroll;
            text.draw(canvas, value, &style, start, y + center, Some(clip), ts);
        }
    };
    if let Some(old) = &frame.previous_track {
        line(old, 1.0 - frame.swap, 0.0);
    }
    line(&frame.track, frame.swap, frame.title_scroll);
}

fn progress(
    text: &mut TextEngine,
    canvas: &mut PixmapMut,
    frame: &Frame<'_>,
    media: &NowPlaying,
    (x, y): (f32, f32),
    ts: Transform,
) {
    let grow = frame.bar_grow;
    let height = lerp(5.5, 8.0, grow);
    let y = y + PROGRESS_Y;
    let duration = media.duration_ms.filter(|d| *d > 0);
    let (left, right) = match duration {
        Some(_) => (x + PROGRESS_LEFT, x + PROGRESS_RIGHT),
        None => (x + 17.0, x + EXPANDED.0 - 17.0),
    };
    let track = Rect::new(left, y - height / 2.0, right - left, height);
    let alpha = if duration.is_some() { 31 } else { 18 };
    let color = Color::from_rgba8(255, 255, 255, alpha);
    fill_rect(canvas, track, height / 2.0, color, ts);
    let Some(duration) = duration else { return };

    let done = (frame.position_ms as f32 / duration as f32).clamp(0.0, 1.0);
    let level = lerp(128.0, 255.0, grow) as u8;
    filled(canvas, track, track.width * done, gray(level), ts);

    let style = Style {
        tabular: true,
        ..style(11.5, 500, gray(0x98))
    };
    let elapsed = frame.position_ms.min(duration) / 1000;
    text.draw(canvas, &clock(elapsed), &style, x + 17.0, y, None, ts);
    let remaining = format!("\u{2212}{}", clock(duration / 1000 - elapsed));
    let start = x + EXPANDED.0 - 19.0 - text.measure(&remaining, &style);
    text.draw(canvas, &remaining, &style, start, y, None, ts);
}

/// The played part: round on the left, square where it meets the unplayed part.
fn filled(canvas: &mut PixmapMut, track: Rect, width: f32, color: Color, ts: Transform) {
    let r = track.height / 2.0;
    if width <= 0.5 {
        return;
    }
    let width = width.max(r);
    let (x, y, end) = (track.x, track.y, track.x + width);
    let bottom = y + track.height;
    // Cubic handle length for a quarter circle.
    let k = r * 0.5523;
    let mut path = PathBuilder::new();
    path.move_to(x + r, y);
    path.line_to(end, y);
    path.line_to(end, bottom);
    path.line_to(x + r, bottom);
    path.cubic_to(x + r - k, bottom, x, y + r + k, x, y + r);
    path.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    path.close();
    if let Some(path) = path.finish() {
        shape::fill(canvas, &path, color, ts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_radii() {
        assert_eq!(clock(155), "2:35");
        assert_eq!(clock(3_725), "1:02:05");
        for stage in [Stage::default(), NOTCHED] {
            let full = stage.expanded();
            assert_eq!(stage.radius(full, full.1), EXPANDED_RADIUS);
            let timer = stage.short_card();
            assert_eq!(stage.radius(timer, timer.1), EXPANDED_RADIUS);
        }
        assert_eq!(Stage::default().radius((118.0, 30.0), 164.0), 15.0);
    }

    const NOTCHED: Stage = Stage {
        notch: Some(Notch {
            width: 179.0,
            height: 32.0,
        }),
    };

    #[test]
    fn a_camera_housing_hides_the_idle_pill_and_covers_no_content() {
        let housing = NOTCHED.shape((179.0, 32.0));
        let idle = NOTCHED.shape(NOTCHED.idle());
        assert_eq!(idle.y, 0.0);
        assert!(idle.x > housing.x && idle.height < housing.height);
        // Artwork (28 wide with its margin) and waveform fit beside it.
        let compact = NOTCHED.shape(NOTCHED.compact());
        assert!(compact.x + 28.0 < housing.x);
        // The card's topmost content starts 17 below its origin.
        assert!(NOTCHED.card().1 + 17.0 > housing.height);
        assert!(NOTCHED.expanded().1 < capsule_core::WINDOW_HEIGHT);
        // The split circle stays in the window beside the widest compact pill.
        let circle = NOTCHED.bubble(compact, BUBBLE + BUBBLE_GAP);
        assert_eq!(circle.x, compact.x + compact.width + BUBBLE_GAP);
        assert!(circle.x + circle.width < WINDOW_WIDTH);
    }
}
