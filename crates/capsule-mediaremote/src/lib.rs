// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The macOS now-playing session, through the private MediaRemote framework.
//!
//! Since macOS 15.4, MediaRemote answers only Apple's own binaries. So this
//! crate builds two ways from the same code:
//!
//! - as a Rust library, called in-process on older systems;
//! - as a dynamic library that `/usr/bin/perl` loads on newer ones. It then
//!   writes one [`Report`] per line to stdout and reads one [`Request`] per
//!   line from stdin.
//!
//! On other systems the crate is empty apart from the message types.

use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
mod helper;
#[cfg(target_os = "macos")]
mod session;
#[cfg(target_os = "macos")]
pub use session::Session;

/// What is playing. `None` on the wire means nothing is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub source: String,
    pub duration: Option<f64>,
    pub elapsed: f64,
    /// Unix epoch seconds at which `elapsed` was true.
    pub timestamp: f64,
    pub playing: bool,
    pub rate: f64,
    /// Identifies the artwork, so its bytes are sent only when they change.
    pub artwork_key: Option<String>,
    /// Base64. Missing when the reader already has `artwork_key`.
    pub artwork: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Toggle,
    Next,
    Previous,
    Seek(f64),
}
