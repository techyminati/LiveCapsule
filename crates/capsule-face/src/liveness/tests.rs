// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Made-up heads, faces and rooms. None of it replaces a try with a camera.

use super::{
    device, geometry,
    glare::{analyze, Crop, Glare, Mask},
    motion,
    sample::{Pt, Sample},
    Cue, Liveness, Reading, Verdict,
};
use crate::{Face, Frame, Landmarks, Point, Pose};
use capsule_core::Rect;
use std::{
    f64::consts::{PI, TAU},
    time::{Duration, Instant},
};

/// A generator with a seed, so that a failure can be repeated.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn gauss(&mut self, std: f64) -> f64 {
        let u = self.range(0.0001, 0.9999);
        (-2.0 * u.ln()).sqrt() * (TAU * self.range(0.0, 1.0)).cos() * std
    }
}

// Heads.

/// A flat face, y up, 140 between the eyes, its parts in the order of a sample:
/// left eye, right eye, left brow, right brow, lips, nose.
const TEMPLATE: [&[Pt]; 6] = [
    &[(-80.0, -5.0), (-75.0, 5.0), (-65.0, 5.0), (-60.0, -5.0)],
    &[(60.0, -5.0), (65.0, 5.0), (75.0, 5.0), (80.0, -5.0)],
    &[(-85.0, 20.0), (-72.0, 26.0), (-58.0, 22.0)],
    &[(58.0, 22.0), (72.0, 26.0), (85.0, 20.0)],
    &[
        (-25.0, -95.0),
        (-12.0, -105.0),
        (0.0, -108.0),
        (12.0, -105.0),
        (25.0, -95.0),
        (0.0, -90.0),
    ],
    // Tip and wings, and the ridge above them.
    &[
        (-5.0, -35.0),
        (0.0, -45.0),
        (5.0, -35.0),
        (0.0, -10.0),
        (0.0, -22.0),
        (0.0, -32.0),
    ],
];
/// Toward the camera, per part.
const DEPTH: [f64; 6] = [0.0, 0.0, 2.0, 2.0, 4.0, 24.0];

fn head(at: Instant, yaw: f64, mut point: impl FnMut(usize, usize, Pt) -> Pt) -> Sample {
    let parts = std::array::from_fn(|part| {
        TEMPLATE[part]
            .iter()
            .enumerate()
            .map(|(i, &base)| point(part, i, base))
            .collect()
    });
    Sample {
        at,
        parts,
        eye_distance: Some(140.0),
        yaw: Some(yaw as f32),
        eye_openness: Some(0.35),
        nose_offset: Some(0.0),
        reliable: true,
        device: None,
        glare: None,
    }
}

const FRAMES: usize = 20;

fn sequence(mut make: impl FnMut(Instant, usize, f64) -> Sample) -> Vec<Sample> {
    let start = Instant::now();
    (0..FRAMES)
        .map(|i| {
            let t = i as f64 / (FRAMES - 1) as f64;
            make(start + Duration::from_secs_f64(t), i, t)
        })
        .collect()
}

/// Everything a flat picture can do while facing the camera: turn in the plane,
/// grow, slide and shear.
fn wobbled_photo(noise: f64, seed: u64) -> Vec<Sample> {
    let mut rng = Rng(seed);
    sequence(|at, _, t| {
        let turn = 0.05 * (t * TAU * 0.7).sin();
        let scale = 1.0 + 0.01 * (t * TAU * 0.5).sin();
        let slide = (3.0 * (t * TAU * 0.3).sin(), 2.0 * (t * TAU * 0.4).cos());
        let shear = 0.018 * (t * TAU * 0.9).sin();
        head(at, turn, |_, _, (x, y)| {
            let x = x + shear * y;
            (
                (x * turn.cos() - y * turn.sin()) * scale + slide.0 + rng.gauss(noise),
                (x * turn.sin() + y * turn.cos()) * scale + slide.1 + rng.gauss(noise),
            )
        })
    })
}

/// A picture held still: the whole face jitters together, each point a little.
fn still_photo(noise: f64, seed: u64) -> Vec<Sample> {
    let mut rng = Rng(seed);
    sequence(|at, _, _| {
        let all = (rng.gauss(noise), rng.gauss(noise));
        head(at, 0.0, |_, _, (x, y)| {
            (
                x + all.0 + rng.gauss(noise / 4.0),
                y + all.1 + rng.gauss(noise / 4.0),
            )
        })
    })
}

