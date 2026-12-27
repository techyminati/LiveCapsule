// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The 478 points of MediaPipe's face mesh, the outlines drawn from them, and
//! the turn of the head they give.

use super::align::{self, Similarity};
use super::{pixels, Model};
use crate::{Frame, Landmarks, Point, Pose};
use capsule_core::Rect;
use tract_tflite::prelude::*;

const MODEL: &[u8] = include_bytes!("../../models/face_mesh.tflite");
/// The side of the picture of one face the model looks at.
const SIDE: usize = 256;
const POINTS: usize = 478;
/// The crop is this many times the detected box, so that all of the head is in.
const MARGIN: f32 = 1.5;
/// Below this the model does not believe there is a face in the crop.
const MIN_PRESENCE: f32 = 0.5;

// The model's numbers for each outline. "Left" is the picture's.
const CONTOUR: &[usize] = &[
    127, 234, 93, 132, 58, 172, 136, 150, 149, 176, 148, 152, 377, 400, 378, 379, 365, 397, 288,
    361, 323, 454, 356,
];
const LEFT_BROW: &[usize] = &[70, 63, 105, 66, 107, 55, 65, 52, 53, 46];
const RIGHT_BROW: &[usize] = &[336, 296, 334, 293, 300, 276, 283, 282, 295, 285];
const LEFT_EYE: &[usize] = &[
    33, 246, 161, 160, 159, 158, 157, 173, 133, 155, 154, 153, 145, 144, 163, 7,
];
const RIGHT_EYE: &[usize] = &[
    362, 398, 384, 385, 386, 387, 388, 466, 263, 249, 390, 373, 374, 380, 381, 382,
];
/// Down one side of the bridge, under the nostrils, up the other, and the tip.
const NOSE: &[usize] = &[168, 236, 209, 129, 98, 97, 2, 326, 327, 358, 429, 456, 4];
const OUTER_LIPS: &[usize] = &[
    61, 185, 40, 39, 37, 0, 267, 269, 270, 409, 291, 375, 321, 405, 314, 17, 84, 181, 91, 146,
];
const INNER_LIPS: &[usize] = &[
    78, 191, 80, 81, 82, 13, 312, 311, 310, 415, 308, 324, 318, 402, 317, 14, 87, 178, 88, 95,
];

/// Pairs across the face, picture left first, and the top and bottom of it.
const ACROSS: [(usize, usize); 3] = [(33, 263), (133, 362), (234, 454)];
const FOREHEAD: usize = 10;
const CHIN: usize = 152;

pub(super) fn load() -> TractResult<Model> {
    let mut bytes = MODEL;
    tract_tflite::tflite()
        .model_for_read(&mut bytes)?
        .into_optimized()?
        .into_runnable()
}

/// The outlines and the pose of the face in `bounds`, whose eyes are at `eyes`.
pub(super) fn measure(
    model: &Model,
    frame: &Frame,
    bounds: Rect,
    eyes: (Point, Point),
) -> TractResult<Option<(Landmarks, Pose)>> {
    let to_source = crop(bounds, eyes);
    let picture = pixels::warp(frame, to_source, SIDE, SIDE);
    // Red, green, blue, from 0 to 1.
    let input = tract_ndarray::Array4::from_shape_fn((1, SIDE, SIDE, 3), |(_, y, x, c)| {
        f32::from(picture[(y * SIDE + x) * 3 + c]) / 255.0
    });
    let outputs = model.run(tvec!(Tensor::from(input).into()))?;
    let (Some(points), Some(presence)) = (outputs.first(), outputs.get(1)) else {
        return Ok(None);
    };
    let presence = presence.to_plain_array_view::<f32>()?;
    let presence = presence
        .iter()
        .next()
        .map_or(0.0, |&v| 1.0 / (1.0 + (-v).exp()));
    let points = points.to_plain_array_view::<f32>()?;
    let values: Vec<f32> = points.iter().copied().collect();
    if presence < MIN_PRESENCE || values.len() != POINTS * 3 {
        return Ok(None);
    }
    // Depth is in the same unit as width, so it scales with it.
    let scale = to_source.scale();
    let points: Vec<[f32; 3]> = values
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            let (x, y) = to_source.apply((p[0], p[1]));
            [x, y, p[2] * scale]
        })
        .collect();
    Ok(pose(&points).map(|pose| (outlines(&points), pose)))
}

