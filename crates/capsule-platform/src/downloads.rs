// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Follows the downloads of the person's browsers.

use crate::Switch;
use capsule_core::PlatformEvent;
use std::sync::mpsc::Sender;

/// Looks at nothing until it is switched on.
pub fn spawn(_events: Sender<PlatformEvent>) -> Switch {
    Switch::new().0
}
