// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use capsule_core::{MediaCommand, MediaController, PlatformEvent};
use std::sync::{mpsc::Sender, Arc};

struct Stub;

impl MediaController for Stub {
    fn send(&self, _command: MediaCommand) -> Result<(), String> {
        Err("not implemented".into())
    }
}

pub fn spawn(events: Sender<PlatformEvent>) -> Arc<dyn MediaController> {
    let _ = events.send(PlatformEvent::Media(None));
    Arc::new(Stub)
}
