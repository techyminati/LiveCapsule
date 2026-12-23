// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A damped spring solved in closed form, so the path does not depend on frame rate.

use std::f32::consts::TAU;

#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    response: f32,
    damping: f32,
}

impl Spring {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            response: 0.4,
            damping: 1.0,
        }
    }

    /// Aims somewhere else. Value and velocity carry over, so interruption is smooth.
    pub fn retarget(&mut self, target: f32, response: f32, damping: f32) {
        self.target = target;
        self.response = response;
        self.damping = damping;
    }

    pub fn snap(&mut self) {
        self.value = self.target;
        self.velocity = 0.0;
    }

    pub fn advance(&mut self, seconds: f32) {
        if self.settled() {
            self.snap();
            return;
        }
        let omega = TAU / self.response;
        let zeta = self.damping.min(1.0);
        let x = self.value - self.target;
        let v = self.velocity;
        let (x, v) = if zeta < 1.0 {
            let damped = omega * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * omega * seconds).exp();
            let b = (v + zeta * omega * x) / damped;
            let (sin, cos) = (damped * seconds).sin_cos();
            (
                decay * (x * cos + b * sin),
                decay
                    * ((b * damped - zeta * omega * x) * cos
                        - (x * damped + zeta * omega * b) * sin),
            )
        } else {
            let decay = (-omega * seconds).exp();
            let b = v + omega * x;
            (
                (x + b * seconds) * decay,
                (b - omega * (x + b * seconds)) * decay,
            )
        };
        self.value = self.target + x;
        self.velocity = v;
        if self.settled() {
            self.snap();
        }
    }

    pub fn settled(&self) -> bool {
        (self.value - self.target).abs() < 0.05 && self.velocity.abs() < 0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(spring: &mut Spring, steps: usize, dt: f32) {
        for _ in 0..steps {
            spring.advance(dt);
        }
    }

    #[test]
    fn converges_and_is_frame_rate_independent() {
        let mut fast = Spring::new(30.0);
        fast.retarget(164.0, 0.42, 0.76);
        let mut slow = fast;
        run(&mut fast, 24, 1.0 / 120.0);
        run(&mut slow, 6, 1.0 / 30.0);
        assert!((fast.value - slow.value).abs() < 0.01);
        run(&mut fast, 300, 1.0 / 120.0);
        assert!(fast.settled());
        assert_eq!(fast.value, 164.0);
    }

    #[test]
    fn interruption_keeps_velocity() {
        let mut spring = Spring::new(0.0);
        spring.retarget(100.0, 0.42, 0.76);
        run(&mut spring, 10, 0.01);
        let (value, velocity) = (spring.value, spring.velocity);
        spring.retarget(0.0, 0.38, 0.9);
        assert_eq!((spring.value, spring.velocity), (value, velocity));
        spring.advance(0.005);
        assert!(spring.value > value, "momentum carries it forward first");
        run(&mut spring, 200, 0.01);
        assert!(spring.settled());
    }
}
