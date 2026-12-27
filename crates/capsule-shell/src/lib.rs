// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Everything around the island: tray menu, settings file, open at login,
//! single instance, the clock, the system's reduced-motion preference, and when
//! to speak of a new version.

pub mod autostart;
pub mod clock;
pub mod instance;
pub mod motion;
pub mod open;
mod paths;
pub mod prompt;
pub mod reminder;
pub mod restart;
pub mod settings;
pub mod tray;
