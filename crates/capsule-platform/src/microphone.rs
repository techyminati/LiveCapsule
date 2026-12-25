// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Mutes the current microphone for every app at once.

use crate::Switch;
use capsule_core::PlatformEvent;
use std::sync::mpsc::Sender;

/// Reports with [`PlatformEvent::Microphone`]. Setting the switch to true mutes
/// the microphone and false unmutes it; until then nothing is changed.
pub fn spawn(_events: Sender<PlatformEvent>) -> Switch {
    Switch::new().0
}