/// A solid head turning a few degrees, its mouth and brows moving on their own.
fn live_head(noise: f64, seed: u64) -> Vec<Sample> {
    let mut rng = Rng(seed);
    sequence(|at, _, t| {
        let yaw = 0.18 * (t * TAU * 0.6).sin();
        let mut sample = head(at, yaw, |part, i, (mut x, mut y)| {
            let amplitude = match part {
                2 | 3 => 0.3,
                4 => 1.0,
                _ => 0.0,
            };
            let phase = i as f64 * 1.7 + part as f64 * 5.0;
            x += 8.0 * amplitude * (t * TAU * 1.3 + phase).sin();
            y += 5.0 * amplitude * (t * TAU * 1.1 + phase).cos();
            (
                x * yaw.cos() + DEPTH[part] * yaw.sin() + rng.gauss(noise),
                y + rng.gauss(noise),
            )
        });
        sample.nose_offset = Some(24.0 * yaw.sin() / 140.0);
        sample
    })
}

/// A picture tilted left and right in front of a real lens: its movement is a
/// true homography.
fn tilted_photo(noise: f64, seed: u64) -> Vec<Sample> {
    const FOCAL: f64 = 400.0;
    let mut rng = Rng(seed);
    sequence(|at, _, t| {
        let yaw = 0.18 * (t * TAU * 0.55).sin();
        head(at, yaw, |_, _, (x, y)| {
            let near = FOCAL + x * yaw.sin();
            (
                FOCAL * x * yaw.cos() / near + rng.gauss(noise),
                FOCAL * y / near + rng.gauss(noise),
            )
        })
    })
}

fn still_head(noise: f64, seed: u64) -> Vec<Sample> {
    let mut rng = Rng(seed);
    sequence(|at, _, _| {
        head(at, 0.0, |_, _, (x, y)| {
            (x + rng.gauss(noise), y + rng.gauss(noise))
        })
    })
}

#[test]
fn a_solid_head_is_told_from_a_tilted_picture() {
    let fire = super::CUES[2].1;
    let (mut solid, mut flat) = (0.0, 0.0);
    const SEEDS: u64 = 20;
    for seed in 0..SEEDS {
        let live = geometry::depth(&live_head(1.0, seed));
        assert!(live.confidence > 0.0, "seed {seed}: {live:?}");
        assert_eq!(
            run(true, &live_head(1.0, seed)),
            Verdict::Confirmed(Some(Cue::Depth)),
            "seed {seed}"
        );
        solid += live.level / SEEDS as f32;
        flat += geometry::depth(&tilted_photo(1.0, seed + 100)).level / SEEDS as f32;
        // One window of a picture may graze the level by chance, but a whole
        // scan must not pass it.
        assert_eq!(
            run(true, &tilted_photo(1.0, seed)),
            Verdict::Pending,
            "seed {seed}"
        );
    }
    assert!(solid >= fire, "{solid}");
    assert!(solid > flat + 0.15, "{solid} {flat}");
    assert!(geometry::yaw_range(&live_head(1.0, 2)).unwrap_or(0.0) >= 12.0);
}

#[test]
fn without_a_turn_depth_abstains() {
    for noise in [0.0, 0.3, 1.0, 3.0] {
        for window in [
            still_head(noise, 5),
            still_photo(noise, 6),
            wobbled_photo(noise, 7),
        ] {
            assert_eq!(geometry::depth(&window).confidence, 0.0, "noise {noise}");
        }
    }
}

/// Prints how far the separation holds as landmarks get noisier.
#[test]
fn separation_under_jitter() {
    println!("noise  still  wobble  tilted  live (depth level, mean of 20)");
    for noise in [0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0] {
        let mean = |make: fn(f64, u64) -> Vec<Sample>| {
            (0..20)
                .map(|seed| geometry::depth(&make(noise, seed)).level)
                .sum::<f32>()
                / 20.0
        };
        let (still, wobble, tilted, live) = (
            mean(still_photo),
            mean(wobbled_photo),
            mean(tilted_photo),
            mean(live_head),
        );
        println!("{noise:5.1}  {still:.3}  {wobble:.3}   {tilted:.3}   {live:.3}");
        if noise <= 1.0 {
            assert!(live > tilted + 0.05, "noise {noise}");
        }
    }
}

#[test]
fn the_nose_follows_a_turning_head() {
    let live = motion::turn(&live_head(1.0, 2));
    assert!(live.confidence > 0.0 && live.level >= 0.8, "{live:?}");
    assert_eq!(motion::turn(&still_head(1.0, 2)).confidence, 0.0);
    // A nose that stays put while the picture tilts says nothing.
    assert_eq!(motion::turn(&tilted_photo(1.0, 4)).confidence, 0.0);
}

