// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The next meeting in the person's calendar.

use crate::Switch;
use capsule_core::PlatformEvent;
use std::sync::mpsc::Sender;

/// Reads nothing, and asks for no permission, until it is switched on.
pub fn spawn(_events: Sender<PlatformEvent>) -> Switch {
    Switch::new().0
}
