// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use capsule_core::Rect;
use std::time::Instant;

/// Pixels from the frame's top-left corner.
pub type Point = (f32, f32);

/// One picture from the camera: upright, and not mirrored.
pub struct Frame {
    /// Grows with every new picture from the same camera.
    pub id: u64,
    pub at: Instant,
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGB8, rows top to bottom.
    pub rgb: Vec<u8>,
}

/// Radians.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pose {
    /// Positive when the person turns to their own left.
    pub yaw: f32,
    /// Positive when the person looks down.
    pub pitch: f32,
    pub roll: f32,
}

/// Outlines of a face. "Left" is the left of the picture, not of the person.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Landmarks {
    /// From one temple around the chin to the other.
    pub contour: Vec<Point>,
    pub left_brow: Vec<Point>,
    pub right_brow: Vec<Point>,
    /// Closed outlines.
    pub left_eye: Vec<Point>,
    pub right_eye: Vec<Point>,
    pub nose: Vec<Point>,
    pub outer_lips: Vec<Point>,
    pub inner_lips: Vec<Point>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    /// Pixels. May reach past the frame's edges.
    pub bounds: Rect,
    /// How sure the detector is, 0 to 1.
    pub score: f32,
    /// Left eye, right eye, nose tip, left and right corner of the mouth, with
    /// "left" as in [`Landmarks`].
    pub points: [Point; 5],
    pub landmarks: Option<Landmarks>,
    pub pose: Option<Pose>,
    /// How well the picture suits recognition, 0 to 1: sharp, lit, and frontal.
    pub quality: Option<f32>,
}

/// What a face looks like to the recognition model, at unit length.
#[derive(Debug, Clone, PartialEq)]
pub struct Embedding(pub Vec<f32>);
