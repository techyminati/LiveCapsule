// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Faces and their five points, with the YuNet detector.

use super::align::Similarity;
use super::{pixels, Model};
use crate::{Frame, Point};
use capsule_core::Rect;
use tract_onnx::prelude::*;

const MODEL: &[u8] = include_bytes!("../../models/yunet.onnx");
/// The side of the square the detector looks at.
const SIDE: usize = 320;
const STRIDES: [usize; 3] = [8, 16, 32];
const MIN_SCORE: f32 = 0.7;
/// Two boxes that overlap more than this are one face.
const MAX_OVERLAP: f32 = 0.3;

pub(super) fn load() -> TractResult<Model> {
    let input = f32::fact([1, 3, SIDE, SIDE]);
    let mut bytes = MODEL;
    tract_onnx::onnx()
        .model_for_read(&mut bytes)?
        .with_input_fact(0, input.into())?
        .into_optimized()?
        .into_runnable()
}

pub(super) struct Found {
    pub bounds: Rect,
    pub score: f32,
    pub points: [Point; 5],
}

/// Largest first.
pub(super) fn detect(model: &Model, frame: &Frame) -> TractResult<Vec<Found>> {
    let longest = frame.width.max(frame.height);
    if longest == 0 {
        return Ok(Vec::new());
    }
    // The frame sits in the top left corner of the square; the rest stays black.
    let step = longest as f32 / SIDE as f32;
    let width = ((frame.width as f32 / step).round() as usize).clamp(1, SIDE);
    let height = ((frame.height as f32 / step).round() as usize).clamp(1, SIDE);
    let to_source = Similarity {
        a: step,
        b: 0.0,
        tx: (step - 1.0) / 2.0,
        ty: (step - 1.0) / 2.0,
    };
    let small = pixels::warp(frame, to_source, width, height);
    // Blue, green, red, from 0 to 255.
    let input = tract_ndarray::Array4::from_shape_fn((1, 3, SIDE, SIDE), |(_, c, y, x)| {
        if x < width && y < height {
            f32::from(small[(y * width + x) * 3 + 2 - c])
        } else {
            0.0
        }
    });
    let outputs = model.run(tvec!(Tensor::from(input).into()))?;
    let values = outputs
        .iter()
        .map(|t| t.to_plain_array_view::<f32>())
        .collect::<TractResult<Vec<_>>>()?;

    let mut found = Vec::new();
    for (level, stride) in STRIDES.into_iter().enumerate() {
        // Outputs come as class, object, box, and points, each for the three strides.
        let take = |kind: usize| {
            values
                .get(kind * STRIDES.len() + level)
                .and_then(|v| v.as_slice())
        };
        let (Some(class), Some(object), Some(boxes), Some(points)) =
            (take(0), take(1), take(2), take(3))
        else {
            continue;
        };
        decode(
            class,
            object,
            boxes,
            points,
            stride,
            SIDE / stride,
            &mut found,
        );
    }
    // Back to the frame's pixels.
    for face in &mut found {
        let r = face.bounds;
        let at = to_source.apply((r.x, r.y));
        face.bounds = Rect::new(at.0, at.1, r.width * step, r.height * step);
        face.points = face.points.map(|p| to_source.apply(p));
    }
    Ok(suppress(found))
}

/// One stride's grid: a face may sit in each of its cells.
fn decode(
    class: &[f32],
    object: &[f32],
    boxes: &[f32],
    points: &[f32],
    stride: usize,
    columns: usize,
    found: &mut Vec<Found>,
) {
    let cells = class
        .iter()
        .zip(object)
        .zip(boxes.as_chunks::<4>().0)
        .zip(points.as_chunks::<10>().0);
    let stride = stride as f32;
    for (index, (((class, object), b), p)) in cells.enumerate() {
        let score = (class.clamp(0.0, 1.0) * object.clamp(0.0, 1.0)).sqrt();
        if score < MIN_SCORE {
            continue;
        }
        let (column, row) = ((index % columns) as f32, (index / columns) as f32);
        let (cx, cy) = ((column + b[0]) * stride, (row + b[1]) * stride);
        let (w, h) = (b[2].exp() * stride, b[3].exp() * stride);
        if !(cx.is_finite() && cy.is_finite() && w.is_finite() && h.is_finite()) {
            continue;
        }
        found.push(Found {
            bounds: Rect::new(cx - w / 2.0, cy - h / 2.0, w, h),
            score,
            // The model names the person's right eye first, which is the
            // picture's left.
            points: std::array::from_fn(|i| {
                ((p[2 * i] + column) * stride, (p[2 * i + 1] + row) * stride)
            }),
        });
    }
}

fn overlap(a: Rect, b: Rect) -> f32 {
    let w = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
    let h = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let both = w * h;
    both / (a.width * a.height + b.width * b.height - both)
}

/// Keeps the surest of the boxes around each face, then puts the largest first.
fn suppress(mut found: Vec<Found>) -> Vec<Found> {
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Found> = Vec::new();
    for face in found {
        if kept
            .iter()
            .all(|k| overlap(k.bounds, face.bounds) <= MAX_OVERLAP)
        {
            kept.push(face);
        }
    }
    kept.sort_by(|a, b| {
        (b.bounds.width * b.bounds.height).total_cmp(&(a.bounds.width * a.bounds.height))
    });
    kept
}
