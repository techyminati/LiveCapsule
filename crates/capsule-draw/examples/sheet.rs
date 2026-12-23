// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Writes every primitive at scales 2 and 3 to the PNG named by the argument.

use capsule_core::Rect;
use capsule_draw::glyph::{self, Glyph};
use capsule_draw::text::{Clip, Style, TextEngine};
use capsule_draw::{artwork::Artwork, shape, waveform, Color, Pixmap, PixmapMut, Transform};

fn gray(level: u8) -> Color {
    Color::from_rgba8(level, level, level, 255)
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

/// Stripes and blocks, so that shimmer and cropping show.
fn art() -> Option<Artwork> {
    let img = image::RgbaImage::from_fn(600, 600, |x, y| {
        if y < 360 {
            image::Rgba([110, 140 + (x / 12 % 2 * 40) as u8, 210, 255])
        } else {
            image::Rgba([190, 60, 40, 255])
        }
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    img.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
    Artwork::decode(bytes.get_ref())
}

fn bar(c: &mut PixmapMut, rect: Rect, color: Color, ts: Transform) {
    if let Some(path) = shape::continuous_rect(rect, rect.height / 2.0) {
        shape::fill(c, &path, color, ts);
    }
}

fn card(c: &mut PixmapMut, text: &mut TextEngine, art: &Artwork, ts: Transform) {
    let card = Rect::new(0.0, 0.0, 309.0, 164.0);
    shape::shadow(
        c,
        card,
        38.0,
        10.0,
        28.0,
        Color::from_rgba8(0, 0, 0, 89),
        ts,
    );
    if let Some(path) = shape::continuous_rect(card, 38.0) {
        shape::fill(c, &path, Color::BLACK, ts);
    }
    art.draw(c, Rect::new(17.0, 17.0, 54.0, 54.0), 12.0, 1.0, ts);
    let mut title = style(14.5, 700, Color::WHITE);
    title.tracking = -0.01;
    text.draw(c, "Going to Babble On", &title, 82.0, 45.5, None, ts);
    let artist = style(14.5, 400, Color::from_rgba8(0x8e, 0x8e, 0x93, 255));
    text.draw(c, "The Strokes", &artist, 82.0, 63.0, None, ts);
    let accent = art.accent();
    waveform::draw(
        c,
        Rect::new(269.0, 38.0, 18.0, 12.0),
        waveform::RESTING,
        accent,
        ts,
    );

    let mut time = style(11.5, 500, Color::from_rgba8(0x98, 0x98, 0x9d, 255));
    time.tabular = true;
    text.draw(c, "2:35", &time, 17.0, 92.0, None, ts);
    let remaining = "\u{2212}1:31";
    let x = 309.0 - 17.0 - text.measure(remaining, &time);
    text.draw(c, remaining, &time, x, 92.0, None, ts);
    bar(
        c,
        Rect::new(51.0, 89.25, 200.0, 5.5),
        Color::from_rgba8(255, 255, 255, 31),
        ts,
    );
    bar(c, Rect::new(51.0, 89.25, 134.0, 5.5), gray(0x80), ts);

    for (g, x) in [
        (Glyph::Previous, 73.0),
        (Glyph::Pause, 154.0),
        (Glyph::Next, 235.0),
    ] {
        glyph::draw(c, g, (x, 131.0), 1.0, gray(0xdc), ts);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args().nth(1).ok_or("usage: sheet <output.png>")?;
    let art = art().ok_or("artwork")?;
    let mut text = TextEngine::new();
    let mut sheet = Pixmap::new(1100, 1400).ok_or("sheet")?;
    sheet.fill(Color::from_rgba8(200, 210, 228, 255));
    let c = &mut sheet.as_mut();

    for (scale, y) in [(3.0, 10.0), (2.0, 560.0)] {
        let ts = Transform::from_scale(scale, scale).post_translate(20.0, y);
        card(c, &mut text, &art, ts);
    }

    // Compact and idle pills, then the rest of the primitives, at scale 3.
    let ts = Transform::from_scale(3.0, 3.0).post_translate(20.0, 940.0);
    bar(c, Rect::new(0.0, 0.0, 118.0, 30.0), Color::BLACK, ts);
    art.draw(c, Rect::new(10.0, 6.0, 18.0, 18.0), 5.0, 1.0, ts);
    waveform::draw(
        c,
        Rect::new(92.5, 9.0, 15.0, 12.0),
        waveform::RESTING,
        art.accent(),
        ts,
    );
    bar(c, Rect::new(130.0, 0.0, 58.0, 30.0), Color::BLACK, ts);
    bar(c, Rect::new(200.0, 0.0, 150.0, 30.0), Color::BLACK, ts);
    text.draw(
        c,
        "Charging",
        &style(12.5, 600, Color::WHITE),
        212.0,
        15.0,
        None,
        ts,
    );
    let green = Color::from_rgba8(0x30, 0xd1, 0x58, 255);
    glyph::draw(
        c,
        Glyph::Battery { percent: 70 },
        (325.0, 15.0),
        1.0,
        green,
        ts,
    );

    let ts = Transform::from_scale(2.0, 2.0).post_translate(20.0, 1060.0);
    bar(c, Rect::new(0.0, 0.0, 540.0, 160.0), Color::BLACK, ts);
    glyph::draw(c, Glyph::Play, (30.0, 30.0), 1.0, gray(0xdc), ts);
    glyph::draw(c, Glyph::MusicNote, (70.0, 30.0), 1.0, gray(0x8e), ts);
    let fallback = "Fallback: 音楽 한글 العربية שלום 🎵🔥 é";
    let white = style(14.5, 700, Color::WHITE);
    text.draw(c, fallback, &white, 100.0, 30.0, None, ts);
    let long = "A very long title that has to fade out at both of its edges instead of being cut";
    let clip = Clip {
        left: 20.0,
        right: 300.0,
        fade_left: 16.0,
        fade_right: 24.0,
    };
    text.draw(c, long, &white, 10.5, 65.0, Some(clip), ts);
    for (i, weight) in [400, 500, 600, 700].into_iter().enumerate() {
        let y = 95.0 + i as f32 * 18.0;
        text.draw(
            c,
            "Weight 0123456789 Hamburgefons",
            &style(14.5, weight, Color::WHITE),
            20.0,
            y,
            None,
            ts,
        );
    }

    sheet.save_png(out)?;
    Ok(())
}
