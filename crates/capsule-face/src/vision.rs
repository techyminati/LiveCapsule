// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Finds faces and tells them apart. The same code and models everywhere.

mod align;
mod detect;
mod embed;
mod mesh;
mod pixels;
mod quality;

use crate::{Embedding, Face, Frame};
use capsule_core::FaceMatch;
use std::sync::Arc;
use tract_onnx::prelude::*;

type Model = Arc<TypedRunnableModel>;

/// Landmarks take time, and only the nearest faces can be the person.
const DETAILED: usize = 2;

pub trait Vision: Send + Sync {
    /// Embeddings of two models cannot be compared. Kept with every sample.
    fn model(&self) -> &'static str;
    /// Every face, with landmarks, pose, and quality for the largest ones.
    fn faces(&self, frame: &Frame) -> Vec<Face>;
    fn embed(&self, frame: &Frame, face: &Face) -> Option<Embedding>;
}

/// Loads the models. Takes a moment, so not on the window's thread.
pub fn load() -> Result<Arc<dyn Vision>, String> {
    let failed = |what: &str, e: TractError| format!("cannot load the {what} model: {e:#}");
    Ok(Arc::new(Models {
        detector: detect::load().map_err(|e| failed("face detection", e))?,
        mesh: mesh::load().map_err(|e| failed("face landmark", e))?,
        embedder: embed::load().map_err(|e| failed("face recognition", e))?,
    }))
}

/// The least cosine similarity of two embeddings that counts as one person.
pub fn threshold(matching: FaceMatch) -> f32 {
    match matching {
        FaceMatch::Relaxed => 0.58,
        FaceMatch::Standard => 0.63,
        FaceMatch::Strict => 0.68,
    }
}

struct Models {
    detector: Model,
    mesh: Model,
    embedder: Model,
}

impl Vision for Models {
    fn model(&self) -> &'static str {
        "arcface-w600k-mbf"
    }

    fn faces(&self, frame: &Frame) -> Vec<Face> {
        let found = detect::detect(&self.detector, frame).unwrap_or_else(|e| {
            log::warn!("face detection failed: {e:#}");
            Vec::new()
        });
        found
            .into_iter()
            .enumerate()
            .map(|(i, found)| self.describe(frame, found, i < DETAILED))
            .collect()
    }

    fn embed(&self, frame: &Frame, face: &Face) -> Option<Embedding> {
        let aligned = aligned(frame, &face.points)?;
        embed::embed(&self.embedder, &aligned).unwrap_or_else(|e| {
            log::warn!("face recognition failed: {e:#}");
            None
        })
    }
}

impl Models {
    fn describe(&self, frame: &Frame, found: detect::Found, detailed: bool) -> Face {
        let mut face = Face {
            bounds: found.bounds,
            score: found.score,
            points: found.points,
            landmarks: None,
            pose: None,
            quality: None,
        };
        if !detailed {
            return face;
        }
        let eyes = (face.points[0], face.points[1]);
        match mesh::measure(&self.mesh, frame, face.bounds, eyes) {
            Ok(Some((landmarks, pose))) => {
                // Steadier than the detector's, which tells people apart
                // measurably better.
                face.points = mesh::five(&landmarks);
                face.landmarks = Some(landmarks);
                face.pose = Some(pose);
            }
            Ok(None) => {}
            Err(e) => log::warn!("face landmarks failed: {e:#}"),
        }
        let turn = face
            .pose
            .map_or_else(|| mesh::rough_turn(&face.points), |p| p.yaw.hypot(p.pitch));
        face.quality = aligned(frame, &face.points)
            .map(|picture| quality::quality(&picture, face.bounds.width, turn));
        face
    }
}

/// The face as the recognition model wants it: 112 pixels square, with the
/// eyes, nose, and mouth in their places.
fn aligned(frame: &Frame, points: &[crate::Point; 5]) -> Option<Vec<u8>> {
    let to_source = align::fit(points, &align::TEMPLATE)?.inverse()?;
    Some(pixels::warp(frame, to_source, align::SIDE, align::SIDE))
}
