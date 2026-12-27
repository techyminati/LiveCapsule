// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The whole way from a picture to who it is, with the models that ship.

use capsule_core::FaceMatch;
use capsule_face::{vision, Embedding, Face, Frame};
use std::time::Instant;

fn picture(name: &str) -> Frame {
    let path = format!("{}/tests/faces/{name}.jpg", env!("CARGO_MANIFEST_DIR"));
    let image = image::open(path).unwrap().into_rgb8();
    Frame {
        id: 1,
        at: Instant::now(),
        width: image.width(),
        height: image.height(),
        rgb: image.into_raw(),
    }
}

fn inside(face: &Face, (x, y): (f32, f32)) -> bool {
    let b = face.bounds;
    b.contains(x, y)
}

#[test]
fn one_person_is_told_from_another() {
    let vision = vision::load().unwrap();
    let see = |name: &str| -> Embedding {
        let frame = picture(name);
        let faces = vision.faces(&frame);
        assert_eq!(faces.len(), 1, "{name}");
        let face = &faces[0];

        assert!(face.score > 0.8);
        // Left of the picture first, eyes above the nose above the mouth.
        let [left_eye, right_eye, nose, left_mouth, right_mouth] = face.points;
        assert!(left_eye.0 < right_eye.0 && left_mouth.0 < right_mouth.0);
        assert!(left_eye.1 < nose.1 && nose.1 < left_mouth.1);
        assert!(face.points.iter().all(|&p| inside(face, p)));

        let landmarks = face.landmarks.as_ref().unwrap();
        let middle = |line: &[(f32, f32)]| {
            let sum = line.iter().fold((0.0, 0.0), |s, p| (s.0 + p.0, s.1 + p.1));
            (sum.0 / line.len() as f32, sum.1 / line.len() as f32)
        };
        assert!(middle(&landmarks.left_eye).0 < middle(&landmarks.right_eye).0);
        assert!(middle(&landmarks.left_brow).1 < middle(&landmarks.left_eye).1);
        assert!(middle(&landmarks.outer_lips).1 > middle(&landmarks.nose).1);
        assert!(landmarks.contour.first().unwrap().0 < landmarks.contour.last().unwrap().0);

        let pose = face.pose.unwrap();
        assert!(pose.yaw.abs() < 0.35 && pose.pitch.abs() < 0.45, "{pose:?}");
        assert!(face.quality.unwrap() > 0.5, "{:?}", face.quality);

        let embedding = vision.embed(&frame, face).unwrap();
        let length: f32 = embedding.0.iter().map(|v| v * v).sum();
        assert!((length - 1.0).abs() < 1e-4);
        embedding
    };
    let likeness =
        |a: &Embedding, b: &Embedding| -> f32 { a.0.iter().zip(&b.0).map(|(a, b)| a * b).sum() };

    let armstrong = see("armstrong_1969");
    let younger = see("armstrong_1958");
    let aldrin = see("aldrin_1969");
    // Eleven years lie between the two, which is more than a match has to span.
    assert!(likeness(&armstrong, &younger) > 0.5);
    assert!(likeness(&armstrong, &aldrin) < vision::threshold(FaceMatch::Relaxed));
    assert!(likeness(&younger, &aldrin) < vision::threshold(FaceMatch::Relaxed));
}

#[test]
fn a_blank_picture_has_no_face() {
    let vision = vision::load().unwrap();
    let frame = Frame {
        id: 1,
        at: Instant::now(),
        width: 640,
        height: 480,
        rgb: vec![128; 640 * 480 * 3],
    };
    assert!(vision.faces(&frame).is_empty());
}

#[test]
fn stricter_settings_ask_for_more_likeness() {
    let [relaxed, standard, strict] =
        [FaceMatch::Relaxed, FaceMatch::Standard, FaceMatch::Strict].map(vision::threshold);
    assert!(relaxed < standard && standard < strict);
}
