// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Learns a face: straight ahead first, which also says what "straight" is for
//! this person, then eight directions in any order. Fed one frame's result at a
//! time; everything on screen is as the person would see it in a mirror.

use crate::{
    store::{similarity, template, Sample},
    Embedding, Frame, Pose,
};
use capsule_core::{Enrolling, FaceHint, Preview};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const PER_BUCKET: usize = 2;
/// Low on purpose: a mediocre sample beats a flow that never ends.
const QUALITY_FLOOR: f32 = 0.2;
/// The title stands alone this long while the camera wakes.
const TITLE_HOLD: Duration = Duration::from_millis(1200);
/// Then the person gets to see themselves before anything is kept.
const SETTLE: Duration = Duration::from_secs(2);

// Widths as a share of the frame's. Two, so a face that shrinks a little in a
// turn does not make "move closer" flicker.
const TOO_FAR_BELOW: f32 = 0.14;
const NEAR_AGAIN_FROM: f32 = 0.155;

// Radians. Straight ahead is anything in this window.
const CENTER_YAW: f32 = 0.35;
const CENTER_PITCH: f32 = 0.3;
// How far from there a turn counts. Chins are raised with less control than
// they are lowered, so looking up counts sooner and may go further.
const FILL_YAW: f32 = 0.28;
const FILL_UP: f32 = 0.17;
const FILL_DOWN: f32 = 0.2;
const CAP_YAW: f32 = 0.7;
const CAP_UP: f32 = 0.67;
const CAP_DOWN: f32 = 0.55;
/// Keeps every direction reachable from an off-center neutral pose.
const NEUTRAL_MARGIN: f32 = 1.25;
/// Cosine of 35 degrees: "roughly that way" counts.
const SECTOR_COSINE: f32 = 0.82;

const MAX_SPEED: f32 = 0.8;
const SPEED_GAP: Duration = Duration::from_millis(300);
const SPEED_WINDOW: Duration = Duration::from_millis(250);
const SPEED_BASELINE: Duration = Duration::from_millis(80);
const SMOOTHED_FRAMES: usize = 5;

/// The best frame of this long is kept, not the first that qualifies.
const BEST_OF: Duration = Duration::from_millis(250);
const DWELL_FRAMES: u32 = 3;
const DWELL: Duration = Duration::from_millis(150);
const SPACING: Duration = Duration::from_millis(200);
/// Each sample must look like the straight-ahead ones, or it is someone else.
const CONSISTENCY: f32 = 0.4;
/// After this long without progress, smaller turns count.
const STALL: Duration = Duration::from_secs(12);
const STALL_RELAX: f32 = 0.85;
/// Below this share of a full turn, the direction is noise.
const DEADZONE: f32 = 0.15;
const MAX_TOWARD: f32 = 1.8;

/// Clockwise from the top; the center comes after them.
const NAMES: [&str; 9] = [
    "top",
    "top_right",
    "right",
    "bottom_right",
    "bottom",
    "bottom_left",
    "left",
    "top_left",
    "center",
];
const CENTER: usize = 8;

/// What one frame showed: the largest face in it, if any.
pub enum Seen {
    Nothing,
    Face {
        /// As a share of the frame's width.
        width: f32,
        pose: Option<Pose>,
        quality: Option<f32>,
        /// Not needed for a face below [`Guide::min_width`].
        embedding: Option<Embedding>,
    },
}

struct Candidate {
    bucket: usize,
    sample: Sample,
    pose: (f32, f32),
    opened: Instant,
    frames: u32,
}

pub struct Guide {
    started: Instant,
    revealed: Option<Instant>,
    samples: Vec<(usize, Sample, (f32, f32))>,
    /// Straight ahead for this person, as yaw and pitch.
    neutral: Option<(f32, f32)>,
    candidate: Option<Candidate>,
    committed: [Option<Instant>; 9],
    progress: Instant,
    recent: Vec<(f32, f32)>,
    history: Vec<((f32, f32), Instant)>,
    too_far: bool,
    toward: Option<(f32, f32)>,
    hint: FaceHint,
}