/// Where in the frame each pixel of the crop comes from: a square around the
/// face, turned so that the eyes are level.
fn crop(bounds: Rect, (left, right): (Point, Point)) -> Similarity {
    let angle = (right.1 - left.1).atan2(right.0 - left.0);
    let step = bounds.width.max(bounds.height) * MARGIN / SIDE as f32;
    let (a, b) = (step * angle.cos(), step * angle.sin());
    let middle = (SIDE as f32 - 1.0) / 2.0;
    let turned = Similarity {
        a,
        b,
        tx: 0.0,
        ty: 0.0,
    };
    let offset = turned.apply((middle, middle));
    Similarity {
        tx: bounds.x + bounds.width / 2.0 - offset.0,
        ty: bounds.y + bounds.height / 2.0 - offset.1,
        ..turned
    }
}

fn outlines(points: &[[f32; 3]]) -> Landmarks {
    let line = |indices: &[usize]| {
        indices
            .iter()
            .filter_map(|&i| points.get(i))
            .map(|p| (p[0], p[1]))
            .collect()
    };
    Landmarks {
        contour: line(CONTOUR),
        left_brow: line(LEFT_BROW),
        right_brow: line(RIGHT_BROW),
        left_eye: line(LEFT_EYE),
        right_eye: line(RIGHT_EYE),
        nose: line(NOSE),
        outer_lips: line(OUTER_LIPS),
        inner_lips: line(INNER_LIPS),
    }
}

/// The five points, from the outlines: steadier than the detector's.
pub(super) fn five(found: &Landmarks) -> [Point; 5] {
    let middle = |line: &[Point]| {
        let n = line.len().max(1) as f32;
        let sum = line.iter().fold((0.0, 0.0), |s, p| (s.0 + p.0, s.1 + p.1));
        (sum.0 / n, sum.1 / n)
    };
    let at = |line: &[Point], i: usize| line.get(i).copied().unwrap_or_default();
    [
        middle(&found.left_eye),
        middle(&found.right_eye),
        at(&found.nose, NOSE.len() - 1),
        at(&found.outer_lips, 0),
        at(&found.outer_lips, OUTER_LIPS.len() / 2),
    ]
}

/// The turn of the head from points in space: x right, y down, z away from the
/// camera.
fn pose(points: &[[f32; 3]]) -> Option<Pose> {
    if points.len() < POINTS {
        return None;
    }
    let minus = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let unit = |a: [f32; 3]| {
        let n = dot(a, a).sqrt();
        (n.is_finite() && n > 1e-6).then(|| [a[0] / n, a[1] / n, a[2] / n])
    };
    let mut across = [0.0; 3];
    for (left, right) in ACROSS {
        let d = minus(points[right], points[left]);
        across = [across[0] + d[0], across[1] + d[1], across[2] + d[2]];
    }
    let right = unit(across)?;
    let down = minus(points[CHIN], points[FOREHEAD]);
    let along = dot(down, right);
    let down = unit(minus(
        down,
        [right[0] * along, right[1] * along, right[2] * along],
    ))?;
    // Out of the face, toward the camera when the person looks into it.
    let out = [
        right[2] * down[1] - right[1] * down[2],
        right[0] * down[2] - right[2] * down[0],
        right[1] * down[0] - right[0] * down[1],
    ];
    Some(Pose {
        // Turning to their own left moves the nose to the picture's right.
        yaw: out[0].atan2(-out[2]),
        pitch: out[1].atan2(out[0].hypot(out[2])),
        roll: right[1].atan2(right[0]),
    })
}

