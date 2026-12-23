// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{Color, PixmapMut, Transform};
use cosmic_text::{
    Attrs, Buffer, CacheKeyFlags, Family, FeatureTag, FontFeatures, FontSystem, LayoutGlyph,
    Metrics, Shaping, SwashCache, SwashContent, SwashImage, Weight, Wrap,
};
use std::collections::HashMap;
use std::rc::Rc;
use tiny_skia::PremultipliedColorU8;

/// Apple's license does not allow shipping San Francisco to other systems.
#[cfg(not(target_os = "macos"))]
const INTER: &[u8] = include_bytes!("../../../assets/Inter.ttf");

const MAX_LINES: usize = 128;
const MAX_GLYPHS: usize = 1024;
const MAX_GLYPH_BYTES: usize = 8 * 1024 * 1024;
/// Titles come from other programs; nothing this long is ever visible.
const MAX_CHARS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    pub size: f32,
    /// 400, 500, 600, or 700
    pub weight: u16,
    pub color: Color,
    /// Fraction of the font size, such as -0.01.
    pub tracking: f32,
    /// Fixed-width digits, so times do not jitter.
    pub tabular: bool,
}

/// Limits text horizontally. Glyphs fade out over `fade_left` and `fade_right`
/// inside the edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clip {
    pub left: f32,
    pub right: f32,
    pub fade_left: f32,
    pub fade_right: f32,
}

impl Clip {
    /// How much of the text shows at the logical position `x`.
    fn coverage(&self, x: f32) -> f32 {
        if x < self.left || x > self.right {
            return 0.0;
        }
        let ramp = |distance: f32, fade: f32| {
            if fade > 0.0 {
                (distance / fade).min(1.0)
            } else {
                1.0
            }
        };
        ramp(x - self.left, self.fade_left) * ramp(self.right - x, self.fade_right)
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct LineKey {
    text: String,
    size: u32,
    weight: u16,
    tracking: u32,
    tabular: bool,
}

struct Line {
    glyphs: Vec<LayoutGlyph>,
    /// Left edge of the leftmost glyph, which is not zero for every script.
    start: f32,
    width: f32,
    cap_height: f32,
}

/// Loads fonts once and caches shaped lines and rasterized glyphs.
pub struct TextEngine {
    fonts: FontSystem,
    /// Only used to rasterize; images are cached here so that they are bounded.
    raster: SwashCache,
    family: Option<String>,
    lines: HashMap<LineKey, Rc<Line>>,
    glyphs: HashMap<cosmic_text::CacheKey, Option<Rc<SwashImage>>>,
    glyph_bytes: usize,
}

impl TextEngine {
    pub fn new() -> Self {
        let mut fonts = FontSystem::new();
        let family = primary_family(&mut fonts);
        Self {
            fonts,
            raster: SwashCache::new(),
            family,
            lines: HashMap::new(),
            glyphs: HashMap::new(),
            glyph_bytes: 0,
        }
    }

    /// Width of a single line.
    pub fn measure(&mut self, text: &str, style: &Style) -> f32 {
        self.line(text, style).map_or(0.0, |line| line.width)
    }

    /// Draws one line starting at `x`, its cap height centered on `center_y`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        canvas: &mut PixmapMut,
        text: &str,
        style: &Style,
        x: f32,
        center_y: f32,
        clip: Option<Clip>,
        ts: Transform,
    ) {
        let scale = ts.sx;
        if style.color.alpha() <= 0.0 || !(scale > 0.0 && x.is_finite() && center_y.is_finite()) {
            return;
        }
        let Some(line) = self.line(text, style) else {
            return;
        };
        let origin = ts.tx + (x - line.start) * scale;
        let baseline = (ts.ty + (center_y + line.cap_height / 2.0) * ts.sy).round();
        for glyph in &line.glyphs {
            let mut physical = glyph.physical((origin, baseline), scale);
            // Hinting would make glyphs jiggle while text scrolls or scales.
            physical.cache_key.flags |= CacheKeyFlags::DISABLE_HINTING;
            let Some(image) = self.image(physical.cache_key) else {
                continue;
            };
            let left = physical.x + image.placement.left;
            let top = physical.y - image.placement.top;
            blit(canvas, &image, (left, top), style.color, |px| {
                clip.map_or(1.0, |c| c.coverage((px as f32 + 0.5 - ts.tx) / scale))
            });
        }
    }

    fn line(&mut self, text: &str, style: &Style) -> Option<Rc<Line>> {
        if text.is_empty() || !(style.size > 0.0 && style.size < 500.0) {
            return None;
        }
        let key = LineKey {
            text: text
                .chars()
                .take(MAX_CHARS)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect(),
            size: style.size.to_bits(),
            weight: style.weight,
            tracking: style.tracking.to_bits(),
            tabular: style.tabular,
        };
        if let Some(line) = self.lines.get(&key) {
            return Some(line.clone());
        }

        let mut attrs = Attrs::new()
            .family(
                self.family
                    .as_deref()
                    .map_or(Family::SansSerif, Family::Name),
            )
            .weight(Weight(style.weight));
        let tracking = style.tracking + optical_tracking(style.size);
        if tracking != 0.0 {
            attrs = attrs.letter_spacing(tracking);
        }
        if style.tabular {
            let mut features = FontFeatures::new();
            features.enable(FeatureTag::new(b"tnum"));
            attrs = attrs.font_features(features);
        }
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(style.size, style.size * 1.3));
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, None);
        buffer.set_text(&key.text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        let (glyphs, width) = buffer
            .layout_runs()
            .next()
            .map(|run| (run.glyphs.to_vec(), run.line_w))?;
        let start = glyphs.iter().map(|g| g.x).fold(f32::INFINITY, f32::min);
        let line = Rc::new(Line {
            start: if start.is_finite() { start } else { 0.0 },
            width,
            cap_height: self.cap_height(style),
            glyphs,
        });
        if self.lines.len() >= MAX_LINES {
            self.lines.clear();
        }
        self.lines.insert(key, line.clone());
        Some(line)
    }