fn with_eyes(openness: &[f64]) -> Vec<Sample> {
    let start = Instant::now();
    openness
        .iter()
        .enumerate()
        .map(|(i, &open)| {
            let mut sample = head(
                start + Duration::from_millis(50 * i as u64),
                0.0,
                |_, _, p| p,
            );
            sample.eye_openness = Some(open);
            sample
        })
        .collect()
}

#[test]
fn a_blink_is_a_dip_that_recovers() {
    let blink = |e: &[f64]| motion::blink(&with_eyes(e)).confidence > 0.0;
    assert!(blink(&[0.35, 0.34, 0.12, 0.33, 0.35]));
    assert!(blink(&[0.35, 0.28, 0.2, 0.14, 0.2, 0.3, 0.35]));
    // Jitter, closing for good, opening from shut, and too short a look.
    assert!(!blink(&[0.35, 0.31, 0.36, 0.30, 0.34]));
    assert!(!blink(&[0.35, 0.34, 0.12, 0.11, 0.12]));
    assert!(!blink(&[0.12, 0.35, 0.34, 0.35, 0.35]));
    assert!(!blink(&[0.35, 0.1, 0.35]));
}

// The decision.

fn cue_frame(start: Instant, i: u64, glare: Option<Glare>, device: Option<f32>) -> Sample {
    let mut sample = head(start + Duration::from_millis(50 * i), 0.0, |_, _, p| p);
    sample.parts = Default::default();
    sample.yaw = None;
    sample.eye_openness = None;
    sample.nose_offset = None;
    sample.glare = glare;
    sample.device = device;
    sample
}

fn cue_frames(n: u64, glare: Glare, device: Option<f32>) -> Vec<Sample> {
    let start = Instant::now();
    (0..n)
        .map(|i| cue_frame(start, i, Some(glare), device))
        .collect()
}

fn run(thorough: bool, frames: &[Sample]) -> Verdict {
    let mut liveness = Liveness::new(thorough);
    frames
        .iter()
        .fold(Verdict::Pending, |_, s| liveness.add(s.clone()))
}

const SKIN: Glare = Glare {
    crop_width: 140.0,
    specular: 0.004,
    cluster: 0.15,
    sheen: 0.0,
    sheen_blob: 0.0,
};
const SCREEN: Glare = Glare {
    crop_width: 140.0,
    specular: 0.09,
    cluster: 0.75,
    sheen: 0.0,
    sheen_blob: 0.0,
};

#[test]
fn signs_of_a_fake_deny_in_both_modes() {
    for thorough in [false, true] {
        assert_eq!(
            run(thorough, &cue_frames(8, SCREEN, None)),
            Verdict::Denied(Cue::Glare)
        );
        assert_eq!(
            run(thorough, &cue_frames(8, SKIN, Some(0.25))),
            Verdict::Denied(Cue::Device)
        );
        // Glare goes first.
        assert_eq!(
            run(thorough, &cue_frames(8, SCREEN, Some(1.0))),
            Verdict::Denied(Cue::Glare)
        );
    }
    // Three pictures and not two.
    assert_eq!(
        run(true, &cue_frames(2, SCREEN, Some(1.0))),
        Verdict::Pending
    );
}

#[test]
fn one_bright_reflection_does_not_deny() {
    let mut frames = cue_frames(8, SKIN, None);
    frames[0].glare = Some(SCREEN);
    assert_eq!(run(false, &frames), Verdict::Confirmed(None));
}

#[test]
fn light_waits_three_pictures_and_thorough_waits_for_life() {
    assert_eq!(run(false, &cue_frames(2, SKIN, None)), Verdict::Pending);
    assert_eq!(
        run(false, &cue_frames(3, SKIN, None)),
        Verdict::Confirmed(None)
    );
    assert_eq!(run(true, &cue_frames(30, SKIN, None)), Verdict::Pending);
    assert_eq!(
        run(true, &live_head(0.2, 2)),
        Verdict::Confirmed(Some(Cue::Depth))
    );
    assert_eq!(
        run(true, &with_eyes(&[0.35, 0.34, 0.12, 0.33, 0.35])),
        Verdict::Confirmed(Some(Cue::Blink))
    );
    assert_eq!(run(true, &still_photo(1.0, 3)), Verdict::Pending);
    assert_eq!(run(true, &tilted_photo(1.0, 3)), Verdict::Pending);
    assert_eq!(run(true, &wobbled_photo(1.0, 3)), Verdict::Pending);
}

