// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A credential provider for the Windows lock screen. The app recognizes its
//! owner and sends the password here; this hands it to Windows, once.
//!
//! Windows loads it into LogonUI as SYSTEM. It adds one tile for the unlock and
//! only when a password has arrived, filters nothing, and leaves every other
//! way to sign in as it is. Every entry point catches panics.

// On other systems only the tests use these.
#![cfg_attr(not(windows), allow(dead_code))]

mod logic;
// Some of it is the app's half.
#[allow(dead_code)]
mod wire;

#[cfg(windows)]
mod com;
#[cfg(windows)]
mod pipe;
#[cfg(windows)]
mod provider;
#[cfg(windows)]
mod system;
