// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Layout and drawing. Takes a finished description of one frame.

use crate::files::Tile;
use crate::model::{Activity, Alert, Phase, SHELF_ROOM};
use capsule_core::{
    Canvas, Meeting, Notch, NowPlaying, OutputKind, PowerState, Rect, Today, Volume, WINDOW_WIDTH,
};
use capsule_draw::{
    artwork::Artwork,
    glyph::{self, Glyph},
    picture::{self, Picture},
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
/// The cards of the timer and the meeting. Apple's shortest is 84 pt tall on an
/// island that is 371 pt wide; this is the same shape at this island's width.
const SHORT_HEIGHT: f32 = 72.0;
/// The timer card's round buttons, concentric with the card's round end.
pub const PAUSE: (f32, f32) = (36.0, 36.0);
pub const CANCEL: (f32, f32) = (90.0, 36.0);
pub const BUTTON_RADIUS: f32 = 22.0;
/// The meeting card's button, concentric with the other end.
pub const JOIN: (f32, f32) = (258.0, 36.0);
pub const JOIN_SIZE: (f32, f32) = (66.0, 36.0);
const SHELF_HEIGHT: f32 = 92.0;
/// A place on the shelf, and the way to the next.
const TILE: f32 = 47.0;
const TILE_STEP: f32 = 57.0;
/// The button that takes a stack off the shelf.
pub const REMOVE_RADIUS: f32 = 10.0;
/// The home card, its row of buttons, and what is left around them. That keeps
/// their round ends concentric with the card's corners.
const HOME_HEIGHT: f32 = 130.0;
const HOME_INSET: f32 = 15.0;
const HOME_BUTTON: f32 = 36.0;
/// The part of a pill's right end that mutes the microphone.
pub const MIC_ZONE: f32 = 28.0;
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

    /// Anything taller than this is a card on its way.
    pub fn tall(&self) -> f32 {
        self.rest() + 38.0
    }

    pub fn expanded(&self) -> (f32, f32) {
        (EXPANDED.0, EXPANDED.1 + self.drop())
    }

    pub fn short_card(&self) -> (f32, f32) {
        (EXPANDED.0, SHORT_HEIGHT + self.drop())
    }

    pub fn home_card(&self) -> (f32, f32) {
        (EXPANDED.0, HOME_HEIGHT + self.drop())
    }

    pub fn shelf_card(&self) -> (f32, f32) {
        (EXPANDED.0, SHELF_HEIGHT + self.drop())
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
        // The short cards are capsules, like the pill they grow from.
        let large = if full <= self.short_card().1 {
            SHORT_HEIGHT / 2.0
        } else {
            EXPANDED_RADIUS
        };
        half.min(lerp(small, large, self.grown(height, full)))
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
    pub phase: Phase,
    /// Of focus, in all.
    pub rounds: u8,
}

/// What the downloads read, all together.
#[derive(Debug, Clone, Default)]
pub struct Loading {
    /// Unknown when a browser does not tell how much is to come.
    pub fraction: Option<f32>,
    /// "45%", or "45 MB" when that is all there is to say.
    pub amount: String,
    pub name: String,
}

/// A file that arrived, and what a click does with it.
#[derive(Debug, Clone, Default)]
pub struct Arrived {
    pub name: String,
    pub opens: bool,
}

impl Arrived {
    pub fn verb(&self) -> &'static str {
        if self.opens {
            "Open"
        } else {
            "Show"
        }
    }
}

