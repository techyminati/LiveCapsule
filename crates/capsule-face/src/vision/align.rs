// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Turning, scaling, and moving a face onto the place the model expects it.

use crate::Point;

/// The side of the aligned picture.
pub(super) const SIDE: usize = 112;

/// Where the five points of a face belong in it: left eye, right eye, nose,
/// left and right corner of the mouth, "left" being the picture's.
pub(super) const TEMPLATE: [Point; 5] = [
    (38.2946, 51.6963),
    (73.5318, 51.5014),
    (56.0252, 71.7366),
    (41.5493, 92.3655),
    (70.7299, 92.2041),
];

/// Rotation, one scale, and translation: `x' = a x - b y + tx`,
/// `y' = b x + a y + ty`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Similarity {
    pub a: f32,
    pub b: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Similarity {
    pub fn apply(&self, (x, y): Point) -> Point {
        (
            self.a * x - self.b * y + self.tx,
            self.b * x + self.a * y + self.ty,
        )
    }

    pub fn scale(&self) -> f32 {
        self.a.hypot(self.b)
    }

    pub fn inverse(&self) -> Option<Self> {
        let d = self.a * self.a + self.b * self.b;
        if !(d.is_finite() && d > 1e-12) {
            return None;
        }
        let (a, b) = (self.a / d, -self.b / d);
        Some(Self {
            a,
            b,
            tx: -(a * self.tx - b * self.ty),
            ty: -(b * self.tx + a * self.ty),
        })
    }
}

/// The transform that moves `from` closest to `to`, by least squares. None when
/// the points do not say, as when they all coincide.
pub(super) fn fit(from: &[Point], to: &[Point]) -> Option<Similarity> {
    if from.len() != to.len() || from.len() < 2 {
        return None;
    }
    let mean = |points: &[Point]| {
        let n = points.len() as f32;
        let sum = points
            .iter()
            .fold((0.0, 0.0), |s, p| (s.0 + p.0, s.1 + p.1));
        (sum.0 / n, sum.1 / n)
    };
    let (source, target) = (mean(from), mean(to));
    let (mut real, mut imaginary, mut norm) = (0.0f32, 0.0f32, 0.0f32);
    for (p, q) in from.iter().zip(to) {
        let p = (p.0 - source.0, p.1 - source.1);
        let q = (q.0 - target.0, q.1 - target.1);
        real += q.0 * p.0 + q.1 * p.1;
        imaginary += q.1 * p.0 - q.0 * p.1;
        norm += p.0 * p.0 + p.1 * p.1;
    }
    if !(norm.is_finite() && norm > 1e-6) {
        return None;
    }
    let (a, b) = (real / norm, imaginary / norm);
    Some(Similarity {
        a,
        b,
        tx: target.0 - (a * source.0 - b * source.1),
        ty: target.1 - (b * source.0 + a * source.1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point, b: Point) -> bool {
        (a.0 - b.0).abs() < 1e-2 && (a.1 - b.1).abs() < 1e-2
    }

    #[test]
    fn a_turned_and_scaled_face_fits_back_onto_the_template() {
        let moved = Similarity {
            a: 2.0 * 0.3f32.cos(),
            b: 2.0 * 0.3f32.sin(),
            tx: 300.0,
            ty: 120.0,
        };
        let seen = TEMPLATE.map(|p| moved.apply(p));
        let back = fit(&seen, &TEMPLATE).unwrap();
        for (seen, wanted) in seen.iter().zip(TEMPLATE) {
            assert!(close(back.apply(*seen), wanted));
        }
        let inverse = back.inverse().unwrap();
        assert!(close(inverse.apply(TEMPLATE[2]), seen[2]));
    }

    #[test]
    fn points_in_one_place_fit_nothing() {
        assert!(fit(&[(3.0, 3.0); 5], &TEMPLATE).is_none());
    }
}
