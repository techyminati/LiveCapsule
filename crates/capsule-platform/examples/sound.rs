// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Prints volume, output, and privacy events.
//! `cargo run -p capsule-platform --example sound [seconds]`
use capsule_core::PlatformEvent;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn main() {
    let seconds = std::env::args()
        .nth(1)
        .and_then(|n| n.parse().ok())
        .unwrap_or(30);
    let (tx, rx) = mpsc::channel();
    let _controller = capsule_platform::spawn(tx);
    let start = Instant::now();
    let end = start + Duration::from_secs(seconds);
    while let Ok(event) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
        if matches!(
            event,
            PlatformEvent::Volume(_) | PlatformEvent::Output(_) | PlatformEvent::Privacy(_)
        ) {
            println!("{:6.2}s {event:?}", start.elapsed().as_secs_f32());
        }
    }
}