#[test]
fn a_fake_overrides_a_confirmation_and_cannot_be_waited_out() {
    let mut frames = live_head(0.2, 2);
    let start = frames[0].at;
    frames.extend((21..27).map(|i| cue_frame(start, i, Some(SKIN), Some(0.4))));
    // Long after the window has forgotten the outline.
    frames.extend((200..240).map(|i| cue_frame(start, i, Some(SKIN), None)));
    let mut liveness = Liveness::new(true);
    let verdicts: Vec<_> = frames.into_iter().map(|s| liveness.add(s)).collect();
    assert!(verdicts.contains(&Verdict::Confirmed(Some(Cue::Depth))));
    assert_eq!(verdicts.last(), Some(&Verdict::Denied(Cue::Device)));
}

#[test]
fn every_cue_abstains_with_nothing_to_read() {
    let start = Instant::now();
    let frames: Vec<_> = (0..8).map(|i| cue_frame(start, i, None, None)).collect();
    let mut liveness = Liveness::new(true);
    for frame in frames {
        assert_eq!(liveness.add(frame), Verdict::Pending);
    }
    let silent = |r: &Reading| r.confidence == 0.0;
    assert!(liveness.readings().iter().all(silent));
}

// Glare on made-up crops.

/// A face on a 400 by 400 crop: eyes at y 160, brows at 130, chin at 330.
fn face_mask(roll: f64, features: bool) -> Mask {
    let turned = |(x, y): Pt| {
        let (dx, dy) = (x - 200.0, y - 200.0);
        (
            200.0 + dx * roll.cos() - dy * roll.sin(),
            200.0 + dx * roll.sin() + dy * roll.cos(),
        )
    };
    let contour: Vec<Pt> = (0..=16)
        .map(|i| {
            let t = f64::from(i) / 16.0 * PI;
            turned((200.0 - 100.0 * t.cos(), 150.0 + 180.0 * t.sin()))
        })
        .collect();
    let brows = [
        (130.0, 132.0),
        (160.0, 128.0),
        (240.0, 128.0),
        (270.0, 132.0),
    ]
    .map(turned);
    let diamond = |x: f64, y: f64, w: f64| {
        [(x - w, y), (x, y - 7.0), (x + w, y), (x, y + 6.0)]
            .map(turned)
            .to_vec()
    };
    let eyes = if features {
        vec![diamond(140.0, 160.0, 20.0), diamond(260.0, 160.0, 20.0)]
    } else {
        Vec::new()
    };
    let mouth = if features {
        diamond(200.0, 281.0, 25.0)
    } else {
        Vec::new()
    };
    let centers = (turned((260.0, 160.0)), turned((140.0, 160.0)));
    Mask::fit(&contour, &brows, centers, &eyes, &mouth).expect("a well formed face")
}

/// Skin with patches of (x, y, width, height, color).
fn crop(patches: &[(usize, usize, usize, usize, [u8; 3])]) -> Crop {
    let mut rgb = [199u8, 153, 122].repeat(400 * 400);
    for &(x, y, w, h, color) in patches {
        for row in y..(y + h).min(400) {
            for column in x..(x + w).min(400) {
                rgb[(row * 400 + column) * 3..][..3].copy_from_slice(&color);
            }
        }
    }
    Crop {
        width: 400,
        height: 400,
        rgb,
    }
}

const WHITE: [u8; 3] = [255, 255, 255];

fn denies(glare: Glare) -> bool {
    run(false, &cue_frames(8, glare, None)) == Verdict::Denied(Cue::Glare)
}

#[test]
fn the_oval_covers_the_face_and_nothing_around_it() {
    for roll in [0.0, 0.35] {
        let mask = face_mask(roll, false);
        assert_eq!(mask.weight(200.0, 220.0), 1.0, "the nose");
        assert_eq!(mask.weight(200.0, 360.0), 0.0, "the collar");
        assert_eq!(mask.weight(40.0, 170.0), 0.0, "beside the head");
        assert_eq!(mask.weight(380.0, 20.0), 0.0, "the corner");
        let rim = mask.weight(
            mask.center.0 + mask.axes.0 * 0.9 * roll.cos(),
            mask.center.1 + mask.axes.0 * 0.9 * roll.sin(),
        );
        assert!(rim > 0.0 && rim < 1.0, "the rim: {rim}");
    }
}

#[test]
fn eye_whites_and_teeth_are_left_out() {
    let mask = face_mask(0.0, true);
    assert_eq!(mask.weight(140.0, 160.0), 0.0);
    assert_eq!(mask.weight(200.0, 281.0), 0.0);
    let glare = analyze(
        &crop(&[
            (125, 155, 30, 9, [237, 235, 240]),
            (245, 155, 30, 9, [237, 235, 240]),
            (180, 276, 40, 10, [242, 240, 235]),
        ]),
        &mask,
    );
    assert_eq!((glare.specular, glare.sheen), (0.0, 0.0));
}

