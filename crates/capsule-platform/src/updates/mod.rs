// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Looks for a newer release on GitHub, every four hours and when someone asks. It reads where the "latest
//! release" page leads, which is the page of the newest tag, and sends nothing
//! about this computer. Installs that release when someone asks for it.

mod install;

pub use install::{clean_up, install, installs_itself};

use crate::curl;
use capsule_core::{PlatformEvent, Release};
use std::process::Stdio;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
const INTERVAL: Duration = Duration::from_secs(4 * 3600);
/// After a failure, such as when there is no network yet.
const RETRY: Duration = Duration::from_secs(1800);

enum Order {
    Watch(bool),
    Look,
}

/// The app's end.
pub struct Updates(Sender<Order>);

impl Updates {
    /// Whether to look every few hours. Starts switched off.
    pub fn watch(&self, on: bool) {
        self.order(Order::Watch(on));
    }

    /// Looks now, also while it is switched off.
    pub fn look(&self) {
        self.order(Order::Look);
    }

    fn order(&self, order: Order) {
        // Fails only when the thread is gone, which ends with the app.
        let _ = self.0.send(order);
    }
}

/// Contacts nobody until it is told to. `current` is this app's version.
pub fn spawn(events: Sender<PlatformEvent>, current: &'static str) -> Updates {
    let (orders, inbox) = channel();
    std::thread::spawn(move || run(&events, &inbox, current, latest));
    Updates(orders)
}

fn run(
    events: &Sender<PlatformEvent>,
    orders: &Receiver<Order>,
    current: &str,
    latest: impl Fn() -> Result<String, String>,
) {
    let (mut on, mut asked) = (false, false);
    let mut told = None;
    loop {
        let mut wait = Duration::MAX;
        if on || asked {
            let page = latest().and_then(|page| {
                // Such as the sign-in page of a network in a hotel.
                let known = page.starts_with(RELEASES);
                known.then_some(page).ok_or("not a release".into())
            });
            let worked = page.is_ok();
            match page {
                Ok(page) => {
                    let found = newer(&page, current);
                    if found != told {
                        told.clone_from(&found);
                        if events.send(PlatformEvent::Update(found)).is_err() {
                            return;
                        }
                    }
                }
                Err(error) => log::info!("could not look for a new version: {error}"),
            }
            let looked = PlatformEvent::LookedForUpdate { asked, worked };
            if events.send(looked).is_err() {
                return;
            }
            if on {
                wait = if worked { INTERVAL } else { RETRY };
            }
        }
        asked = false;
        match orders.recv_timeout(wait) {
            Ok(Order::Look) => asked = true,
            Ok(Order::Watch(watch)) => {
                on = watch;
                let forget = !on && told.take().is_some();
                if forget && events.send(PlatformEvent::Update(None)).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Where the page of the latest release leads.
fn latest() -> Result<String, String> {
    let output = curl::command()
        .args(["--show-error", "--head"])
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
    fn looks_when_asked_and_always_answers() {
        let (events, seen) = channel();
        let (orders, inbox) = channel();
        let (pages, answers) = channel::<Result<String, String>>();
        let thread = std::thread::spawn(move || {
            run(&events, &inbox, "1.5.0", || {
                answers.recv().unwrap_or(Err("closed".into()))
            });
        });
        let updates = Updates(orders);
        let next = || seen.recv_timeout(Duration::from_secs(5)).expect("an event");
        let looked = |asked, worked| PlatformEvent::LookedForUpdate { asked, worked };
        let ask = |page: Result<String, String>| {
            pages.send(page).expect("send");
            updates.look();
        };
        // It is switched off, and still answers whoever asks.
        ask(Ok(page("v1.5.0")));
        assert_eq!(next(), looked(true, true));
        ask(Err("no network".into()));
        assert_eq!(next(), looked(true, false));
        ask(Ok("https://hotel.example/login".into()));
        assert_eq!(next(), looked(true, false));
        ask(Ok(page("v1.6.0")));
        let PlatformEvent::Update(Some(found)) = next() else {
            panic!("the newer version");
        };
        assert_eq!(found.version, "1.6.0");
        assert_eq!(next(), looked(true, true));
        // The same version again is no news, but an answer.
        ask(Ok(page("v1.6.0")));
        assert_eq!(next(), looked(true, true));
        updates.watch(false);
        assert_eq!(next(), PlatformEvent::Update(None));
        pages.send(Ok(page("v1.5.0"))).expect("send");
        updates.watch(true);
        assert_eq!(next(), looked(false, true));
        drop(updates);
        thread.join().expect("ends with the app");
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