impl Guide {
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            revealed: None,
            samples: Vec::new(),
            neutral: None,
            candidate: None,
            committed: [None; 9],
            progress: now,
            recent: Vec::new(),
            history: Vec::new(),
            too_far: false,
            toward: None,
            hint: FaceHint::LookStraight,
        }
    }

    /// The narrowest face worth an embedding right now.
    pub fn min_width(&self) -> f32 {
        if self.too_far {
            NEAR_AGAIN_FROM
        } else {
            TOO_FAR_BELOW
        }
    }

    /// When the last sample was taken, or the start.
    pub fn progressed(&self) -> Instant {
        self.progress
    }

    pub fn done(&self) -> bool {
        (0..=CENTER).all(|b| self.count(b) >= PER_BUCKET)
    }

    pub fn samples(&self) -> Vec<Sample> {
        self.samples.iter().map(|s| s.1.clone()).collect()
    }

    pub fn state(&self, preview: Option<Arc<Preview>>) -> Enrolling {
        let mut directions = [false; 8];
        for (bucket, filled) in directions.iter_mut().enumerate() {
            *filled = self.count(bucket) >= PER_BUCKET;
        }
        let done = self.done();
        Enrolling {
            center: self.neutral.is_some(),
            directions,
            toward: self.toward.filter(|_| !done),
            hint: if done { FaceHint::Done } else { self.hint },
            preview: preview.filter(|_| self.revealed.is_some()),
        }
    }

    pub fn see(&mut self, seen: Seen, now: Instant, at_ms: u64) {
        if self.done() {
            return;
        }
        if self.revealed.is_none() && now.duration_since(self.started) >= TITLE_HOLD {
            self.revealed = Some(now);
            self.progress = now;
        }
        let Seen::Face {
            width,
            pose,
            quality,
            embedding,
        } = seen
        else {
            self.too_far = false;
            self.lose(now, FaceHint::NoFace);
            return;
        };
        self.too_far = width < self.min_width();
        if self.too_far {
            self.lose(now, FaceHint::MoveCloser);
            return;
        }
        let (Some(pose), Some(embedding)) = (pose, embedding) else {
            self.lose(now, self.prompt());
            return;
        };

        let speed = self.speed((pose.yaw, pose.pitch), now);
        let (yaw, pitch) = self.smoothed((pose.yaw, pose.pitch));
        let excessive = yaw.abs() >= CAP_YAW || pitch <= -CAP_UP || pitch >= CAP_DOWN;
        let turn = self.turn(yaw, pitch, now);
        self.toward = turn.and_then(|(x, y)| {
            let length = x.hypot(y);
            let shown = if excessive {
                MAX_TOWARD
            } else {
                length.min(MAX_TOWARD)
            };
            (length > DEADZONE).then_some((x / length * shown, y / length * shown))
        });

        let dim = quality.is_some_and(|q| q < QUALITY_FLOOR);
        let steady = speed.is_some_and(|s| s <= MAX_SPEED);
        let bucket = self.bucket(yaw, pitch, turn);
        self.hint = if excessive {
            FaceHint::TurnBack
        } else if dim {
            FaceHint::MoreLight
        } else if self.neutral.is_none() && bucket.is_some() && self.revealed.is_some() {
            FaceHint::HoldStill
        } else {
            self.prompt()
        };

        // Looking goes on during the title and just after; keeping does not.
        if self
            .revealed
            .is_none_or(|at| now.duration_since(at) < SETTLE)
        {
            self.candidate = None;
            return;
        }
        let bucket = match bucket {
            Some(b) if !excessive && !dim && steady && self.consistent(&embedding) => b,
            _ => return self.close(now),
        };
        if self.candidate.as_ref().is_some_and(|c| c.bucket != bucket) {
            self.close(now);
            if self.done() {
                return;
            }
        }
        if self.committed[bucket].is_some_and(|at| now.duration_since(at) < SPACING) {
            return;
        }
        let sample = Sample {
            embedding: embedding.0,
            pose: NAMES[bucket].into(),
            quality,
            at_ms,
        };
        match &mut self.candidate {
            Some(candidate) => {
                candidate.frames += 1;
                if quality.unwrap_or(0.0) > candidate.sample.quality.unwrap_or(0.0) {
                    candidate.sample = sample;
                    candidate.pose = (yaw, pitch);
                }
            }
            None => {
                self.candidate = Some(Candidate {
                    bucket,
                    sample,
                    pose: (yaw, pitch),
                    opened: now,
                    frames: 1,
                })
            }
        }
        if self
            .candidate
            .as_ref()
            .is_some_and(|c| now.duration_since(c.opened) >= BEST_OF && c.frames >= DWELL_FRAMES)
        {
            self.commit(now);
        }
    }

    fn count(&self, bucket: usize) -> usize {
        self.samples.iter().filter(|s| s.0 == bucket).count()
    }

    fn prompt(&self) -> FaceHint {
        if self.neutral.is_some() {
            FaceHint::TurnAround
        } else {
            FaceHint::LookStraight
        }
    }

    /// No usable head in this frame. What had already dwelt is still good.
    fn lose(&mut self, now: Instant, hint: FaceHint) {
        self.hint = hint;
        self.toward = None;
        self.recent.clear();
        self.history.clear();
        self.close(now);
    }

    /// Median of the last few angles, which drops one-frame spikes.
    fn smoothed(&mut self, pose: (f32, f32)) -> (f32, f32) {
        self.recent.push(pose);
        if self.recent.len() > SMOOTHED_FRAMES {
            self.recent.remove(0);
        }
        let median = |mut v: Vec<f32>| {
            v.sort_by(f32::total_cmp);
            (v[(v.len() - 1) / 2] + v[v.len() / 2]) / 2.0
        };
        (
            median(self.recent.iter().map(|p| p.0).collect()),
            median(self.recent.iter().map(|p| p.1).collect()),
        )
    }

    /// Over a short baseline: from frame to frame the jitter looks like motion.
    fn speed(&mut self, pose: (f32, f32), now: Instant) -> Option<f32> {
        if self
            .history
            .last()
            .is_some_and(|h| now.duration_since(h.1) > SPEED_GAP)
        {
            self.history.clear();
        }
        self.history
            .retain(|h| now.duration_since(h.1) <= SPEED_WINDOW);
        self.history.push((pose, now));
        let (from, at) = *self.history.first()?;
        let elapsed = now.duration_since(at);
        (elapsed >= SPEED_BASELINE)
            .then(|| (pose.0 - from.0).hypot(pose.1 - from.1) / elapsed.as_secs_f32())
    }

    /// The turn away from neutral as a mirror shows it, right and down
    /// positive, 1 being just far enough.
    fn turn(&self, yaw: f32, pitch: f32, now: Instant) -> Option<(f32, f32)> {
        let (neutral_yaw, neutral_pitch) = self.neutral?;
        let relax = if now.duration_since(self.progress) > STALL {
            STALL_RELAX
        } else {
            1.0
        };
        let down = pitch - neutral_pitch;
        let fill = if down < 0.0 { FILL_UP } else { FILL_DOWN };
        Some((
            -(yaw - neutral_yaw) / (FILL_YAW * relax),
            down / (fill * relax),
        ))
    }

    fn bucket(&self, yaw: f32, pitch: f32, turn: Option<(f32, f32)>) -> Option<usize> {
        let Some((x, y)) = turn else {
            return (yaw.abs() <= CENTER_YAW && pitch.abs() <= CENTER_PITCH).then_some(CENTER);
        };
        let length = x.hypot(y);
        (0..CENTER)
            .filter(|&b| self.count(b) < PER_BUCKET)
            .filter_map(|b| {
                let angle = b as f32 * std::f32::consts::FRAC_PI_4;
                let reach = x * angle.sin() - y * angle.cos();
                (reach >= 1.0 && reach / length >= SECTOR_COSINE).then_some((b, reach / length))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|b| b.0)
    }

    fn consistent(&self, embedding: &Embedding) -> bool {
        let centers = self.samples.iter().filter(|s| s.0 == CENTER);
        template(centers.map(|s| s.1.embedding.as_slice()))
            .is_none_or(|reference| similarity(&embedding.0, &reference) >= CONSISTENCY)
    }

    /// Ends the window. Its best frame counts only if the head stayed.
    fn close(&mut self, now: Instant) {
        let dwelt = self
            .candidate
            .as_ref()
            .is_some_and(|c| c.frames >= DWELL_FRAMES && now.duration_since(c.opened) >= DWELL);
        if dwelt {
            self.commit(now);
        } else {
            self.candidate = None;
        }
    }

    fn commit(&mut self, now: Instant) {
        let Some(c) = self.candidate.take() else {
            return;
        };
        if self.count(c.bucket) >= PER_BUCKET {
            return;
        }
        self.samples.push((c.bucket, c.sample, c.pose));
        self.committed[c.bucket] = Some(now);
        self.progress = now;
        if c.bucket == CENTER && self.count(CENTER) == PER_BUCKET {
            let centers = self.samples.iter().filter(|s| s.0 == CENTER);
            let (yaw, pitch) = centers.fold((0.0, 0.0), |sum, s| (sum.0 + s.2 .0, sum.1 + s.2 .1));
            let yaw_limit = CAP_YAW - FILL_YAW * NEUTRAL_MARGIN;
            self.neutral = Some((
                (yaw / PER_BUCKET as f32).clamp(-yaw_limit, yaw_limit),
                (pitch / PER_BUCKET as f32).clamp(
                    -(CAP_UP - FILL_UP * NEUTRAL_MARGIN),
                    CAP_DOWN - FILL_DOWN * NEUTRAL_MARGIN,
                ),
            ));
            self.hint = FaceHint::TurnAround;
        }
    }
}

