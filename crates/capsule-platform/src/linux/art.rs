// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Turns an artwork URL into encoded bytes, off the event thread.

use crate::linux_parse::{art_source, ArtSource, ART_LIMIT};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read},
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

pub fn load(url: &str) -> Option<Arc<[u8]>> {
    let bytes = match art_source(url)? {
        ArtSource::File(path) => read_file(PathBuf::from(OsString::from_vec(path))),
        ArtSource::Inline(bytes) => Some(bytes),
        ArtSource::Https(url) => fetch(&url),
    }?;
    Some(bytes.into())
}

fn read_file(path: PathBuf) -> Option<Vec<u8>> {
    // Opening a FIFO or device named by a player could block forever.
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    read_capped(File::open(path).ok()?)
}

fn read_capped(source: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    source
        .take(ART_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (!bytes.is_empty() && bytes.len() <= ART_LIMIT).then_some(bytes)
}

fn fetch(url: &str) -> Option<Vec<u8>> {
    let child = Command::new("curl")
        .args(["--fail", "--silent", "--location", "--globoff"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--max-time", "6", "--max-filesize", "8M", "--url", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            static WARNED: AtomicBool = AtomicBool::new(false);
            if error.kind() == io::ErrorKind::NotFound && !WARNED.swap(true, Ordering::Relaxed) {
                log::warn!("curl is not installed, so online artwork is not shown");
            }
            return None;
        }
    };
    let bytes = child.stdout.take().and_then(read_capped);
    // curl may still be writing when the size cap was hit.
    if bytes.is_none() {
        let _ = child.kill();
    }
    let ok = child.wait().is_ok_and(|status| status.success());
    bytes.filter(|_| ok)
}