/// What an alert says about the app itself: a name, and a state or what a
/// click does. `None` for every other alert. Shorter beside a housing.
pub fn about_app(alert: Alert, version: &str, housing: bool) -> Option<(String, &'static str)> {
    let what = if housing { "" } else { "Version " };
    match alert {
        Alert::Update => Some((format!("{what}{version}"), "Update")),
        Alert::Updated => Some((format!("{what}{version}"), "Updated")),
        Alert::UpdateFailed if housing => Some(("Failed".into(), "Get It")),
        Alert::UpdateFailed => Some(("Update Failed".into(), "Get It")),
        _ => None,
    }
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
    pub today: &'a Today,
    pub power: Option<PowerState>,
    pub home_alpha: f32,
    /// The size of the open card, or of the last one.
    pub card: (f32, f32),
    /// That card is the music's, which the artwork travels to.
    pub music_card: bool,
    pub countdown: Countdown,
    pub timer_alpha: f32,
    pub timer_card_alpha: f32,
    /// How far the circle beside the pill has moved out, in points.
    pub split: f32,
    /// Opacity of the circle's content, and of the circle itself without motion.
    pub bubble_alpha: f32,
    /// What is in the circle, or was last.
    pub beside: Option<Activity>,
    pub loading: &'a Loading,
    pub download_alpha: f32,
    pub arrived: &'a Arrived,
    pub tiles: &'a [Tile],
    pub shelf_alpha: f32,
    pub shelf_card_alpha: f32,
    /// Files are held over the island.
    pub dropping: bool,
    /// The stack on its way to another app.
    pub dragging: Option<usize>,
    /// The microphone, if it can be muted.
    pub muted: bool,
    pub can_mute: bool,
    /// 0 shows the privacy dot, 1 the microphone in its place.
    pub badge: f32,
    /// How far play and pause have changed places.
    pub replaced: f32,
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
    Microphone,
    /// Rounds of focus, a short timer, and the shelf, from the home card.
    Focus,
    Timer,
    Shelf,
    Tile(usize),
    Remove(usize),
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

fn indigo() -> Color {
    Color::from_rgba8(0x7d, 0x7a, 0xff, 255)
}

/// What a countdown is for, at a glance.
fn phase_color(phase: Phase) -> Color {
    match phase {
        Phase::Timer => orange(),
        Phase::Focus(_) => indigo(),
        Phase::Break(_) => green(),
    }
}

/// The back of a button whose symbol has this color.
fn dimmed(color: Color) -> Color {
    let dim = |v: f32| v * 0.295;
    Color::from_rgba(dim(color.red()), dim(color.green()), dim(color.blue()), 1.0)
        .unwrap_or(Color::BLACK)
}

fn alert_color(alert: Alert) -> Color {
    match alert {
        Alert::Charging(_) | Alert::FullyCharged | Alert::Break => green(),
        Alert::LowBattery(_) => red(),
        Alert::Meeting
        | Alert::Update
        | Alert::UpdateFailed
        | Alert::Download
        | Alert::Downloaded => blue(),
        Alert::Updated => green(),
        Alert::TimerDone => orange(),
        Alert::Focus | Alert::FocusDone => indigo(),
        _ => Color::WHITE,
    }
}

/// The key line takes on the color of what the island shows, as on iPhone.
fn key_line(frame: &Frame<'_>) -> Color {
    let mut line = [1.0, 1.0, 1.0, 0.08];
    let timer = phase_color(frame.countdown.phase);
    for (alpha, color) in [
        (frame.media_alpha, frame.track.accent()),
        (frame.timer_alpha.max(frame.timer_card_alpha), timer),
        (frame.meeting_alpha.max(frame.meeting_card_alpha), blue()),
        (frame.download_alpha, blue()),
        (
            frame.alert_alpha,
            frame.alert.map_or(Color::WHITE, alert_color),
        ),
    ] {
        let strength = if color == Color::WHITE { 0.08 } else { 0.24 };
        let to = [color.red(), color.green(), color.blue(), strength];
        for (from, to) in line.iter_mut().zip(to) {
            *from = lerp(*from, to, alpha.clamp(0.0, 1.0));
        }
    }
    Color::from_rgba(line[0], line[1], line[2], line[3]).unwrap_or(Color::TRANSPARENT)
}

/// A symbol that takes another's place: the old one shrinks away under it.
struct Replace {
    old: Glyph,
    new: Glyph,
    progress: f32,
    motion: bool,
}

impl Replace {
    fn play_pause(frame: &Frame<'_>, playing: bool) -> Self {
        let (new, old) = if playing {
            (Glyph::Pause, Glyph::Play)
        } else {
            (Glyph::Play, Glyph::Pause)
        };
        Self {
            old,
            new,
            progress: frame.replaced.clamp(0.0, 1.0),
            motion: frame.blur,
        }
    }

    fn draw(&self, canvas: &mut PixmapMut, at: (f32, f32), size: f32, color: Color, ts: Transform) {
        for (glyph, share) in [(self.old, 1.0 - self.progress), (self.new, self.progress)] {
            if share > 0.001 {
                let zoom = if self.motion { 0.5 + 0.5 * share } else { 1.0 };
                let color = with_alpha(color, share);
                glyph::draw(canvas, glyph, at, size * zoom, color, ts);
            }
        }
    }
}

/// The round highlight behind a symbol under the pointer.
fn highlight(
    canvas: &mut PixmapMut,
    frame: &Frame<'_>,
    control: Control,
    at: (f32, f32),
    radius: f32,
    ts: Transform,
) {
    let alpha = if frame.pressed == Some(control) {
        46
    } else if frame.hover == Some(control) {
        26
    } else {
        return;
    };
    let disc = Rect::new(at.0 - radius, at.1 - radius, 2.0 * radius, 2.0 * radius);
    let white = Color::from_rgba8(255, 255, 255, alpha);
    fill_rect(canvas, disc, radius, white, ts);
}

/// Minutes left, or seconds in the last one: whatever fits into two digits.
fn short_clock(seconds: u64) -> String {
    match seconds {
        0..=59 => seconds.to_string(),
        60..=5940 => seconds.div_ceil(60).to_string(),
        _ => format!("{}h", seconds.div_ceil(3600).min(99)),
    }
}

/// An arrow in a ring that fills as the download does.
fn loading_ring(
    canvas: &mut PixmapMut,
    frame: &Frame<'_>,
    at: (f32, f32),
    size: f32,
    color: Color,
    ts: Transform,
) {
    let fraction = frame.loading.fraction.unwrap_or(1.0);
    glyph::draw(canvas, Glyph::Dial { fraction }, at, size, color, ts);
    glyph::draw(canvas, Glyph::ArrowDown, at, size * 0.86, color, ts);
}

/// A second activity's own circle, drawn first so that it emerges from under
/// the pill.
fn bubble(
    text: &mut TextEngine,
    canvas: &mut PixmapMut,
    frame: &Frame<'_>,
    rect: Rect,
    ts: Transform,
) {
    // Without motion there is no travel to hide it, so it fades instead.
    let alpha = if frame.blur { 1.0 } else { frame.bubble_alpha };
    let rim = Rect::new(rect.x - 0.5, rect.y - 0.5, BUBBLE + 1.0, BUBBLE + 1.0);
    let color = match frame.beside {
        Some(Activity::Timer) => phase_color(frame.countdown.phase),
        Some(Activity::Download) => blue(),
        _ => Color::WHITE,
    };
    let strength = if color == Color::WHITE { 0.08 } else { 0.24 };
    let line = with_alpha(color, strength * alpha);
    fill_rect(canvas, rim, BUBBLE / 2.0 + 0.5, line, ts);
    let black = with_alpha(Color::BLACK, alpha);
    fill_rect(canvas, rect, BUBBLE / 2.0, black, ts);
    let color = with_alpha(color, frame.bubble_alpha);
    let center = rect.center();
    match frame.beside {
        Some(Activity::Timer) => {
            let fraction = frame.countdown.fraction;
            glyph::draw(canvas, Glyph::Dial { fraction }, center, 1.0, color, ts);
            let digits = Style {
                tabular: true,
                ..style(11.0, 600, color)
            };
            let value = short_clock(frame.countdown.seconds);
            let x = center.0 - text.measure(&value, &digits) / 2.0;
            text.draw(canvas, &value, &digits, x, center.1, None, ts);
        }
        Some(Activity::Download) => loading_ring(canvas, frame, center, 1.0, color, ts),
        Some(_) => picture_at(canvas, Picture::Tray, center, 23.0, frame.bubble_alpha, ts),
        None => {}
    }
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

    /// For what is drawn apart from the island, so that fonts load once.
    pub fn text(&mut self) -> &mut TextEngine {
        &mut self.text
    }

    pub fn draw(&mut self, canvas: &mut Canvas<'_>, frame: &Frame<'_>) {
        canvas.pixels.fill(0);
        if frame.width < 2.0 || frame.height < 2.0 {
            return;
        }
        let (width, scale) = (canvas.width, canvas.scale);
        let stage = frame.stage;
        let shape = stage.shape((frame.width, frame.height));
        let full = frame.card.1;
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
            bubble(&mut self.text, &mut target, frame, circle, ts);
        }
        // The key line that keeps the edge visible on dark desktops.
        let outline = stage.outline(shape);
        let rim = Rect::new(
            outline.x - 0.5,
            outline.y - 0.5,
            outline.width + 1.0,
            outline.height + 1.0,
        );
        fill_rect(&mut target, rim, radius + 0.5, key_line(frame), ts);
        let Some(path) = shape::continuous_rect(outline, radius) else {
            return;
        };
        shape::fill(&mut target, &path, Color::BLACK, ts);
        // Some alerts have content where the lens sits.
        // From ten minutes up, the digits reach the lens.
        let long = frame.countdown.seconds >= 600 || frame.badge > 0.0;
        let focus = matches!(frame.countdown.phase, Phase::Focus(_));
        let covered = long && frame.timer_alpha >= 0.5
            || focus && frame.timer_card_alpha >= 0.5
            || frame.badge > 0.0 && shape.width < 80.0
            || frame.titles_alpha >= 0.5
            || frame.download_alpha >= 0.5
            || frame.shelf_card_alpha >= 0.5
            || frame.alert_alpha >= 0.5
                && !matches!(
                    frame.alert,
                    Some(
                        Alert::Charging(..=99)
                            | Alert::OnBattery(..=99)
                            | Alert::LowBattery(_)
                            | Alert::Microphone
                    )
                );
        // An island on its way in or out can be too small for it.
        let room = shape.width >= 40.0 && shape.height >= 8.0;
        if frame.lens && room && !covered && stage.notch.is_none() {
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
        // The artwork does not travel into another card.
        let travel = if frame.music_card { grown } else { 0.0 };
        self.shared(&mut target, frame, shape, travel, &path, ts);
        self.timer_card(&mut target, frame, &path, ts);
        self.meeting_card(&mut target, frame, &path, ts);
        self.shelf_card(&mut target, frame, &path, ts);
        self.home_card(&mut target, frame, &path, ts);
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
        let aside = aside(frame, 3.0);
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
        let (blur, (x, y), inner) = on_card(frame, alpha, ts);
        self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
            titles(text, layer, frame, (x, y), inner);
            progress(text, layer, frame, media, (x, y), inner);
            for (control, center, enabled) in [
                (Control::Previous, PREVIOUS, media.can_previous),
                (Control::Toggle, TOGGLE, true),
                (Control::Next, NEXT, media.can_next),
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
                if enabled {
                    highlight(layer, frame, control, at, 24.0, inner);
                }
                match control {
                    Control::Previous => {
                        glyph::draw(layer, Glyph::Previous, at, size, color, inner);
                    }
                    Control::Next => glyph::draw(layer, Glyph::Next, at, size, color, inner),
                    _ => Replace::play_pause(frame, media.playing)
                        .draw(layer, at, size, color, inner),
                }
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
        let (blur, (x, y), inner) = on_card(frame, alpha, ts);
        let Countdown { phase, rounds, .. } = frame.countdown;
        self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
            let tint = phase_color(phase);
            for (control, center, back) in [
                (Control::Pause, PAUSE, dimmed(tint)),
                (
                    Control::Cancel,
                    CANCEL,
                    Color::from_rgba8(0x33, 0x33, 0x36, 255),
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
                highlight(layer, frame, control, at, radius, inner);
                if control == Control::Pause {
                    Replace::play_pause(frame, !frame.countdown.paused).draw(
                        layer,
                        at,
                        0.55 * scale,
                        tint,
                        inner,
                    );
                } else {
                    glyph::draw(layer, Glyph::Xmark, at, scale, Color::WHITE, inner);
                }
            }
            // Hours need the room that the label would otherwise lose.
            let size = if frame.countdown.seconds >= 3600 {
                28.0
            } else {
                34.0
            };
            let big = Style {
                tabular: true,
                ..style(size, 400, tint)
            };
            let value = clock(frame.countdown.seconds);
            let start = x + EXPANDED.0 - 24.0 - text.measure(&value, &big);
            text.draw(layer, &value, &big, start, y + PAUSE.1, None, inner);
            let small = style(14.5, 600, tint);
            let (label, round) = match phase {
                Phase::Timer => ("Timer", None),
                Phase::Focus(round) => ("Focus", Some(round)),
                Phase::Break(_) => ("Break", None),
            };
            let end = start - 8.0;
            let from = end - text.measure(label, &small);
            // On the same baseline as the digits.
            let line = y + PAUSE.1 + size * 0.36 - 5.2;
            text.draw(layer, label, &small, from, line, None, inner);
            if let Some(round) = round.filter(|_| rounds > 1) {
                let count = format!("{round} of {rounds}");
                let quiet = style(11.5, 500, gray(0x98));
                let from = end - text.measure(&count, &quiet);
                text.draw(layer, &count, &quiet, from, line - 16.0, None, inner);
            }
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
        let (blur, (x, y), inner) = on_card(frame, alpha, ts);
        self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
            let mut right = x + EXPANDED.0 - 24.0;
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
            let left = x + 24.0;
            for (value, style, middle) in [
                (meeting.title.as_str(), title_style(), 27.0),
                (when.as_str(), style(13.0, 500, gray(0x98)), 46.0),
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

    /// What the island has to offer when nothing is going on.
    fn home_card(&mut self, canvas: &mut PixmapMut, frame: &Frame<'_>, clip: &Path, ts: Transform) {
        let alpha = frame.home_alpha;
        if alpha <= 0.001 {
            return;
        }
        let (blur, (x, y), inner) = on_card(frame, alpha, ts);
        self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
            let Today { time, half, date } = frame.today;
            let left = x + 22.0;
            let big = Style {
                tabular: true,
                ..style(34.0, 600, Color::WHITE)
            };
            text.draw(layer, time, &big, left, y + 35.0, None, inner);
            let after = left + text.measure(time, &big) + 5.0;
            let small = style(14.5, 600, gray(0x98));
            text.draw(layer, half, &small, after, y + 40.5, None, inner);
            let small = style(13.0, 500, gray(0x98));
            text.draw(layer, date, &small, left, y + 60.5, None, inner);
            if let Some(power) = frame.power {
                let color = if power.charging {
                    green()
                } else if power.percent <= 20 {
                    red()
                } else {
                    gray(0xdc)
                };
                let at = (x + EXPANDED.0 - 20.0, y + 35.0);
                charge(text, layer, power.percent, color, at, inner);
            }
            for (control, place) in home_buttons(frame.can_mute) {
                let size = if frame.pressed == Some(control) {
                    frame.press
                } else {
                    1.0
                };
                let at = (
                    x + place.x + place.width / 2.0,
                    y + place.y + place.height / 2.0,
                );
                let (width, height) = (place.width * size, place.height * size);
                let shape = Rect::new(at.0 - width / 2.0, at.1 - height / 2.0, width, height);
                let (tint, back) = match control {
                    Control::Focus => (indigo(), dimmed(indigo())),
                    Control::Timer => (orange(), dimmed(orange())),
                    Control::Microphone if frame.muted => (red(), dimmed(red())),
                    _ => (Color::WHITE, Color::from_rgba8(0x33, 0x33, 0x36, 255)),
                };
                fill_rect(layer, shape, height / 2.0, back, inner);
                let lit = match control {
                    c if frame.pressed == Some(c) => 46,
                    c if frame.hover == Some(c) => 26,
                    _ => 0,
                };
                let light = Color::from_rgba8(255, 255, 255, lit);
                fill_rect(layer, shape, height / 2.0, light, inner);
                let (icon, word) = match control {
                    Control::Focus => (Glyph::Moon, "Focus"),
                    Control::Timer => (Glyph::Ring { fraction: 0.75 }, "5 min"),
                    Control::Microphone => {
                        let icon = Glyph::Microphone { muted: frame.muted };
                        glyph::draw(layer, icon, at, size, tint, inner);
                        continue;
                    }
                    _ => {
                        picture_at(layer, Picture::Tray, at, 25.0 * size, 1.0, inner);
                        continue;
                    }
                };
                let words = style(14.5 * size, 600, tint);
                let all = 16.0 + 6.0 + text.measure(word, &words);
                let start = at.0 - all / 2.0;
                glyph::draw(layer, icon, (start + 8.0, at.1), 0.9 * size, tint, inner);
                text.draw(layer, word, &words, start + 22.0, at.1, None, inner);
            }
        });
    }

    fn shelf_card(
        &mut self,
        canvas: &mut PixmapMut,
        frame: &Frame<'_>,
        clip: &Path,
        ts: Transform,
    ) {
        let alpha = frame.shelf_card_alpha;
        if alpha <= 0.001 {
            return;
        }
        let (blur, (x, y), inner) = on_card(frame, alpha, ts);
        self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
            let lit = Color::from_rgba8(255, 255, 255, if frame.dropping { 41 } else { 20 });
            if frame.tiles.is_empty() {
                // An inset container, its corners concentric with the card's.
                let inset = 10.0;
                let (width, height) = (EXPANDED.0 - 2.0 * inset, SHELF_HEIGHT - 2.0 * inset);
                let place = Rect::new(x + inset, y + inset, width, height);
                fill_rect(layer, place, EXPANDED_RADIUS - inset, lit, inner);
                let words = style(14.5, 600, Color::WHITE);
                let label = "Drop Files Here";
                let all = 27.0 + 8.0 + text.measure(label, &words);
                let (start, middle) = (x + (EXPANDED.0 - all) / 2.0, y + SHELF_HEIGHT / 2.0);
                let at = (start + 13.5, middle);
                picture_at(layer, Picture::Tray, at, 30.0, 1.0, inner);
                text.draw(layer, label, &words, start + 35.0, middle, None, inner);
                return;
            }
            for (index, tile) in frame.tiles.iter().enumerate() {
                shelf_tile(text, layer, frame, index, tile, (x, y), inner);
            }
            if frame.dropping && frame.tiles.len() < SHELF_ROOM {
                let cell = tile_place(frame.tiles.len());
                let place = Rect::new(x + cell.x, y + cell.y, TILE, TILE);
                fill_rect(layer, place, 12.0, lit, inner);
                glyph::draw(layer, Glyph::ArrowDown, place.center(), 1.3, blue(), inner);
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
                let day = frame.meeting.map(|m| m.day);
                calendar(text, layer, day, at, ts);
                let digits = Style {
                    tabular: true,
                    ..alert_style(Color::WHITE)
                };
                let value = match frame.minutes {
                    m if m > 0 => format!("{m}m"),
                    _ => "Now".to_string(),
                };
                let end = shape.x + shape.width - 12.0 - aside(frame, 2.0);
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
                let tint = phase_color(frame.countdown.phase);
                // Concentric with the pill's round end.
                glyph::draw(layer, ring, (shape.x + 16.0, middle), 1.12, tint, ts);
                let digits = Style {
                    tabular: true,
                    ..alert_style(tint)
                };
                let value = clock(frame.countdown.seconds);
                // Room for the indicator dot beside it.
                let end = shape.x + shape.width - 12.0 - aside(frame, 2.0);
                let start = end - text.measure(&value, &digits);
                text.draw(layer, &value, &digits, start, middle, None, ts);
            });
        }
        for (alpha, tint) in [
            (frame.download_alpha, blue()),
            (frame.shelf_alpha, Color::WHITE),
        ] {
            if alpha <= 0.001 {
                continue;
            }
            let (blur, _) = arriving(frame, alpha, ts);
            self.layered(canvas, alpha, blur, clip, ts, |text, layer| {
                let count;
                let value = if tint == Color::WHITE {
                    let at = (shape.x + 19.0, middle);
                    picture_at(layer, Picture::Tray, at, 23.0, 1.0, ts);
                    count = frame
                        .tiles
                        .iter()
                        .map(|t| t.count)
                        .sum::<usize>()
                        .to_string();
                    &count
                } else {
                    let at = (shape.x + 16.0, middle);
                    loading_ring(layer, frame, at, 0.76, tint, ts);
                    &frame.loading.amount
                };
                let digits = Style {
                    tabular: true,
                    ..alert_style(tint)
                };
                let end = shape.x + shape.width - 12.0 - aside(frame, 2.0);
                let start = end - text.measure(value, &digits);
                text.draw(layer, value, &digits, start, middle, None, ts);
            });
        }
        if let Some(alert) = frame.alert.filter(|_| frame.alert_alpha > 0.001) {
            let settled = frame.stage.shape(frame.alert_size);
            let (blur, zoom) = arriving(frame, frame.alert_alpha, ts);
            let inner = ts
                .pre_translate(WINDOW_WIDTH / 2.0, middle)
                .pre_scale(zoom, zoom)
                .pre_translate(-WINDOW_WIDTH / 2.0, -middle);
            let pulse = if alert.is_timer() { frame.pulse } else { 1.0 };
            let opacity = frame.alert_alpha * pulse;
            self.layered(canvas, opacity, blur, clip, ts, |text, layer| {
                alert_content(text, layer, frame, alert, (settled, middle), inner);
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

/// Blur, the settled card's corner, and how to draw content that is `alpha` of
/// the way in. It scales about the card's top center.
fn on_card(frame: &Frame<'_>, alpha: f32, ts: Transform) -> (f32, (f32, f32), Transform) {
    let (blur, zoom) = arriving(frame, alpha, ts);
    let (x, y) = frame.stage.card();
    let inner = ts
        .pre_translate(WINDOW_WIDTH / 2.0, y)
        .pre_scale(zoom, zoom)
        .pre_translate(-WINDOW_WIDTH / 2.0, -y);
    (blur, (x, y), inner)
}

/// What the end of a pill gives up to the dot, or to the microphone.
fn aside(frame: &Frame<'_>, dot: f32) -> f32 {
    lerp(dot, 12.0, frame.badge) * frame.dot_alpha
}

/// A place on the shelf, from the card's top-left corner.
pub fn tile_place(index: usize) -> Rect {
    Rect::new(17.0 + index as f32 * TILE_STEP, 16.0, TILE, TILE)
}

/// Where a stack's remove button is, from the card's top-left corner.
pub fn remove_place(index: usize) -> (f32, f32) {
    let cell = tile_place(index);
    (cell.x + 7.0, cell.y + 5.0)
}

/// The home card's buttons, from its top-left corner. The two with a word share
/// what the round ones leave.
pub fn home_buttons(can_mute: bool) -> impl Iterator<Item = (Control, Rect)> {
    const GAP: f32 = 8.0;
    let round = if can_mute { 2 } else { 1 };
    let row = EXPANDED.0 - 2.0 * HOME_INSET;
    let wide = (row - (HOME_BUTTON + GAP) * round as f32 - GAP) / 2.0;
    let mut x = HOME_INSET;
    let y = HOME_HEIGHT - HOME_INSET - HOME_BUTTON;
    let all = [
        (Control::Focus, wide),
        (Control::Timer, wide),
        (Control::Shelf, HOME_BUTTON),
        (Control::Microphone, HOME_BUTTON),
    ];
    all.into_iter()
        .take(2 + round)
        .map(move |(control, width)| {
            let place = Rect::new(x, y, width, HOME_BUTTON);
            x += width + GAP;
            (control, place)
        })
}

/// The microphone or its dot on a card, from the card's top-left corner.
pub fn mic_on_card(music: bool) -> (f32, f32) {
    // The shorter cards are rounder, with less room in the corner.
    let (right, y) = if music { (20.0, 18.0) } else { (28.0, 12.0) };
    (EXPANDED.0 - right, y)
}

fn picture_at(
    canvas: &mut PixmapMut,
    picture: Picture,
    (x, y): (f32, f32),
    side: f32,
    opacity: f32,
    ts: Transform,
) {
    let rect = Rect::new(x - side / 2.0, y - side / 2.0, side, side);
    picture::draw(canvas, picture, rect, 0.0, opacity, ts);
}

/// A calendar page with the day of the meeting on it.
fn calendar(
    text: &mut TextEngine,
    canvas: &mut PixmapMut,
    day: Option<u8>,
    (x, y): (f32, f32),
    ts: Transform,
) {
    picture_at(canvas, Picture::Calendar, (x, y), 21.0, 1.0, ts);
    if let Some(day) = day {
        let digits = style(10.0, 700, gray(0x1c));
        let day = day.to_string();
        let start = x - text.measure(&day, &digits) / 2.0;
        text.draw(canvas, &day, &digits, start, y + 2.4, None, ts);
    }
}

/// Systems say that something is worn, but not what it looks like.
fn device_picture(kind: OutputKind, name: &str) -> Picture {
    let name = name.to_lowercase();
    let in_ear = ["buds", "pods", "earphone"]
        .iter()
        .any(|w| name.contains(w));
    match kind {
        OutputKind::Headphones if in_ear && !name.contains("max") => Picture::Earbuds,
        OutputKind::Headphones => Picture::Headphones,
        OutputKind::BuiltIn | OutputKind::Other => Picture::Speaker,
    }
}

/// A stack of files, as Finder would show it, with its name below.
fn shelf_tile(
    text: &mut TextEngine,
    canvas: &mut PixmapMut,
    frame: &Frame<'_>,
    index: usize,
    tile: &Tile,
    (x, y): (f32, f32),
    ts: Transform,
) {
    let cell = tile_place(index);
    let center = (x + cell.x + TILE / 2.0, y + cell.y + TILE / 2.0);
    let on = frame.pressed == Some(Control::Tile(index));
    let size = if on { frame.press } else { 1.0 };
    let opacity = if frame.dragging == Some(index) {
        0.35
    } else {
        1.0
    };
    if tile.folder {
        picture_at(canvas, Picture::Folder, center, 48.0 * size, opacity, ts);
    } else {
        let side = 47.5 * size;
        let mut front = center;
        if tile.count > 1 {
            let behind = (center.0 + 3.0, center.1 - 2.0);
            picture_at(
                canvas,
                Picture::Page,
                behind,
                side * 0.97,
                opacity * 0.6,
                ts,
            );
            front = (center.0 - 2.0, center.1 + 1.0);
        }
        picture_at(canvas, Picture::Page, front, side, opacity, ts);
        let kind = style(11.0 * size, 700, with_alpha(gray(0x5c), opacity));
        let start = front.0 - text.measure(&tile.kind, &kind) / 2.0;
        text.draw(canvas, &tile.kind, &kind, start, front.1 + 9.0, None, ts);
    }
    let name = style(11.0, 500, gray(0x98));
    let (left, right) = (
        center.0 - TILE_STEP / 2.0 + 3.0,
        center.0 + TILE_STEP / 2.0 - 3.0,
    );
    let width = text.measure(&tile.name, &name);
    let long = width > right - left;
    let clip = Clip {
        left,
        right,
        fade_left: 0.0,
        fade_right: if long { 12.0 } else { 0.0 },
    };
    let start = if long { left } else { center.0 - width / 2.0 };
    let below = y + cell.y + TILE + 9.0;
    text.draw(canvas, &tile.name, &name, start, below, Some(clip), ts);

    let remove = Control::Remove(index);
    let near = [Some(Control::Tile(index)), Some(remove)];
    if near.contains(&frame.hover) && !frame.dropping {
        let at = remove_place(index);
        let at = (x + at.0, y + at.1);
        let r = REMOVE_RADIUS;
        let disc = Rect::new(at.0 - r, at.1 - r, 2.0 * r, 2.0 * r);
        let lit = frame.hover == Some(remove);
        fill_rect(canvas, disc, r, gray(if lit { 0x63 } else { 0x48 }), ts);
        glyph::draw(canvas, Glyph::Xmark, at, 0.62, Color::WHITE, ts);
    }
}

const PADDING: f32 = 14.0;
/// What an alert with a symbol and a name needs besides its two texts.
pub const NAMED: f32 = 2.0 * PADDING + 18.0 + 8.0 + 12.0;

/// HIG: medium weight or heavier for text this small.
pub fn quiet_style() -> Style {
    style(12.5, 500, gray(0x8e))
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
    let right = pill.x + pill.width - TITLES_RIGHT - aside(frame, 3.0);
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
    let (left, right) = (
        pill.x + PADDING,
        pill.x + pill.width - PADDING - 10.0 * frame.badge * frame.dot_alpha,
    );
    let tint = alert_color(alert);
    let at = (left + 9.0, middle);
    let mut ending = |canvas: &mut PixmapMut, value: &str, style: &Style| {
        let start = right - text.measure(value, style);
        text.draw(canvas, value, style, start, middle, None, ts);
        start
    };
    let (words, percent, words_color) = match alert {
        Alert::Charging(p) => ("Charging", p, Color::WHITE),
        Alert::LowBattery(p) => ("Low Battery", p, Color::WHITE),
        Alert::OnBattery(p) => ("On Battery", p, Color::WHITE),
        Alert::FullyCharged => ("Fully Charged", 100, tint),
        Alert::Update | Alert::Updated | Alert::UpdateFailed => {
            let (icon, icon_tint) = match alert {
                Alert::Update => (Glyph::ArrowDown, tint),
                Alert::Updated => (Glyph::Check, tint),
                _ => (Glyph::Xmark, red()),
            };
            glyph::draw(canvas, icon, at, 1.0, icon_tint, ts);
            let housing = frame.stage.notch.is_some();
            let (name, verb) = about_app(alert, frame.version, housing).unwrap_or_default();
            let end = ending(canvas, verb, &alert_style(tint));
            named(text, canvas, frame, &name, (left, end, middle), ts);
            return;
        }
        Alert::Meeting => {
            let when = match frame.minutes {
                m if m > 0 => format!("in {m} min"),
                _ => "Now".to_string(),
            };
            let end = ending(canvas, &when, &quiet_style());
            calendar(text, canvas, frame.meeting.map(|m| m.day), at, ts);
            let title = frame.meeting.map_or("", |m| m.title.as_str());
            named(text, canvas, frame, title, (left, end, middle), ts);
            return;
        }
        Alert::Download => {
            loading_ring(canvas, frame, at, 0.76, tint, ts);
            let amount = Style {
                tabular: true,
                ..alert_style(tint)
            };
            let end = ending(canvas, &frame.loading.amount, &amount);
            let name = &frame.loading.name;
            named(text, canvas, frame, name, (left, end, middle), ts);
            return;
        }
        Alert::Downloaded => {
            glyph::draw(canvas, Glyph::Check, at, 1.0, tint, ts);
            let end = ending(canvas, frame.arrived.verb(), &alert_style(tint));
            let name = &frame.arrived.name;
            named(text, canvas, frame, name, (left, end, middle), ts);
            return;
        }
        Alert::ShelfFull => {
            picture_at(canvas, Picture::Tray, at, 23.0, 1.0, ts);
            ending(canvas, "Shelf Full", &alert_style(tint));
            return;
        }
        Alert::Microphone => {
            let muted = frame.muted;
            let (tint, state) = if muted {
                (red(), "Muted")
            } else {
                (Color::WHITE, "On")
            };
            let icon = Glyph::Microphone { muted };
            glyph::draw(canvas, icon, at, 1.0, tint, ts);
            ending(canvas, state, &alert_style(tint));
            return;
        }
        Alert::TimerDone | Alert::Break | Alert::Focus | Alert::FocusDone => {
            glyph::draw(canvas, Glyph::Ring { fraction: 1.0 }, at, 1.12, tint, ts);
            let words = match alert {
                Alert::Break => "Break Time",
                Alert::Focus => "Focus Time",
                Alert::FocusDone => "Focus Done",
                _ => "Timer Done",
            };
            ending(canvas, words, &alert_style(tint));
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
            glyph::draw(canvas, icon, at, 1.0, Color::WHITE, ts);
            // Beside a housing there is less than the full length.
            let room = frame.stage.notch.map_or(90.0, |n| {
                (right - (WINDOW_WIDTH + n.width) / 2.0 - 6.0).clamp(0.0, 90.0)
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
            let picture = device_picture(kind, frame.output_name);
            picture_at(canvas, picture, at, 23.0, 1.0, ts);
            let end = match frame.output_battery {
                Some(percent) => {
                    let color = if percent <= 20 { red() } else { Color::WHITE };
                    charge(text, canvas, percent, color, (right, middle), ts)
                }
                None => ending(canvas, "Connected", &quiet_style()),
            };
            // Beside a housing a cut-off name says less than none.
            let white = alert_style(Color::WHITE);
            let room = name_end(frame, end) - left - NAME_INSET;
            if frame.stage.notch.is_none() || text.measure(frame.output_name, &white) <= room {
                let name = frame.output_name;
                named(text, canvas, frame, name, (left, end, middle), ts);
            }
            return;
        }
    };
    let words_style = alert_style(words_color);
    text.draw(canvas, words, &words_style, left, middle, None, ts);
    charge(text, canvas, percent, tint, (right, middle), ts);
}

/// Where a name starts, after its symbol.
const NAME_INSET: f32 = 18.0 + 8.0;

/// Where a name has to end: before the housing, or before what follows it.
fn name_end(frame: &Frame<'_>, next: f32) -> f32 {
    match frame.stage.notch {
        Some(n) => (WINDOW_WIDTH - n.width) / 2.0 - 6.0,
        None => next - 8.0,
    }
}

/// A name after a symbol. It fades out when it is too long.
fn named(
    text: &mut TextEngine,
    canvas: &mut PixmapMut,
    frame: &Frame<'_>,
    name: &str,
    (left, next, middle): (f32, f32, f32),
    ts: Transform,
) {
    let (start, limit) = (left + NAME_INSET, name_end(frame, next));
    let white = alert_style(Color::WHITE);
    let long = text.measure(name, &white) > limit - start;
    let clip = Clip {
        left: start,
        right: limit,
        fade_left: 0.0,
        fade_right: if long { 16.0 } else { 0.0 },
    };
    text.draw(canvas, name, &white, start, middle, Some(clip), ts);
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

/// The microphone or camera dot, or the microphone itself once there is something
/// to say about it: at the right end of a pill, and at the top right of a card.
fn indicator(canvas: &mut PixmapMut, frame: &Frame<'_>, shape: Rect, grown: f32, ts: Transform) {
    if frame.dot_alpha <= 0.001 {
        return;
    }
    let middle = shape.y + shape.height / 2.0;
    let card = mic_on_card(frame.music_card);
    let x = shape.x + shape.width - lerp(lerp(6.0, 11.0, frame.badge), EXPANDED.0 - card.0, grown);
    let y = lerp(middle, shape.y + frame.stage.drop() + card.1, grown);
    // Nothing is drawn where the camera housing is.
    let half = lerp(2.5, 4.5, frame.badge);
    let hidden = frame
        .stage
        .notch
        .is_some_and(|n| x - half < (WINDOW_WIDTH + n.width) / 2.0 && y - half < n.height);
    if hidden {
        return;
    }
    if let Some(path) = PathBuilder::from_circle(x, y, 2.5) {
        let color = with_alpha(frame.dot, frame.dot_alpha * (1.0 - frame.badge));
        shape::fill(canvas, &path, color, ts);
    }
    if frame.badge > 0.001 {
        let color = if frame.muted { red() } else { orange() };
        let color = with_alpha(color, frame.dot_alpha * frame.badge);
        let icon = Glyph::Microphone { muted: frame.muted };
        let size = if frame.blur {
            lerp(0.4, 0.8, frame.badge)
        } else {
            0.8
        };
        glyph::draw(canvas, icon, (x, y), size, color, ts);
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
            picture::draw(canvas, Picture::Cover, rect, radius, opacity, ts);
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
            assert_eq!(stage.radius(timer, timer.1), SHORT_HEIGHT / 2.0);
            // The buttons share the center of the card's round end.
            assert_eq!(PAUSE.0, SHORT_HEIGHT / 2.0);
            let shelf = stage.shelf_card();
            assert_eq!(stage.radius(shelf, shelf.1), EXPANDED_RADIUS);
        }
        assert_eq!(Stage::default().radius((118.0, 30.0), 164.0), 15.0);
    }

    #[test]
    fn the_circle_reads_in_two_digits() {
        for (seconds, short) in [
            (0, "0"),
            (59, "59"),
            (60, "1"),
            (61, "2"),
            (5940, "99"),
            (5941, "2h"),
        ] {
            assert_eq!(short_clock(seconds), short);
        }
    }

    #[test]
    fn a_full_shelf_fits_its_card() {
        let last = tile_place(SHELF_ROOM - 1);
        assert_eq!(last.x + last.width, EXPANDED.0 - tile_place(0).x);
        let (x, y) = remove_place(0);
        assert!(x >= REMOVE_RADIUS && y >= REMOVE_RADIUS);
    }

    const NOTCHED: Stage = Stage {
        notch: Some(Notch {
            width: 179.0,
            height: 32.0,
        }),
    };

    #[test]
    fn a_camera_housing_hides_the_idle_pill_and_covers_no_content() {
        // An Air, a Pro, and a Pro whose display is set to show the most.
        for (width, height) in [(179.0, 32.0), (185.0, 32.0), (221.0, 39.0)] {
            let stage = Stage {
                notch: Some(Notch { width, height }),
            };
            let housing = stage.shape((width, height));
            let idle = stage.shape(stage.idle());
            assert_eq!(idle.y, 0.0);
            assert!(idle.x > housing.x && idle.height < housing.height);
            // Artwork (28 wide with its margin) and waveform fit beside it.
            let compact = stage.shape(stage.compact());
            assert!(compact.x + 28.0 < housing.x);
            // The card's topmost content starts 17 below its origin.
            assert!(stage.card().1 + 17.0 > housing.height);
            assert!(stage.expanded().1 < capsule_core::WINDOW_HEIGHT);
            // The split circle stays in the window beside the widest pills.
            for pill in [stage.compact(), stage.timer(true)] {
                let pill = stage.shape(pill);
                let circle = stage.bubble(pill, BUBBLE + BUBBLE_GAP);
                assert_eq!(circle.x, pill.x + pill.width + BUBBLE_GAP);
                assert!(circle.x + circle.width < WINDOW_WIDTH);
            }
        }
    }
}
