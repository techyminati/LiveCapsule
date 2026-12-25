// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Turns a backend on and off while the app runs.

use std::sync::mpsc::{channel, Receiver, Sender};

/// The app's end. The backend starts switched off.
pub struct Switch(Sender<bool>);

impl Switch {
    pub(crate) fn new() -> (Self, Receiver<bool>) {
        let (sender, receiver) = channel();
        (Self(sender), receiver)
    }

    pub fn set(&self, on: bool) {
        // Fails only when the backend is gone, which it has logged.
        let _ = self.0.send(on);
    }
}