#[test]
fn only_glare_on_the_face_counts() {
    let mask = face_mask(0.0, false);
    // A lamp behind the head, an earbud and a white collar.
    let around = analyze(
        &crop(&[
            (320, 0, 80, 90, WHITE),
            (70, 190, 18, 30, WHITE),
            (0, 350, 400, 50, WHITE),
        ]),
        &mask,
    );
    assert_eq!(around.specular, 0.0);
    assert!(!denies(around));
    let on = analyze(&crop(&[(170, 190, 70, 60, WHITE)]), &mask);
    assert!(denies(on), "{on:?}");
}

#[test]
fn a_tinted_reflection_is_sheen_and_lit_skin_is_not() {
    let mask = face_mask(0.0, false);
    // A lavender bar of a screen across the nose, nowhere near white.
    let bar = analyze(&crop(&[(145, 200, 110, 22, [199, 184, 219])]), &mask);
    assert_eq!(bar.specular, 0.0);
    assert!(denies(bar), "{bar:?}");
    let lit = analyze(&crop(&[(120, 190, 70, 70, [235, 184, 148])]), &mask);
    assert!(lit.sheen == 0.0 && !denies(lit), "{lit:?}");
    // One side lit evenly by a screen: cooler, but not brighter than around.
    let cool = analyze(&crop(&[(100, 40, 90, 300, [173, 168, 194])]), &mask);
    assert!(!denies(cool), "{cool:?}");
    let spots: Vec<_> = (0..12)
        .map(|i| (135 + i % 4 * 38, 110 + i / 4 * 70, 6, 6, [235, 230, 224]))
        .collect();
    let shine = analyze(&crop(&spots), &mask);
    assert!(shine.sheen > 0.0 && !denies(shine), "{shine:?}");
}

#[test]
fn a_small_face_is_trusted_less() {
    let small = Glare {
        crop_width: 40.0,
        ..SCREEN
    };
    assert_eq!(small.reading().confidence, 0.0);
    assert!(!denies(small));
}

// Rooms and phones, in a 640 by 360 picture.

struct Canvas {
    scale: f64,
    frame: Frame,
}

impl Canvas {
    fn new(width: u32, gray: f64) -> Self {
        let height = width * 9 / 16;
        Self {
            scale: f64::from(width) / 640.0,
            frame: Frame {
                id: 1,
                at: Instant::now(),
                width,
                height,
                rgb: vec![gray as u8; (width * height * 3) as usize],
            },
        }
    }

    /// Paints where `inside` says, softening the border as a lens does.
    fn paint(&mut self, (lo, hi): (Pt, Pt), color: [f64; 3], inside: impl Fn(f64, f64) -> bool) {
        let s = self.scale;
        let (w, h) = (self.frame.width as i64, self.frame.height as i64);
        let from = |v: f64, most: i64| ((v * s).floor() as i64).clamp(0, most);
        for y in from(lo.1, h)..from(hi.1 + 1.0, h) {
            for x in from(lo.0, w)..from(hi.0 + 1.0, w) {
                let mut hits = 0;
                for (ox, oy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                    hits += u8::from(inside((x as f64 + ox) / s, (y as f64 + oy) / s));
                }
                if hits > 0 {
                    let part = f64::from(hits) / 4.0;
                    let at = ((y * w + x) * 3) as usize;
                    for (pixel, c) in self.frame.rgb[at..at + 3].iter_mut().zip(color) {
                        *pixel = (f64::from(*pixel) * (1.0 - part) + c * part) as u8;
                    }
                }
            }
        }
    }