/// How much the face is turned, from the five points alone: for faces that have
/// no mesh. Rough, and only for judging quality.
pub(super) fn rough_turn(points: &[Point; 5]) -> f32 {
    let Some(to_template) = align::fit(points, &align::TEMPLATE) else {
        return 1.0;
    };
    let nose = to_template.apply(points[2]);
    let aside = (nose.0 - align::TEMPLATE[2].0) / 35.0;
    let up = (nose.1 - align::TEMPLATE[2].1) / 40.0;
    aside.hypot(up).atan()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain head seen straight on, then turned: `yaw` to the person's left,
    /// `pitch` down, `roll` clockwise in the picture.
    fn head(yaw: f32, pitch: f32, roll: f32) -> Vec<[f32; 3]> {
        let mut points = vec![[0.0; 3]; POINTS];
        for (i, (left, right)) in ACROSS.into_iter().enumerate() {
            let x = 30.0 + 10.0 * i as f32;
            points[left] = [-x, -20.0, 0.0];
            points[right] = [x, -20.0, 0.0];
        }
        points[FOREHEAD] = [0.0, -70.0, 0.0];
        points[CHIN] = [0.0, 70.0, 0.0];
        for p in &mut points {
            let [x, y, z] = *p;
            // Toward the camera is -z, so a nose point at -z moves to +x with yaw.
            let (y, z) = (
                y * pitch.cos() - z * pitch.sin(),
                y * pitch.sin() + z * pitch.cos(),
            );
            let (x, z) = (x * yaw.cos() - z * yaw.sin(), x * yaw.sin() + z * yaw.cos());
            let (x, y) = (
                x * roll.cos() - y * roll.sin(),
                x * roll.sin() + y * roll.cos(),
            );
            *p = [x, y, z];
        }
        points
    }

    /// Where a point in front of the face lands, to check the signs of `head`.
    #[test]
    fn the_synthetic_head_turns_the_way_it_says() {
        let nose = |yaw: f32, pitch: f32| {
            let (y, z) = (50.0 * pitch.sin(), -50.0 * pitch.cos());
            (-z * yaw.sin(), y)
        };
        assert!(nose(0.3, 0.0).0 > 0.0);
        assert!(nose(0.0, 0.3).1 > 0.0);
    }

    #[test]
    fn pose_has_the_signs_the_contract_asks_for() {
        for (yaw, pitch, roll) in [
            (0.0, 0.0, 0.0),
            (0.5, 0.0, 0.0),
            (-0.5, 0.0, 0.0),
            (0.0, 0.4, 0.0),
            (0.0, -0.4, 0.0),
            (0.0, 0.0, 0.3),
        ] {
            let found = pose(&head(yaw, pitch, roll)).unwrap();
            assert!((found.yaw - yaw).abs() < 1e-3, "{found:?} {yaw}");
            assert!((found.pitch - pitch).abs() < 1e-3, "{found:?} {pitch}");
            assert!((found.roll - roll).abs() < 1e-3, "{found:?} {roll}");
        }
    }

    #[test]
    fn the_crop_is_level_with_the_eyes_and_centered_on_the_face() {
        let bounds = Rect::new(100.0, 100.0, 100.0, 120.0);
        let to_source = crop(bounds, ((120.0, 140.0), (180.0, 200.0)));
        let middle = to_source.apply((127.5, 127.5));
        assert!((middle.0 - 150.0).abs() < 1e-3 && (middle.1 - 160.0).abs() < 1e-3);
        // Across the crop runs along the line of the eyes.
        let (a, b) = (to_source.apply((0.0, 0.0)), to_source.apply((10.0, 0.0)));
        assert!(((b.0 - a.0) - (b.1 - a.1)).abs() < 1e-3 && b.0 > a.0);
    }
}
