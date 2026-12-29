// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What the face unlock shows on the island, and how it is set up.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Where a scan is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FaceScan {
    /// Not on the lock screen, or nothing to show there.
    #[default]
    Hidden,
    /// A closed pill on the lock screen. Pointing at it starts a scan.
    Waiting,
    Scanning,
    Unlocked,
    Failed,
    /// Paused, because this is not a trusted place. Shown for a moment.
    Away,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceHint {
    NoFace,
    MoveCloser,
    LookStraight,
    /// Turn the head slowly until the ring is full.
    TurnAround,
    TurnBack,
    HoldStill,
    MoreLight,
    Done,
}

/// A small picture of the person, mirrored and square.
#[derive(Debug, PartialEq, Eq)]
pub struct Preview {
    pub side: u32,
    /// Tightly packed RGB8.
    pub rgb: Vec<u8>,
}

/// Learning a face: straight ahead first, then eight directions in any order.
#[derive(Debug, Clone, PartialEq)]
pub struct Enrolling {
    pub center: bool,
    /// Clockwise as the person sees the ring, from the top.
    pub directions: [bool; 8],
    /// Where the head points now, right and down positive, 1 at the ring.
    pub toward: Option<(f32, f32)>,
    pub hint: FaceHint,
    pub preview: Option<Arc<Preview>>,
}

/// Where the question is that `sudo` asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SudoStep {
    /// Waits for the person to allow it on the island. No camera is on.
    Asking,
    Scanning,
    Allowed,
    /// Nobody was recognized. The terminal asks for the password.
    Failed,
}

/// `sudo` in a terminal waits for the person's face.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SudoAsk {
    /// What is about to run, on one line, such as "apt update".
    pub command: String,
    pub step: SudoStep,
}

/// How alike two faces must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceMatch {
    Relaxed,
    #[default]
    Standard,
    Strict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceLiveness {
    Off,
    /// Turns away what looks like a picture.
    #[default]
    Light,
    /// Also waits for a sign of life.
    Heavy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceStyle {
    /// Scans without showing anything.
    Hidden,
    /// A lock and a small face at the ends of the pill.
    #[default]
    Minimal,
    /// The pill opens into a square with a large face.
    Full,
}

/// How far away someone may sit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceDistance {
    Close,
    #[default]
    Standard,
    Far,
    Farther,
}

impl FaceDistance {
    /// The least width of a face, as a part of the picture's.
    pub fn min_width(self) -> f32 {
        match self {
            Self::Close => 0.23,
            Self::Standard => 0.19,
            Self::Far => 0.15,
            Self::Farther => 0.11,
        }
    }
}

/// How dark a room has to be for the edge light.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceDarkness {
    VeryDark,
    #[default]
    Standard,
    Dim,
}

impl FaceDarkness {
    /// The mean brightness of a picture, 0 to 1, below which it is dark.
    pub fn threshold(self) -> f32 {
        match self {
            Self::VeryDark => 0.07,
            Self::Standard => 0.13,
            Self::Dim => 0.22,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FaceSettings {
    pub enabled: bool,
    pub on_wake: bool,
    pub on_lock: bool,
    /// Needs permission to see the keyboard on macOS.
    pub on_space: bool,
    pub matching: FaceMatch,
    pub liveness: FaceLiveness,
    pub distance: FaceDistance,
    pub style: FaceStyle,
    /// How long a scan looks for a face, 3 to 10.
    pub seconds: u8,
    /// Tries once more by itself after a scan that found nobody.
    pub retry_once: bool,
    pub retry_on_hover: bool,
    /// Lights the edges of the screen when the room is too dark.
    pub edge_light: bool,
    pub darkness: FaceDarkness,
    pub sound: bool,
    pub haptics: bool,
    /// Days without an unlock after which the person has to prove who they are
    /// again. 0 for never.
    pub idle_days: u8,
    /// Answers `sudo` in a terminal too. Only on macOS.
    pub sudo: bool,
}

impl Default for FaceSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            on_wake: true,
            on_lock: true,
            on_space: false,
            matching: FaceMatch::default(),
            liveness: FaceLiveness::default(),
            distance: FaceDistance::default(),
            style: FaceStyle::default(),
            seconds: 5,
            retry_once: false,
            retry_on_hover: true,
            edge_light: true,
            darkness: FaceDarkness::default(),
            sound: false,
            haptics: true,
            idle_days: 30,
            sudo: false,
        }
    }
}
