// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Whether the room is too dark for the camera, so that the screen should light it.

use crate::Frame;
use std::time::{Duration, Instant};

/// The camera's exposure starts dark and takes a moment to settle; judging
/// those first pictures would light up every room.
const WARM_UP: Duration = Duration::from_millis(800);
const BETWEEN_SAMPLES: Duration = Duration::from_millis(250);
/// In a row, so that a hand passing the lens does not light the screen.
const DARK_SAMPLES: u8 = 3;

/// Mean luma, 0 black to 1 white. A picture that cannot be read counts as
/// bright: never light the screen on a guess.
pub fn luma(frame: &Frame) -> f32 {
    let (width, height) = (frame.width as usize, frame.height as usize);
    if width == 0 || height == 0 || frame.rgb.len() < width * height * 3 {
        return 1.0;
    }
    // Every fourth pixel of every fourth row says the same as all of them.
    let (mut sum, mut count) = (0u64, 0u64);
    for row in frame.rgb.chunks_exact(width * 3).take(height).step_by(4) {
        for p in row.as_chunks::<3>().0.iter().step_by(4) {
            sum += 299 * u64::from(p[0]) + 587 * u64::from(p[1]) + 114 * u64::from(p[2]);
            count += 1;
        }
    }
    (sum as f64 / (count as f64 * 255_000.0)) as f32
}

/// Decides within one scan whether to turn the light on.
///
/// It latches: the light brightens the picture, so measuring again would switch
/// it straight back off. It stays on until the scan ends and the caller turns
/// it off.
pub struct Decider {
    /// Mean luma below which the room counts as dark.
    threshold: f32,
    started: Instant,
    sampled: Option<Instant>,
    dark: u8,
    on: bool,
}

impl Decider {
    /// `already_on`: a scan that replaces one which lit the light keeps it,
    /// because it would only measure the lit room.
    pub fn new(threshold: f32, already_on: bool, now: Instant) -> Self {
        Self {
            threshold,
            started: now,
            sampled: None,
            dark: 0,
            on: already_on,
        }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether [`record`](Self::record) wants a new measurement now.
    pub fn wants_sample(&self, now: Instant) -> bool {
        !self.on
            && now.saturating_duration_since(self.started) >= WARM_UP
            && self
                .sampled
                .is_none_or(|at| now.saturating_duration_since(at) >= BETWEEN_SAMPLES)
    }

    /// True at the moment the light should turn on.
    pub fn record(&mut self, luma: f32, now: Instant) -> bool {
        self.sampled = Some(now);
        self.dark = if luma < self.threshold {
            self.dark.saturating_add(1)
        } else {
            0
        };
        if self.dark < DARK_SAMPLES {
            return false;
        }
        self.on = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK: f32 = 0.13;

    fn frame(gray: u8) -> Frame {
        Frame {
            id: 1,
            at: Instant::now(),
            width: 64,
            height: 36,
            rgb: vec![gray; 64 * 36 * 3],
        }
    }

    #[test]
    fn measures_luma() {
        assert_eq!(luma(&frame(0)), 0.0);
        assert!((luma(&frame(255)) - 1.0).abs() < 1e-6);
        assert!((luma(&frame(51)) - 0.2).abs() < 1e-6);
        let mut broken = frame(0);
        broken.rgb.truncate(10);
        assert_eq!(luma(&broken), 1.0);
    }

    #[test]
    fn lights_after_the_warm_up_and_three_dark_samples() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut decider = Decider::new(DARK, false, start);
        assert!(!decider.wants_sample(at(799)));
        assert!(decider.wants_sample(at(800)));
        assert!(!decider.record(0.05, at(800)));
        assert!(!decider.wants_sample(at(1049)));
        assert!(!decider.record(0.05, at(1050)));
        assert!(decider.record(0.05, at(1300)));
        assert!(decider.is_on());
        assert!(!decider.wants_sample(at(5000)));
    }

    #[test]
    fn one_bright_sample_starts_over() {
        let now = Instant::now();
        let mut decider = Decider::new(DARK, false, now);
        for luma in [0.05, 0.05, 0.5, 0.05, 0.05] {
            assert!(!decider.record(luma, now));
        }
        assert!(decider.record(0.05, now));
    }

    #[test]
    fn a_light_that_is_on_stays_on() {
        let now = Instant::now();
        let decider = Decider::new(DARK, true, now);
        assert!(decider.is_on());
        assert!(!decider.wants_sample(now + Duration::from_secs(2)));
    }
}
