// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Prints platform events. `cargo run -p capsule-platform --example watch [toggle|next|previous]`
use capsule_core::{MediaCommand, PlatformEvent};
use std::sync::mpsc;

fn main() {
    let (tx, rx) = mpsc::channel();
    let controller = capsule_platform::spawn(tx);
    let command = match std::env::args().nth(1).as_deref() {
        Some("toggle") => Some(MediaCommand::Toggle),
        Some("next") => Some(MediaCommand::Next),
        Some("previous") => Some(MediaCommand::Previous),
        _ => None,
    };
    if let Some(command) = command {
        std::thread::sleep(std::time::Duration::from_secs(2));
        println!("{command:?} -> {:?}", controller.send(command));
    }
    for event in rx {
        match event {
            PlatformEvent::Media(Some(mut m)) => {
                let artwork = m.artwork.take().map(|a| a.len());
                println!("{m:#?} artwork bytes: {artwork:?}");
            }
            other => println!("{other:?}"),
        }
    }
}
