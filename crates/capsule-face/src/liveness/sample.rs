// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What one picture of a face says, before any comparison between pictures.

use super::{
    device,
    glare::{self, Glare},
};
use crate::{Face, Frame, Point};
use std::time::Instant;

pub(super) type Pt = (f64, f64);

/// Places in [`Sample::parts`]: the eyes, the brows at 2 and 3, the outer lips at
/// 4, and the nose.
pub(super) const LEFT_EYE: usize = 0;
pub(super) const RIGHT_EYE: usize = 1;
pub(super) const NOSE: usize = 5;

#[derive(Debug, Clone)]
pub(super) struct Sample {
    pub at: Instant,
    pub parts: [Vec<Pt>; 6],
    /// Between the eye centers, the scale of every ratio here.
    pub eye_distance: Option<f64>,
    pub yaw: Option<f32>,
    /// Height over width of the eye outlines, the mean of both.
    pub eye_openness: Option<f64>,
    /// How far the nose sits beside the middle between the eyes. It follows the
    /// yaw of a solid head and stays put on a flat picture.
    pub nose_offset: Option<f64>,
    /// Both eyes and the nose are outlined.
    pub reliable: bool,
    /// How much of the face a device-shaped outline around it covers.
    pub device: Option<f32>,
    pub glare: Option<Glare>,
}

impl Sample {
    pub fn new(frame: &Frame, face: &Face) -> Self {
        let mut sample = Self::from_face(face, frame.at);
        sample.device = device::overlap(frame, face.bounds);
        sample.glare = glare::measure(frame, face);
        sample
    }

    /// The half that needs no pixels.
    pub fn from_face(face: &Face, at: Instant) -> Self {
        let parts: [Vec<Pt>; 6] = face.landmarks.as_ref().map_or_else(Default::default, |l| {
            [
                &l.left_eye,
                &l.right_eye,
                &l.left_brow,
                &l.right_brow,
                &l.outer_lips,
                &l.nose,
            ]
            .map(|outline| outline.iter().map(wide).collect())
        });
        let left = centroid(&parts[LEFT_EYE]);
        let right = centroid(&parts[RIGHT_EYE]);
        let nose = centroid(&parts[NOSE]);
        let eye_distance = left
            .zip(right)
            .map(|(l, r)| (l.0 - r.0).hypot(l.1 - r.1))
            .filter(|&d| d > 0.0);
        let nose_offset = match (left, right, nose, eye_distance) {
            (Some(l), Some(r), Some(n), Some(d)) => Some((n.0 - (l.0 + r.0) / 2.0) / d),
            _ => None,
        };
        let eye_openness = openness(&parts[LEFT_EYE])
            .zip(openness(&parts[RIGHT_EYE]))
            .map(|(l, r)| (l + r) / 2.0);
        Self {
            at,
            reliable: eye_distance.is_some() && nose.is_some(),
            parts,
            eye_distance,
            yaw: face.pose.map(|p| p.yaw).filter(|y| y.is_finite()),
            eye_openness,
            nose_offset,
            device: None,
            glare: None,
        }
    }
}

fn wide(p: &Point) -> Pt {
    (f64::from(p.0), f64::from(p.1))
}

pub(super) fn centroid(points: &[Pt]) -> Option<Pt> {
    if points.is_empty() {
        return None;
    }
    let n = points.len() as f64;
    let sum = points
        .iter()
        .fold((0.0, 0.0), |s, p| (s.0 + p.0, s.1 + p.1));
    Some((sum.0 / n, sum.1 / n))
}

/// Least and most of each coordinate.
pub(super) fn bounds(points: &[Pt]) -> Option<(Pt, Pt)> {
    let first = *points.first()?;
    Some(points.iter().fold((first, first), |(lo, hi), p| {
        (
            (lo.0.min(p.0), lo.1.min(p.1)),
            (hi.0.max(p.0), hi.1.max(p.1)),
        )
    }))
}

fn openness(eye: &[Pt]) -> Option<f64> {
    if eye.len() < 3 {
        return None;
    }
    let (lo, hi) = bounds(eye)?;
    let width = hi.0 - lo.0;
    (width > 0.0).then_some((hi.1 - lo.1) / width)
}
