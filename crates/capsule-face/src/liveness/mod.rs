// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Tells a person from a picture of one.
//!
//! Five cues and no combined score. A sign of a fake turns the scan down,
//! whatever else was seen. A sign of life confirms it, and its absence is never
//! a failure. A cue without what it needs abstains.

mod device;
mod geometry;
mod glare;
mod motion;
mod sample;
#[cfg(test)]
mod tests;

use crate::{Face, Frame};
use sample::Sample;
use std::{collections::VecDeque, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    /// A flat reflection on the face, as glass makes it.
    Glare,
    /// The outline of a phone or tablet around the face.
    Device,
    /// Points off the plane of the face move as on a solid head.
    Depth,
    /// The nose follows the turning head.
    Turn,
    Blink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Not a failure: keep looking.
    Pending,
    /// By a cue, or because nothing spoke against it.
    Confirmed(Option<Cue>),
    /// Final, whatever else was seen.
    Denied(Cue),
}

/// What one cue says about a scan so far. No confidence is no reading at all,
/// not a reading of zero.
#[derive(Debug, Clone, Copy, Default)]
struct Reading {
    /// 0 to 1, in the direction the cue argues for.
    level: f32,
    confidence: f32,
}

/// The movement cues look this far back.
const WINDOW: Duration = Duration::from_secs(2);
/// Without `thorough`, the signs of a fake get this many pictures to show.
const LIGHT_FRAMES: u32 = 3;

/// The cues in order of precedence, each with the level a picture has to reach
/// to count and the number of pictures that have to count before it fires.
const CUES: [(Cue, f32, u32); 5] = [
    (Cue::Glare, 0.04, 3),
    (Cue::Device, 0.15, 3),
    // Landmark jitter alone reaches 0.2 and more, and 0.5 would never be reached.
    (Cue::Depth, 0.25, 2),
    // The level is a correlation moved to 0 to 1: 0.5 means none, 0.8 is r = 0.6.
    (Cue::Turn, 0.8, 2),
    // A blink is one event, not a level that builds up.
    (Cue::Blink, 0.5, 1),
];

/// Watches one scan.
pub struct Liveness {
    /// Also ask for proof of a real face, and not only for no sign of a fake.
    thorough: bool,
    window: VecDeque<Sample>,
    /// Pictures that counted, per cue, over the whole scan and not just the
    /// window, so that a sign of a fake cannot be waited out.
    counted: [u32; CUES.len()],
    frames: u32,
}

impl Liveness {
    pub fn new(thorough: bool) -> Self {
        Self {
            thorough,
            window: VecDeque::new(),
            counted: [0; CUES.len()],
            frames: 0,
        }
    }

    /// Call once for each new frame with a face, whoever's it is.
    pub fn observe(&mut self, frame: &Frame, face: &Face) -> Verdict {
        self.add(Sample::new(frame, face))
    }

    fn add(&mut self, sample: Sample) -> Verdict {
        let now = sample.at;
        self.window.push_back(sample);
        self.window
            .retain(|s| now.saturating_duration_since(s.at) <= WINDOW);
        self.frames = self.frames.saturating_add(1);

        let readings = self.readings();
        for ((reading, (_, level, _)), counted) in readings.iter().zip(CUES).zip(&mut self.counted)
        {
            if reading.confidence > 0.0 && reading.level >= level {
                *counted = counted.saturating_add(1);
            }
        }
        // Levels only, for tuning: nothing here tells whose face it is.
        log::trace!("liveness {readings:?} counted {:?}", self.counted);
        self.verdict()
    }

    /// In the order of [`CUES`]. The signs of a fake are read from the newest
    /// picture, the signs of life from how the window moves.
    fn readings(&mut self) -> [Reading; CUES.len()] {
        let newest = self.window.back();
        [
            newest
                .and_then(|s| s.glare)
                .map_or_else(Reading::default, |g| g.reading()),
            newest
                .and_then(|s| s.device)
                .map_or_else(Reading::default, |overlap| Reading {
                    level: overlap.clamp(0.0, 1.0),
                    confidence: 1.0,
                }),
            geometry::depth(self.window.make_contiguous()),
            motion::turn(self.window.make_contiguous()),
            motion::blink(self.window.make_contiguous()),
        ]
    }

    fn fired(&self, cue: Cue) -> bool {
        CUES.iter()
            .zip(self.counted)
            .any(|(&(c, _, needed), counted)| c == cue && counted >= needed)
    }

    fn verdict(&self) -> Verdict {
        // Denying comes first and overrides a confirmation already given.
        if let Some(cue) = [Cue::Glare, Cue::Device]
            .into_iter()
            .find(|&c| self.fired(c))
        {
            return Verdict::Denied(cue);
        }
        if !self.thorough {
            return if self.frames >= LIGHT_FRAMES {
                Verdict::Confirmed(None)
            } else {
                Verdict::Pending
            };
        }
        [Cue::Depth, Cue::Turn, Cue::Blink]
            .into_iter()
            .find(|&c| self.fired(c))
            .map_or(Verdict::Pending, |c| Verdict::Confirmed(Some(c)))
    }
}

fn ramp(value: f32, floor: f32, ceiling: f32) -> f32 {
    ((value - floor) / (ceiling - floor).max(0.0001)).clamp(0.0, 1.0)
}
