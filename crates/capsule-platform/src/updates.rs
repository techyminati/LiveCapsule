// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Looks for a newer release on GitHub.

use crate::Switch;
use capsule_core::PlatformEvent;
use std::sync::mpsc::Sender;

/// Contacts nobody until it is switched on.
pub fn spawn(_events: Sender<PlatformEvent>, _current: &'static str) -> Switch {
    Switch::new().0
}
