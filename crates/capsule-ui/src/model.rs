// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What the island should be showing, with every timer. No drawing here.

use capsule_core::{MediaCommand, NowPlaying, PowerState};
use std::time::{Duration, Instant};

pub const ALERT: Duration = Duration::from_millis(2600);
pub const NOT_PLAYING: Duration = Duration::from_millis(1600);
pub const LEAVE: Duration = Duration::from_millis(450);
/// Players often drop their session for a moment between tracks.
pub const TRACK_GAP: Duration = Duration::from_millis(700);
const LOW: [u8; 2] = [20, 10];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    Charging(u8),
    LowBattery(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presentation {
    Idle,
    Compact,
    Expanded,
    Alert(Alert),
    NotPlaying,
}

#[derive(Default)]
pub struct Model {
    /// The last session seen. Kept after it ends so it can fade out.
    pub media: Option<NowPlaying>,
    live: bool,
    gap_until: Option<Instant>,
    expanded: bool,
    alert: Option<(Alert, Instant)>,
    not_playing_until: Option<Instant>,
    leave_at: Option<Instant>,
    power: Option<PowerState>,
    low_fired: [bool; 2],
    pub scrub: Option<u64>,
}

impl Model {
    pub fn presentation(&self) -> Presentation {
        if self.expanded {
            Presentation::Expanded
        } else if let Some((alert, _)) = self.alert {
            Presentation::Alert(alert)
        } else if self.live {
            Presentation::Compact
        } else if self.not_playing_until.is_some() {
            Presentation::NotPlaying
        } else {
            Presentation::Idle
        }
    }

    pub fn playing(&self) -> bool {
        self.live && self.gap_until.is_none() && self.media.as_ref().is_some_and(|m| m.playing)
    }

    pub fn tick(&mut self, now: Instant) {
        if self.gap_until.is_some_and(|t| now >= t) {
            self.gap_until = None;
            self.live = false;
            self.expanded = false;
            self.leave_at = None;
            self.scrub = None;
        }
        if self.alert.is_some_and(|(_, t)| now >= t) {
            self.alert = None;
        }
        if self.not_playing_until.is_some_and(|t| now >= t) {
            self.not_playing_until = None;
        }
        if self.scrub.is_none() && self.leave_at.is_some_and(|t| now >= t) {
            self.leave_at = None;
            self.expanded = false;
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        [
            self.gap_until,
            self.alert.map(|(_, t)| t),
            self.not_playing_until,
            self.leave_at.filter(|_| self.scrub.is_none()),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub fn set_media(&mut self, media: Option<NowPlaying>, now: Instant) {
        match media {
            Some(next) => {
                if self
                    .media
                    .as_ref()
                    .is_some_and(|m| m.track_id != next.track_id)
                {
                    self.scrub = None;
                }
                self.media = Some(next);
                self.live = true;
                self.gap_until = None;
                self.not_playing_until = None;
            }
            None if self.live && self.gap_until.is_none() => {
                self.gap_until = Some(now + TRACK_GAP);
            }
            None => {}
        }
    }

    pub fn set_power(&mut self, power: Option<PowerState>, now: Instant) {
        let previous = std::mem::replace(&mut self.power, power);
        let Some(power) = power else { return };
        for (fired, level) in self.low_fired.iter_mut().zip(LOW) {
            if power.percent > level {
                *fired = false;
            }
        }
        if power.plugged_in {
            if previous.is_some_and(|p| !p.plugged_in) {
                self.alert = Some((Alert::Charging(power.percent), now + ALERT));
            } else if matches!(self.alert, Some((Alert::LowBattery(_), _))) {
                self.alert = None;
            }
            return;
        }
        if matches!(self.alert, Some((Alert::Charging(_), _))) {
            self.alert = None;
        }
        let mut crossed = false;
        for (fired, level) in self.low_fired.iter_mut().zip(LOW) {
            if power.percent <= level && !*fired {
                *fired = true;
                crossed = true;
            }
        }
        if crossed {
            self.alert = Some((Alert::LowBattery(power.percent), now + ALERT));
        }
    }

    /// A click on the pill itself.
    pub fn click_pill(&mut self, now: Instant) {
        if self.live {
            self.expanded = true;
            self.alert = None;
        } else if self.alert.is_none() {
            self.not_playing_until = Some(now + NOT_PLAYING);
        }
    }

    pub fn pointer_inside(&mut self, inside: bool, now: Instant) {
        if inside || !self.expanded {
            self.leave_at = None;
        } else if self.leave_at.is_none() {
            self.leave_at = Some(now + LEAVE);
        }
    }

    /// Flips play state at once; the next media event has the final word.
    pub fn toggle(&mut self, now_ms: u64) -> Option<MediaCommand> {
        let media = self.media.as_mut()?;
        media.position_ms = media.position_at(now_ms);
        media.position_at_ms = now_ms;
        media.playing = !media.playing;
        Some(MediaCommand::Toggle)
    }

    pub fn finish_scrub(&mut self, now_ms: u64) -> Option<MediaCommand> {
        let position_ms = self.scrub.take()?;
        let media = self.media.as_mut()?;
        media.position_ms = position_ms;
        media.position_at_ms = now_ms;
        Some(MediaCommand::Seek { position_ms })
    }

    pub fn position(&self, now_ms: u64) -> u64 {
        self.scrub
            .or_else(|| self.media.as_ref().map(|m| m.position_at(now_ms)))
            .unwrap_or(0)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn track(id: &str) -> NowPlaying {
        NowPlaying {
            track_id: id.into(),
            title: "Going to Babble On".into(),
            artist: "The Strokes".into(),
            album: String::new(),
            source: "Music".into(),
            artwork: None,
            duration_ms: Some(246_000),
            position_ms: 155_000,
            position_at_ms: 1_000,
            playing: true,
            rate: 1.0,
            can_next: true,
            can_previous: true,
            can_seek: true,
        }
    }

    fn power(percent: u8, plugged_in: bool) -> Option<PowerState> {
        Some(PowerState {
            percent,
            plugged_in,
            charging: plugged_in,
        })
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn charging_needs_a_real_plug_in() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_power(power(50, true), now);
        assert_eq!(model.presentation(), Presentation::Idle);
        model.set_power(power(50, false), now);
        model.set_power(power(50, true), now);
        assert_eq!(
            model.presentation(),
            Presentation::Alert(Alert::Charging(50))
        );
        model.tick(now + ALERT);
        assert_eq!(model.presentation(), Presentation::Idle);
    }

    #[test]
    fn low_battery_fires_once_per_threshold() {
        let now = Instant::now();
        let mut model = Model::default();
        let mut shown = Vec::new();
        for percent in [25, 20, 19, 11, 10, 9] {
            model.set_power(power(percent, false), now);
            if let Presentation::Alert(Alert::LowBattery(p)) = model.presentation() {
                shown.push(p);
            }
            model.tick(now + ALERT);
        }
        assert_eq!(shown, [20, 10]);
    }

    #[test]
    fn short_gap_does_not_flash_idle_and_long_gap_collapses() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_media(Some(track("a")), now);
        model.click_pill(now);
        model.set_media(None, now);
        model.tick(now + ms(500));
        assert_eq!(model.presentation(), Presentation::Expanded);
        model.set_media(Some(track("b")), now + ms(500));
        model.tick(now + ms(900));
        assert_eq!(model.presentation(), Presentation::Expanded);
        model.set_media(None, now + ms(900));
        model.tick(now + ms(900) + TRACK_GAP);
        assert_eq!(model.presentation(), Presentation::Idle);
    }

    #[test]
    fn leaving_collapses_unless_scrubbing_or_returning() {
        let now = Instant::now();
        let mut model = Model::default();
        model.set_media(Some(track("a")), now);
        model.click_pill(now);
        model.pointer_inside(false, now);
        model.pointer_inside(true, now + ms(100));
        model.tick(now + ms(1000));
        assert_eq!(model.presentation(), Presentation::Expanded);
        model.scrub = Some(5_000);
        model.pointer_inside(false, now);
        model.tick(now + ms(1000));
        assert_eq!(model.presentation(), Presentation::Expanded);
        assert_eq!(
            model.finish_scrub(9_000),
            Some(MediaCommand::Seek { position_ms: 5_000 })
        );
        assert_eq!(model.position(9_000), 5_000);
        model.tick(now + ms(1000));
        assert_eq!(model.presentation(), Presentation::Compact);
    }

    #[test]
    fn nothing_playing_shows_a_note_then_returns() {
        let now = Instant::now();
        let mut model = Model::default();
        model.click_pill(now);
        assert_eq!(model.presentation(), Presentation::NotPlaying);
        model.tick(now + NOT_PLAYING);
        assert_eq!(model.presentation(), Presentation::Idle);
    }
}
