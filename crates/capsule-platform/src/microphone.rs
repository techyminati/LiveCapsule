// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Mutes the current microphone for every app at once.

use crate::{os, Switch};
use capsule_core::PlatformEvent;
use std::sync::mpsc::Sender;

/// Reports with [`PlatformEvent::Microphone`]. Setting the switch to true mutes
/// the microphone and false unmutes it; until then nothing is changed.
pub fn spawn(events: Sender<PlatformEvent>) -> Switch {
    let (switch, requests) = Switch::new();
    os::microphone::spawn(events, requests);
    switch
}

/// Sends the state when it is first known, then only when it differs.
pub(crate) struct Report {
    events: Sender<PlatformEvent>,
    sent: Option<Option<bool>>,
}

impl Report {
    pub(crate) fn new(events: Sender<PlatformEvent>) -> Self {
        Self { events, sent: None }
    }

    /// False when nobody listens any more.
    pub(crate) fn send(&mut self, muted: Option<bool>) -> bool {
        if self.sent == Some(muted) {
            return true;
        }
        self.sent = Some(muted);
        self.events.send(PlatformEvent::Microphone(muted)).is_ok()
    }
}

/// Windows has a default microphone for calls and one for everything else.
/// Muted only when every one that could be read is.
#[cfg(any(windows, test))]
pub(crate) fn all_muted(endpoints: impl IntoIterator<Item = bool>) -> Option<bool> {
    endpoints
        .into_iter()
        .fold(None, |all, muted| Some(all.unwrap_or(true) && muted))
}

/// An input volume per channel element, for devices without a mute of their own.
#[cfg(any(target_os = "macos", test))]
pub(crate) type Levels = Vec<(u32, f32)>;

/// What an unmute restores when the earlier volume was never seen.
#[cfg(any(target_os = "macos", test))]
const UNSEEN: f32 = 0.75;

/// Whether such a device counts as muted: every channel is at zero.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn silent(levels: &[(u32, f32)]) -> bool {
    !levels.is_empty() && levels.iter().all(|&(_, level)| level <= 0.0)
}

/// The volumes to write to mute or unmute such a device. `earlier` is what it
/// had when it was last heard.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn volume_writes(mute: bool, now: &[(u32, f32)], earlier: &[(u32, f32)]) -> Levels {
    if mute {
        return now.iter().map(|&(element, _)| (element, 0.0)).collect();
    }
    // Unmuting a microphone that is not muted must not move its volume.
    if !silent(now) {
        return Levels::new();
    }
    now.iter()
        .filter_map(|&(element, _)| {
            if earlier.is_empty() {
                return Some((element, UNSEEN));
            }
            // A channel that was silent before stays silent.
            earlier.iter().find(|&&(seen, _)| seen == element).copied()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn reports_the_first_state_then_only_changes() {
        let (events, received) = channel();
        let mut report = Report::new(events);
        for muted in [None, None, Some(false), Some(false), Some(true), None] {
            assert!(report.send(muted));
        }
        let sent: Vec<_> = received.try_iter().collect();
        assert!(matches!(
            sent[..],
            [
                PlatformEvent::Microphone(None),
                PlatformEvent::Microphone(Some(false)),
                PlatformEvent::Microphone(Some(true)),
                PlatformEvent::Microphone(None),
            ]
        ));
    }

    #[test]
    fn muted_only_when_every_microphone_is() {
        assert_eq!(all_muted([]), None);
        assert_eq!(all_muted([true]), Some(true));
        assert_eq!(all_muted([true, true]), Some(true));
        assert_eq!(all_muted([true, false]), Some(false));
        assert_eq!(all_muted([false, true]), Some(false));
    }

    #[test]
    fn a_volume_of_zero_on_every_channel_is_muted() {
        assert!(silent(&[(0, 0.0)]));
        assert!(silent(&[(1, 0.0), (2, 0.0)]));
        assert!(!silent(&[(1, 0.0), (2, 0.1)]));
        assert!(!silent(&[]));
    }

    #[test]
    fn muting_zeroes_and_unmuting_restores() {
        let heard = [(1, 0.4), (2, 0.0)];
        assert_eq!(volume_writes(true, &heard, &heard), [(1, 0.0), (2, 0.0)]);
        let muted = [(1, 0.0), (2, 0.0)];
        assert_eq!(volume_writes(false, &muted, &heard), heard);
        assert_eq!(volume_writes(false, &muted, &[]), [(1, 0.75), (2, 0.75)]);
    }

    #[test]
    fn unmuting_an_audible_microphone_changes_nothing() {
        assert!(volume_writes(false, &[(0, 0.2)], &[(0, 0.9)]).is_empty());
    }
}