/// The middle square of the frame, mirrored and shrunk.
pub fn preview(frame: &Frame) -> Option<Preview> {
    const SIDE: usize = 192;
    let (width, height) = (frame.width as usize, frame.height as usize);
    let square = width.min(height);
    if square == 0 || frame.rgb.len() < width * height * 3 {
        return None;
    }
    let side = SIDE.min(square);
    let (left, top) = ((width - square) / 2, (height - square) / 2);
    let mut rgb = Vec::with_capacity(side * side * 3);
    for y in 0..side {
        let row = top + y * square / side;
        for x in 0..side {
            let column = left + (side - 1 - x) * square / side;
            let at = (row * width + column) * 3;
            rgb.extend_from_slice(&frame.rgb[at..at + 3]);
        }
    }
    Some(Preview {
        side: side as u32,
        rgb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Head {
        guide: Guide,
        now: Instant,
        person: Embedding,
    }

    impl Head {
        fn new() -> Self {
            let now = Instant::now();
            let mut head = Self {
                guide: Guide::new(now),
                now,
                person: Embedding(vec![1.0, 0.0]),
            };
            // Past the title and the moment to settle.
            head.hold(0.0, 0.0, 30);
            head.now += Duration::from_secs(3);
            head.hold(0.0, 0.0, 1);
            head
        }

        fn show(&mut self, yaw: f32, pitch: f32, width: f32) {
            self.now += Duration::from_millis(50);
            self.guide.see(
                Seen::Face {
                    width,
                    pose: Some(Pose {
                        yaw,
                        pitch,
                        roll: 0.0,
                    }),
                    quality: Some(0.8),
                    embedding: Some(self.person.clone()),
                },
                self.now,
                1,
            );
        }

        /// `n` frames of a head held still, after moving there.
        fn hold(&mut self, yaw: f32, pitch: f32, n: usize) {
            for _ in 0..n {
                self.show(yaw, pitch, 0.3);
            }
        }

        fn state(&self) -> Enrolling {
            self.guide.state(None)
        }
    }

    /// Yaw and pitch that point the ring's way, clockwise from the top.
    fn way(direction: usize) -> (f32, f32) {
        let angle = direction as f32 * std::f32::consts::FRAC_PI_4;
        (-angle.sin() * 0.4, -angle.cos() * 0.35)
    }

    #[test]
    fn center_first_then_every_direction() {
        let mut head = Head::new();
        assert!(!head.state().center);
        // A turn before the center is known fills nothing.
        head.hold(0.5, 0.0, 30);
        assert_eq!(head.state().directions, [false; 8]);
        head.hold(0.0, 0.0, 30);
        assert!(head.state().center);
        for direction in [2, 0, 5, 7, 1, 6, 3, 4] {
            assert!(!head.guide.done());
            let (yaw, pitch) = way(direction);
            head.hold(yaw, pitch, 40);
            assert!(head.state().directions[direction], "{direction}");
        }
        assert!(head.guide.done());
        assert_eq!(head.state().hint, FaceHint::Done);
        let samples = head.guide.samples();
        assert_eq!(samples.len(), 18);
        for name in NAMES {
            assert_eq!(samples.iter().filter(|s| s.pose == name).count(), 2);
        }
    }

    #[test]
    fn the_ring_is_a_mirror() {
        let mut head = Head::new();
        head.hold(0.0, 0.0, 30);
        // Turning to one's own left moves to the left of a mirror.
        head.hold(0.4, 0.0, 30);
        let (x, _) = head.state().toward.unwrap();
        assert!(x < -1.0);
        assert!(head.state().directions[6]);
        head.hold(0.0, 0.3, 10);
        assert!(head.state().toward.unwrap().1 > 1.0);
    }

    #[test]
    fn too_far_has_hysteresis_and_extremes_are_not_kept() {
        let mut head = Head::new();
        head.show(0.0, 0.0, 0.13);
        assert_eq!(head.state().hint, FaceHint::MoveCloser);
        head.show(0.0, 0.0, 0.15);
        assert_eq!(head.state().hint, FaceHint::MoveCloser);
        head.show(0.0, 0.0, 0.16);
        assert_ne!(head.state().hint, FaceHint::MoveCloser);
        head.hold(0.0, 0.0, 30);
        head.hold(0.9, 0.0, 30);
        assert_eq!(head.state().hint, FaceHint::TurnBack);
        assert_eq!(head.state().directions, [false; 8]);
    }

    #[test]
    fn someone_else_and_a_moving_head_are_not_kept() {
        let mut head = Head::new();
        head.hold(0.0, 0.0, 30);
        head.person = Embedding(vec![0.0, 1.0]);
        head.hold(0.4, 0.0, 40);
        assert!(!head.state().directions[6]);
        head.person = Embedding(vec![1.0, 0.0]);
        for i in 0..60 {
            head.show(if i % 8 < 4 { 0.35 } else { 0.65 }, 0.0, 0.3);
        }
        assert!(!head.state().directions[6]);
    }

    #[test]
    fn the_preview_is_a_mirrored_square() {
        let frame = Frame {
            id: 0,
            at: Instant::now(),
            width: 4,
            height: 2,
            rgb: (0..24).collect(),
        };
        let preview = preview(&frame).unwrap();
        assert_eq!(preview.side, 2);
        assert_eq!(preview.rgb, [6, 7, 8, 3, 4, 5, 18, 19, 20, 15, 16, 17]);
    }
}
