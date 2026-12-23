// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Layout and drawing. Takes a finished description of one frame.

use crate::model::Alert;
use capsule_core::{Canvas, Notch, NowPlaying, Rect, WINDOW_WIDTH};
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

    pub fn note(&self) -> (f32, f32) {
        self.notch
            .map_or((150.0, 30.0), |n| (n.width + 12.0, n.height + 28.0))
    }

    pub fn expanded(&self) -> (f32, f32) {
        (EXPANDED.0, EXPANDED.1 + self.drop())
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

    /// 0 for a pill, 1 for the full card.
    fn grown(&self, height: f32) -> f32 {
        let pill = self.rest() + 2.0;
        ((height - pill) / (self.expanded().1 - pill)).clamp(0.0, 1.0)
    }

    fn radius(&self, (width, height): (f32, f32)) -> f32 {
        let small = if self.notch.is_some() { 10.0 } else { 16.0 };
        let half = width.min(height) / 2.0;
        half.min(lerp(small, EXPANDED_RADIUS, self.grown(height)))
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
    pub note_alpha: f32,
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
        let radius = stage.radius((frame.width, frame.height));
        let grown = stage.grown(shape.height);
        // A pill has no shadow, so only the rows it covers need any work. It
        // redraws for hours while music plays, and this is most of its cost.
        let height = if grown > 0.0 {
            canvas.height
        } else {
            (((shape.y + shape.height + 1.0) * scale).ceil() as u32).min(canvas.height)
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
        if frame.lens && frame.note_alpha < 0.5 && stage.notch.is_none() {
            let y = shape.y + lerp(15.0, 19.0, grown);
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
        self.shared(&mut target, frame, shape, grown, &path, ts);
        self.activities(&mut target, frame, shape, &path, ts);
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
        let wave = lerp_rect(
            Rect::new(right - 25.5, middle - 6.0, 15.0, 12.0),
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

    fn activities(
        &mut self,
        canvas: &mut PixmapMut,
        frame: &Frame<'_>,
        shape: Rect,
        clip: &Path,
        ts: Transform,
    ) {
        let middle = shape.y + shape.height / 2.0;
        if let Some(alert) = frame.alert.filter(|_| frame.alert_alpha > 0.001) {
            let (label, percent, color) = match alert {
                Alert::Charging(p) => ("Charging", p, Color::from_rgba8(0x30, 0xd1, 0x58, 255)),
                Alert::LowBattery(p) => {
                    ("Low Battery", p, Color::from_rgba8(0xff, 0x45, 0x3a, 255))
                }
            };
            let settled = frame.stage.shape(frame.stage.alert());
            let left = settled.x;
            self.layered(canvas, frame.alert_alpha, 0.0, clip, ts, |text, layer| {
                let white = style(12.5, 600, Color::WHITE);
                text.draw(layer, label, &white, left + 14.0, middle, None, ts);
                let center = (left + settled.width - 14.0 - 12.5, middle);
                glyph::draw(layer, Glyph::Battery { percent }, center, 1.0, color, ts);
                let value = format!("{percent}%");
                let tinted = Style {
                    tabular: true,
                    ..style(12.5, 600, color)
                };
                let x = center.0 - 12.5 - 6.0 - text.measure(&value, &tinted);
                text.draw(layer, &value, &tinted, x, middle, None, ts);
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
            assert_eq!(stage.radius(stage.expanded()), EXPANDED_RADIUS);
        }
        assert_eq!(Stage::default().radius((118.0, 30.0)), 15.0);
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
    }
}