    /// Taken from the primary font, so that a line containing fallback scripts
    /// keeps the same baseline as its neighbors.
    fn cap_height(&mut self, style: &Style) -> f32 {
        let family = self
            .family
            .as_deref()
            .map_or(Family::SansSerif, Family::Name);
        let query = cosmic_text::fontdb::Query {
            families: &[family],
            weight: Weight(style.weight),
            ..Default::default()
        };
        let ratio = self
            .fonts
            .db()
            .query(&query)
            .and_then(|id| self.fonts.get_font(id, Weight(style.weight)))
            .map(|font| {
                let m = font.as_swash().metrics(&[]);
                m.cap_height / f32::from(m.units_per_em.max(1))
            })
            .filter(|ratio| *ratio > 0.3 && *ratio < 1.0)
            .unwrap_or(0.72);
        ratio * style.size
    }

    fn image(&mut self, key: cosmic_text::CacheKey) -> Option<Rc<SwashImage>> {
        if let Some(image) = self.glyphs.get(&key) {
            return image.clone();
        }
        let image = self
            .raster
            .get_image_uncached(&mut self.fonts, key)
            .map(Rc::new);
        if self.glyphs.len() >= MAX_GLYPHS || self.glyph_bytes >= MAX_GLYPH_BYTES {
            self.glyphs.clear();
            self.glyph_bytes = 0;
        }
        self.glyph_bytes += image.as_ref().map_or(0, |i| i.data.len());
        self.glyphs.insert(key, image.clone());
        image
    }
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// San Francisco's default spacing suits headlines. The system loosens it for
/// body sizes; loading the file directly does not, so do it here.
fn optical_tracking(size: f32) -> f32 {
    if cfg!(target_os = "macos") && (13.0..17.0).contains(&size) {
        0.025
    } else {
        0.0
    }
}

#[cfg(target_os = "macos")]
fn primary_family(fonts: &mut FontSystem) -> Option<String> {
    use cosmic_text::fontdb::Source;
    fonts.db().faces().find_map(|face| {
        let path = match &face.source {
            Source::File(path) | Source::SharedFile(path, _) => path,
            Source::Binary(_) => return None,
        };
        path.ends_with("SFNS.ttf")
            .then(|| face.families.first().map(|f| f.0.clone()))?
    })
}

#[cfg(not(target_os = "macos"))]
fn primary_family(fonts: &mut FontSystem) -> Option<String> {
    use cosmic_text::fontdb::Source;
    let ids = fonts
        .db_mut()
        .load_font_source(Source::Binary(std::sync::Arc::new(INTER)));
    let face = fonts.db().face(*ids.first()?)?;
    face.families.first().map(|f| f.0.clone())
}

/// Blends a glyph over the canvas. `column` says how visible each canvas column is.
fn blit(
    canvas: &mut PixmapMut,
    image: &SwashImage,
    (left, top): (i32, i32),
    color: Color,
    column: impl Fn(i32) -> f32,
) {
    let bytes = match image.content {
        SwashContent::Mask => 1,
        SwashContent::Color => 4,
        SwashContent::SubpixelMask => return,
    };
    let width = image.placement.width as usize;
    if width == 0 {
        return;
    }
    let (canvas_w, canvas_h) = (canvas.width() as i32, canvas.height() as i32);
    let tint = [color.red(), color.green(), color.blue()].map(|c| c * 255.0);
    let pixels = canvas.pixels_mut();
    let visible: Vec<f32> = (0..width)
        .map(|i| {
            let x = left.saturating_add(i as i32);
            if x < 0 || x >= canvas_w {
                0.0
            } else {
                column(x) * color.alpha()
            }
        })
        .collect();
    for (row, source) in image.data.chunks_exact(width * bytes).enumerate() {
        let y = top.saturating_add(row as i32);
        if y < 0 || y >= canvas_h {
            continue;
        }
        for (i, texel) in source.chunks_exact(bytes).enumerate() {
            let strength = visible[i];
            if strength <= 0.0 {
                continue;
            }
            // A mask takes the text color; an emoji keeps its own.
            let (rgb, alpha) = match texel {
                [r, g, b, a] => (
                    [f32::from(*r), f32::from(*g), f32::from(*b)],
                    f32::from(*a) / 255.0 * strength,
                ),
                _ => (tint, f32::from(texel[0]) / 255.0 * strength),
            };
            if alpha <= 0.0 {
                continue;
            }
            let at = y as usize * canvas_w as usize + (left + i as i32) as usize;
            let under = pixels[at];
            let keep = 1.0 - alpha;
            let over = |c: f32, d: u8| (c * alpha + f32::from(d) * keep + 0.5) as u8;
            let a = over(255.0, under.alpha());
            if let Some(out) = PremultipliedColorU8::from_rgba(
                over(rgb[0], under.red()).min(a),
                over(rgb[1], under.green()).min(a),
                over(rgb[2], under.blue()).min(a),
                a,
            ) {
                pixels[at] = out;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pixmap;

    fn style(weight: u16) -> Style {
        Style {
            size: 14.5,
            weight,
            color: Color::WHITE,
            tracking: 0.0,
            tabular: false,
        }
    }

    fn ink(engine: &mut TextEngine, style: &Style, clip: Option<Clip>) -> u64 {
        let mut canvas = Pixmap::new(400, 60).expect("canvas");
        engine.draw(
            &mut canvas.as_mut(),
            "Going to Babble On",
            style,
            10.0,
            15.0,
            clip,
            Transform::from_scale(2.0, 2.0),
        );
        canvas.pixels().iter().map(|p| u64::from(p.alpha())).sum()
    }

    #[test]
    fn measure_grows_with_text_and_digits_can_be_tabular() {
        let mut engine = TextEngine::new();
        let s = style(400);
        assert_eq!(engine.measure("", &s), 0.0);
        let short = engine.measure("Babble", &s);
        assert!(short > 20.0);
        assert!(engine.measure("Babble On", &s) > short);
        let tabular = Style { tabular: true, ..s };
        let (ones, eights) = (
            engine.measure("1:11", &tabular),
            engine.measure("8:88", &tabular),
        );
        assert!((ones - eights).abs() < 0.01);
    }

    #[test]
    fn weights_differ() {
        let mut engine = TextEngine::new();
        let regular = ink(&mut engine, &style(400), None);
        let bold = ink(&mut engine, &style(700), None);
        assert!(bold > regular * 11 / 10, "{regular} {bold}");
    }

    #[test]
    fn alpha_and_clip_are_honored() {
        let mut engine = TextEngine::new();
        let solid = ink(&mut engine, &style(400), None);
        let mut faint = style(400);
        faint.color.set_alpha(0.5);
        assert!(ink(&mut engine, &faint, None) < solid * 6 / 10);
        let clip = Clip {
            left: 0.0,
            right: 40.0,
            fade_left: 0.0,
            fade_right: 10.0,
        };
        assert!(ink(&mut engine, &style(400), Some(clip)) < solid / 2);
    }
}