    /// Convex, clockwise on the screen.
    fn polygon(&mut self, points: &[Pt], color: [f64; 3]) {
        let box_ = super::sample::bounds(points).expect("points");
        let points = points.to_vec();
        self.paint(box_, color, move |x, y| {
            (0..points.len()).all(|i| {
                let (a, b) = (points[i], points[(i + 1) % points.len()]);
                (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0) >= 0.0
            })
        });
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, gray: f64) {
        self.polygon(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h)], [gray; 3]);
    }

    fn ellipse(&mut self, (cx, cy): Pt, (a, b): Pt, color: [f64; 3]) {
        self.paint(((cx - a, cy - b), (cx + a, cy + b)), color, move |x, y| {
            ((x - cx) / a).powi(2) + ((y - cy) / b).powi(2) <= 1.0
        });
    }

    fn noise(&mut self, rng: &mut Rng, std: f64) {
        for pixel in self.frame.rgb.as_chunks_mut::<3>().0 {
            let n = rng.gauss(std);
            for c in pixel {
                *c = (f64::from(*c) + n).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Head, neck and shoulders, with eyes and a mouth. `width` is the face's.
fn person(canvas: &mut Canvas, rng: &mut Rng, (x, y): Pt, width: f64) -> Rect {
    let shirt = [rng.range(20.0, 230.0); 3];
    let light = rng.range(0.5, 1.1);
    let skin = [205.0 * light, 160.0 * light, 130.0 * light];
    canvas.ellipse((x, y + width * 1.9), (width * 1.4, width * 0.95), shirt);
    canvas.polygon(
        &[
            (x - width * 0.27, y + width * 0.4),
            (x + width * 0.27, y + width * 0.4),
            (x + width * 0.27, y + width * 1.1),
            (x - width * 0.27, y + width * 1.1),
        ],
        skin,
    );
    canvas.ellipse((x, y), (width * 0.52, width * 0.68), skin);
    let dark = [50.0, 35.0, 30.0];
    for side in [-1.0, 1.0] {
        canvas.ellipse(
            (x + side * width * 0.2, y - width * 0.1),
            (width * 0.09, width * 0.045),
            dark,
        );
    }
    canvas.ellipse((x, y + width * 0.3), (width * 0.17, width * 0.05), dark);
    Rect::new(
        ((x - width * 0.5) * canvas.scale) as f32,
        ((y - width * 0.6) * canvas.scale) as f32,
        (width * canvas.scale) as f32,
        (width * 1.25 * canvas.scale) as f32,
    )
}

fn clutter(canvas: &mut Canvas, rng: &mut Rng, things: usize) {
    for _ in 0..things {
        let gray = rng.range(20.0, 235.0);
        canvas.rect(
            rng.range(-40.0, 620.0),
            rng.range(-40.0, 340.0),
            rng.range(15.0, 180.0),
            rng.range(10.0, 140.0),
            gray,
        );
    }
}

/// A gray at least `apart` from another one.
fn unlike(rng: &mut Rng, other: f64, apart: f64) -> f64 {
    loop {
        let gray = rng.range(15.0, 240.0);
        if (gray - other).abs() >= apart {
            return gray;
        }
    }
}

/// A phone with a face on its screen, tilted, slightly in perspective, with
/// rounded corners and sometimes a thumb over an edge.
fn phone_scene(seed: u64, width: u32) -> (Frame, Rect) {
    let mut rng = Rng(seed);
    let wall = rng.range(60.0, 220.0);
    let mut canvas = Canvas::new(width, wall);
    clutter(&mut canvas, &mut rng, 4);
    let w = rng.range(120.0, 175.0);
    let h = w * rng.range(1.5, 1.95);
    let h = h.min(320.0);
    let (cx, cy) = (
        rng.range(220.0, 420.0),
        rng.range(h / 2.0 + 8.0, 352.0 - h / 2.0),
    );
    let tilt = rng.range(-14.0, 14.0f64).to_radians();
    let keystone = rng.range(-0.05, 0.05);
    // A point of the phone, from -0.5 to 0.5 each way.
    let at = |u: f64, v: f64| {
        let (x, y) = (u * w * (1.0 + keystone * v * 2.0), v * h);
        (
            cx + x * tilt.cos() - y * tilt.sin(),
            cy + x * tilt.sin() + y * tilt.cos(),
        )
    };
    let rounded = |u: f64, v: f64, r: f64| {
        let ru = r * h / w;
        vec![
            at(-u + ru, -v),
            at(u - ru, -v),
            at(u, -v + r),
            at(u, v - r),
            at(u - ru, v),
            at(-u + ru, v),
            at(-u, v - r),
            at(-u, -v + r),
        ]
    };
    let body = unlike(&mut rng, wall, 45.0).min(wall + 40.0);
    canvas.polygon(&rounded(0.5, 0.5, 0.05), [body; 3]);
    let screen = unlike(&mut rng, body, 40.0);
    canvas.polygon(&rounded(0.45, 0.47, 0.035), [screen; 3]);
    let face_width = w * rng.range(0.38, 0.6);
    let center = at(0.0, -0.07);
    canvas.ellipse(
        (center.0, center.1 + face_width * 1.05),
        (w * 0.38, face_width * 0.45),
        [70.0; 3],
    );
    let skin = [205.0, 160.0, 130.0];
    canvas.ellipse(center, (face_width * 0.5, face_width * 0.66), skin);
    for side in [-1.0, 1.0] {
        canvas.ellipse(
            (
                center.0 + side * face_width * 0.2,
                center.1 - face_width * 0.1,
            ),
            (face_width * 0.09, face_width * 0.045),
            [50.0, 35.0, 30.0],
        );
    }
    if rng.range(0.0, 1.0) < 0.5 {
        let side = if rng.range(0.0, 1.0) < 0.5 { -0.5 } else { 0.5 };
        let thumb = at(side, rng.range(0.1, 0.4));
        canvas.ellipse(thumb, (w * 0.14, h * 0.035), skin);
    }
    let face = Rect::new(
        ((center.0 - face_width * 0.5) * canvas.scale) as f32,
        ((center.1 - face_width * 0.6) * canvas.scale) as f32,
        (face_width * canvas.scale) as f32,
        (face_width * 1.25 * canvas.scale) as f32,
    );
    canvas.noise(&mut rng, 2.5);
    (canvas.frame, face)
}

const ROOMS: [&str; 7] = [
    "bare wall",
    "door frame",
    "window with panes",
    "picture behind the head",
    "monitor behind",
    "picture beside the head",
    "clutter",
];

/// A person in a room, with no device.
fn room_scene(kind: usize, seed: u64, width: u32) -> (Frame, Rect) {
    let mut rng = Rng(seed);
    let wall = rng.range(70.0, 235.0);
    let mut canvas = Canvas::new(width, wall);
    let face_width = rng.range(80.0, 150.0);
    let (x, y) = (rng.range(230.0, 410.0), rng.range(130.0, 190.0));
    let wood = unlike(&mut rng, wall, 40.0);
    let inner = unlike(&mut rng, wood, 30.0);
    match kind {
        1 => {
            let half = face_width * rng.range(0.9, 2.2);
            let top = rng.range(8.0, (y - face_width * 0.8).max(10.0));
            let post = rng.range(8.0, 25.0);
            canvas.rect(x - half - post, top, post, 360.0, wood);
            canvas.rect(x + half, top, post, 360.0, wood);
            canvas.rect(x - half - post, top, 2.0 * (half + post), post, wood);
        }
        2 => {
            let half = face_width * rng.range(1.0, 2.4);
            let top = rng.range(8.0, (y - face_width * 0.8).max(10.0));
            let bottom = y + face_width * rng.range(0.8, 2.0);
            let bar = rng.range(6.0, 14.0);
            canvas.rect(x - half, top, 2.0 * half, bottom - top, wood);
            canvas.rect(
                x - half + bar,
                top + bar,
                2.0 * (half - bar),
                bottom - top - 2.0 * bar,
                inner,
            );
            let cross = (
                x + rng.range(-half, half) * 0.5,
                y + rng.range(-face_width, face_width),
            );
            canvas.rect(cross.0, top, bar, bottom - top, wood);
            canvas.rect(x - half, cross.1, 2.0 * half, bar, wood);
        }
        3 | 4 => {
            // A picture stands tall or square, a monitor lies wide.
            let half = face_width * rng.range(0.75, 1.7);
            let tall = if kind == 3 {
                rng.range(1.0, 1.6)
            } else {
                rng.range(0.56, 0.65)
            };
            let top = (y - face_width * rng.range(0.75, 1.1)).max(6.0);
            let bottom = (top + 2.0 * half * tall).max(y + face_width * 0.75);
            let bar = rng.range(5.0, 12.0);
            canvas.rect(x - half, top, 2.0 * half, bottom - top, wood);
            canvas.rect(
                x - half + bar,
                top + bar,
                2.0 * (half - bar),
                bottom - top - 2.0 * bar,
                inner,
            );
        }
        5 => {
            let side = if x < 320.0 { 1.0 } else { -1.0 };
            let left = x + side * face_width * 1.4 - 45.0;
            canvas.rect(left, y - 90.0, 90.0, 120.0, wood);
            canvas.rect(left + 8.0, y - 82.0, 74.0, 104.0, inner);
        }
        6 => clutter(&mut canvas, &mut rng, 14),
        _ => {}
    }
    let face = person(&mut canvas, &mut rng, (x, y), face_width);
    canvas.noise(&mut rng, 2.5);
    (canvas.frame, face)
}

/// The rates to report are those of the printed numbers, with `--nocapture`.
#[test]
fn finds_phones_and_not_furniture() {
    // Fewer without optimization, where drawing them all takes minutes.
    const SCENES: u64 = if cfg!(debug_assertions) { 30 } else { 200 };
    let found = (0..SCENES)
        .filter(|&seed| {
            let (frame, face) = phone_scene(seed, 640);
            device::overlap(&frame, face).is_some_and(|o| o >= 0.8)
        })
        .count();
    println!("phones found: {found} of {SCENES}");
    let mut alarms = 0;
    for (kind, name) in ROOMS.iter().enumerate() {
        let wrong: Vec<u64> = (0..SCENES)
            .filter(|&seed| {
                let (frame, face) = room_scene(kind, seed * 13 + kind as u64, 640);
                device::overlap(&frame, face).is_some()
            })
            .collect();
        println!(
            "{name}: {} false of {SCENES} {:?}",
            wrong.len(),
            &wrong[..wrong.len().min(5)]
        );
        alarms += wrong.len();
    }
    assert!(found as u64 >= SCENES * 7 / 10, "found {found}");
    assert!(
        alarms as u64 <= SCENES * ROOMS.len() as u64 / 100,
        "alarms {alarms}"
    );
}

// The whole of it, through `observe`.

/// A face as the vision code hands it over, from a template head.
fn seen_face(sample: &Sample, bounds: Rect) -> Face {
    let center = (
        bounds.x + bounds.width / 2.0,
        bounds.y + bounds.height / 2.0,
    );
    let scale = bounds.width / 220.0;
    // The template's y goes up, a picture's down.
    let place = |p: &Pt| -> Point {
        (
            center.0 + p.0 as f32 * scale,
            center.1 - (p.1 as f32 + 40.0) * scale,
        )
    };
    let part = |i: usize| sample.parts[i].iter().map(place).collect::<Vec<_>>();
    let contour = (0..=16)
        .map(|i| {
            let t = i as f32 / 16.0 * std::f32::consts::PI;
            (
                center.0 - bounds.width * 0.5 * t.cos(),
                center.1 - bounds.height * 0.1 + bounds.height * 0.6 * t.sin(),
            )
        })
        .collect();
    Face {
        bounds,
        score: 1.0,
        points: [center; 5],
        landmarks: Some(Landmarks {
            contour,
            left_eye: part(0),
            right_eye: part(1),
            left_brow: part(2),
            right_brow: part(3),
            outer_lips: part(4),
            nose: part(5),
            inner_lips: Vec::new(),
        }),
        pose: sample.yaw.map(|yaw| Pose {
            yaw,
            ..Pose::default()
        }),
        quality: None,
    }
}

#[test]
fn observe_denies_a_phone_and_passes_a_turning_head() {
    let start = Instant::now();
    let watch = |scene: &dyn Fn() -> (Frame, Rect), heads: &[Sample]| {
        let mut liveness = Liveness::new(true);
        let mut verdict = Verdict::Pending;
        for (i, head) in heads.iter().enumerate() {
            let (mut frame, bounds) = scene();
            frame.at = start + Duration::from_millis(50 * i as u64);
            verdict = liveness.observe(&frame, &seen_face(head, bounds));
        }
        verdict
    };
    let heads = live_head(0.5, 1);
    assert_eq!(
        watch(&|| phone_scene(3, 640), &heads),
        Verdict::Denied(Cue::Device)
    );
    assert_eq!(
        watch(&|| room_scene(0, 3, 640), &heads),
        Verdict::Confirmed(Some(Cue::Depth))
    );
}

/// Run with `--release --ignored --nocapture`.
#[test]
#[ignore = "timing, only meaningful in a release build"]
fn observe_is_quick_at_720p() {
    let heads = live_head(0.5, 1);
    let start = Instant::now();
    for (name, (frame, bounds)) in [
        ("phone", phone_scene(3, 1280)),
        ("wall", room_scene(0, 3, 1280)),
        ("panes", room_scene(2, 3, 1280)),
        ("clutter", room_scene(6, 3, 1280)),
    ] {
        let mut liveness = Liveness::new(true);
        let mut frame = frame;
        let mut worst = Duration::ZERO;
        let mut total = Duration::ZERO;
        const COUNT: u32 = 120;
        for i in 0..COUNT {
            frame.at = start + Duration::from_millis(33 * u64::from(i));
            let face = seen_face(&heads[i as usize % heads.len()], bounds);
            let before = Instant::now();
            std::hint::black_box(liveness.observe(&frame, &face));
            let took = before.elapsed();
            worst = worst.max(took);
            total += took;
        }
        println!("{name}: mean {:?}, worst {worst:?}", total / COUNT);
        assert!(total / COUNT < Duration::from_millis(5), "{name}");
    }
}
