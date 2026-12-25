// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Looks for a newer release on GitHub, once a day. It reads where the "latest
//! release" page leads, which is the page of the newest tag, and sends nothing
//! about this computer.

use crate::Switch;
use capsule_core::{PlatformEvent, Release};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
const DAILY: Duration = Duration::from_secs(24 * 3600);
/// After a failure, such as when there is no network yet.
const RETRY: Duration = Duration::from_secs(1800);

/// Contacts nobody until it is switched on. `current` is this app's version.
pub fn spawn(events: Sender<PlatformEvent>, current: &'static str) -> Switch {
    let (switch, switched) = Switch::new();
    std::thread::spawn(move || run(&events, &switched, current));
    switch
}

fn run(events: &Sender<PlatformEvent>, switched: &Receiver<bool>, current: &str) {
    let mut on = false;
    let mut told = None;
    loop {
        let wait = if on {
            match latest() {
                Ok(page) => {
                    let found = newer(&page, current);
                    if found != told {
                        told.clone_from(&found);
                        if events.send(PlatformEvent::Update(found)).is_err() {
                            return;
                        }
                    }
                    DAILY
                }
                Err(error) => {
                    log::info!("could not look for a new version: {error}");
                    RETRY
                }
            }
        } else {
            // Nothing to do until someone switches it on.
            Duration::MAX
        };
        on = match switched.recv_timeout(wait) {
            Ok(on) => on,
            Err(RecvTimeoutError::Timeout) => on,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if !on && told.take().is_some() && events.send(PlatformEvent::Update(None)).is_err() {
            return;
        }
    }
}

/// Where the page of the latest release leads.
fn latest() -> Result<String, String> {
    let output = curl()
        .args(["--silent", "--show-error", "--head"])
        .args(["--proto", "=https", "--max-time", "20"])
        .args(["--output", if cfg!(windows) { "NUL" } else { "/dev/null" }])
        .args(["--write-out", "%{redirect_url}"])
        .arg(format!("{RELEASES}/latest"))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

#[cfg(not(windows))]
fn curl() -> Command {
    Command::new("curl")
}

/// The one that comes with Windows, without a console window.
#[cfg(windows)]
fn curl() -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let mut command = Command::new(std::path::Path::new(&root).join("System32\\curl.exe"));
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// The release behind `page`, if it is newer than `current`. Only plain tags
/// such as "v1.2.0" count.
fn newer(page: &str, current: &str) -> Option<Release> {
    let tag = page.strip_prefix(RELEASES)?.strip_prefix("/tag/v")?;
    let version = parse(tag)?;
    (version > parse(current)?).then(|| {
        let (major, minor, patch) = version;
        let version = format!("{major}.{minor}.{patch}");
        Release {
            url: format!("{RELEASES}/tag/v{version}"),
            version,
        }
    })
}

fn parse(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.split('.').map(|part| {
        // `parse` would also take "+1".
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())
            .flatten()
    });
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(tag: &str) -> String {
        format!("{RELEASES}/tag/{tag}")
    }

    #[test]
    fn only_newer_plain_releases_count() {
        let found = newer(&page("v1.10.0"), "1.9.3").expect("newer");
        assert_eq!(found.version, "1.10.0");
        assert_eq!(found.url, page("v1.10.0"));
        for old in ["v1.9.3", "v1.9.2", "v0.99.99"] {
            assert_eq!(newer(&page(old), "1.9.3"), None, "{old}");
        }
    }

    #[test]
    fn anything_unexpected_is_ignored() {
        for tag in [
            "",
            "v",
            "v2",
            "v2.0",
            "v2.0.0.1",
            "v2.0.0-beta",
            "2.0.0",
            "v+2.0.0",
            "v2.0.x",
            "v2.0.0?x=1",
            "v99999999999.0.0",
        ] {
            assert_eq!(newer(&page(tag), "1.0.0"), None, "{tag:?}");
        }
        assert_eq!(newer("", "1.0.0"), None);
        assert_eq!(
            newer("https://evil.example/releases/tag/v9.0.0", "1.0.0"),
            None
        );
    }
}
