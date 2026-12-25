// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Runs the Linux backend's drag and drop logic, and its unit tests, on any
//! Unix host.

#![cfg(unix)]
// The backends use what nothing here does.
#![allow(dead_code)]

#[path = "../src/linux/dnd.rs"]
mod dnd;
#[path = "../src/linux/x11/xdnd.rs"]
mod xdnd;
