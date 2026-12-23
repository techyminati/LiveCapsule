// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use crate::{Report, Request, Session};
use std::io::{BufRead, Write};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

const POLL: Duration = Duration::from_millis(500);

/// Entry point for the perl host, installed as an XS function. It ignores
/// perl's arguments and returns when the app closes its end of either pipe.
#[no_mangle]
pub extern "C" fn capsule_mediaremote_main() {
    // Unwinding into perl would be undefined behavior.
    let _ = std::panic::catch_unwind(serve);
}

fn serve() {
    let Some(session) = Session::open() else {
        return;
    };
    let (sender, requests) = channel::<Request>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { return };
            if let Ok(request) = serde_json::from_str(&line) {
                if sender.send(request).is_err() {
                    return;
                }
            }
        }
    });

    let mut output = std::io::stdout().lock();
    let mut last: Option<Option<Report>> = None;
    let mut artwork: Option<String> = None;
    loop {
        let report = session.read(artwork.as_deref());
        if let Some(report) = &report {
            artwork.clone_from(&report.artwork_key);
        }
        // The bytes are sent once, so compare without them.
        let summary = report.clone().map(|r| Report { artwork: None, ..r });
        if last.as_ref() != Some(&summary) {
            let Ok(line) = serde_json::to_string(&report) else {
                return;
            };
            if writeln!(output, "{line}")
                .and_then(|()| output.flush())
                .is_err()
            {
                return;
            }
            last = Some(summary);
        }
        match requests.recv_timeout(POLL) {
            Ok(request) => {
                session.send(request);
                // Players need a moment before they report the new state.
                std::thread::sleep(Duration::from_millis(60));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}
