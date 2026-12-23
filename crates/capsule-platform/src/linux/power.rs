// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use capsule_core::PlatformEvent;
use std::sync::mpsc::Sender;

pub fn spawn(events: Sender<PlatformEvent>) {
    let _ = events.send(PlatformEvent::Power(None));
}
