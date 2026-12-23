// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Pure translations from Windows' units and identifiers. No Windows types, so
//! the tests run on any host.

use capsule_core::PowerState;

/// WinRT times count 100 ns ticks.
const TICKS_PER_MS: i64 = 10_000;
/// Ticks between 1601-01-01 and the Unix epoch.
const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
/// 2000-01-01. Players that never set a timestamp report zero or thereabouts.
const OLDEST_PLAUSIBLE_MS: u64 = 946_684_800_000;

/// A session's timeline exactly as Windows reports it, in ticks.
#[derive(Debug, Clone, Copy, Default)]
pub struct Timeline {
    pub start: i64,
    pub end: i64,
    pub position: i64,
    /// Ticks since 1601 at which `position` was true.
    pub updated: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub duration_ms: Option<u64>,
    pub position_ms: u64,
    pub position_at_ms: u64,
}

fn ticks_to_ms(ticks: i64) -> u64 {
    u64::try_from(ticks / TICKS_PER_MS).unwrap_or(0)
}

/// `resumed_ms` is when playback was last seen to resume, or zero. Some players
/// leave the timestamp from before a pause in place, which would otherwise count
/// the whole pause as playback.
pub fn progress(timeline: Timeline, playing: bool, resumed_ms: u64, now_ms: u64) -> Progress {
    let duration_ms = Some(ticks_to_ms(timeline.end.saturating_sub(timeline.start)))
        .filter(|&duration| duration > 0);
    let position = ticks_to_ms(timeline.position.saturating_sub(timeline.start));
    let updated = ticks_to_ms(timeline.updated.saturating_sub(UNIX_EPOCH_TICKS));
    let position_at_ms = if !playing || updated < OLDEST_PLAUSIBLE_MS {
        now_ms
    } else {
        updated.max(resumed_ms).min(now_ms)
    };
    Progress {
        duration_ms,
        position_ms: duration_ms.map_or(position, |duration| position.min(duration)),
        position_at_ms,
    }
}

/// The absolute timeline position to ask for when seeking.
pub fn seek_ticks(start: i64, position_ms: u64) -> i64 {
    let offset = i64::try_from(position_ms)
        .unwrap_or(i64::MAX)
        .saturating_mul(TICKS_PER_MS);
    start.saturating_add(offset)
}

pub fn playback_rate(reported: Option<f64>) -> f64 {
    reported
        .filter(|rate| rate.is_finite() && *rate > 0.0)
        .unwrap_or(1.0)
}

pub fn track_id(app: &str, title: &str, artist: &str, album: &str) -> String {
    [app, title, artist, album].join("\u{1f}")
}

/// A name for the player behind a `SourceAppUserModelId`, which may be an
/// executable name, a path, a packaged app id, or an opaque hash.
pub fn source_name(app_id: &str) -> String {
    let lower = app_id.to_ascii_lowercase();
    // Browsers append profile and web-app suffixes to their ids.
    if lower.starts_with("chrome") {
        return "Chrome".into();
    }
    if lower.starts_with("msedge") {
        return "Edge".into();
    }

    let file = app_id.rsplit(['\\', '/']).next().unwrap_or_default();
    let file = match file
        .len()
        .checked_sub(4)
        .and_then(|at| file.split_at_checked(at))
    {
        Some((stem, extension)) if extension.eq_ignore_ascii_case(".exe") => stem,
        _ => file,
    };
    let package = file.split(['!', '_']).next().unwrap_or_default();
    let name = package
        .split('.')
        .rfind(|part| !part.is_empty())
        .unwrap_or_default();

    match name.to_ascii_lowercase().as_str() {
        "spotify" | "spotifymusic" => "Spotify",
        "microsoftedge" => "Edge",
        // Firefox registers a hash of its install path instead of a name.
        "firefox" | "308046b0af4a39cb" => "Firefox",
        "applemusic" | "applemusicwin" => "Apple Music",
        "vlc" | "vlc media player" => "VLC",
        "zunemusic" => "Media Player",
        _ if name.len() >= 16 && name.chars().all(|c| c.is_ascii_hexdigit()) => "",
        _ => name,
    }
    .into()
}

/// Interprets `SYSTEM_POWER_STATUS`. 255 means unknown in every field, and flag
/// bit 128 means there is no system battery.
pub fn power_state(ac_line: u8, battery_flag: u8, percent: u8) -> Option<PowerState> {
    if percent == u8::MAX || battery_flag & 128 != 0 {
        return None;
    }
    Some(PowerState {
        percent: percent.min(100),
        plugged_in: ac_line == 1,
        charging: battery_flag & 8 != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    fn ticks_since_1601(unix_ms: u64) -> i64 {
        UNIX_EPOCH_TICKS + unix_ms as i64 * TICKS_PER_MS
    }

    fn timeline() -> Timeline {
        Timeline {
            start: 50_000_000,
            end: 2_050_000_000,
            position: 350_000_000,
            updated: ticks_since_1601(NOW - 4_000),
        }
    }

    #[test]
    fn converts_ticks_relative_to_the_start_time() {
        assert_eq!(
            progress(timeline(), true, 0, NOW),
            Progress {
                duration_ms: Some(200_000),
                position_ms: 30_000,
                position_at_ms: NOW - 4_000,
            }
        );
    }

    #[test]
    fn paused_is_anchored_now_and_resuming_ignores_the_pause() {
        assert_eq!(progress(timeline(), false, 0, NOW).position_at_ms, NOW);
        let resumed = progress(timeline(), true, NOW - 100, NOW);
        assert_eq!(resumed.position_at_ms, NOW - 100);
    }

    #[test]
    fn missing_ancient_or_future_timestamps_become_now() {
        for updated in [0, 1, UNIX_EPOCH_TICKS, ticks_since_1601(NOW + 60_000)] {
            let t = Timeline {
                updated,
                ..timeline()
            };
            assert_eq!(progress(t, true, 0, NOW).position_at_ms, NOW);
        }
    }

    #[test]
    fn empty_range_has_no_duration_and_bad_values_clamp() {
        let live = Timeline {
            start: 100,
            end: 100,
            position: 0,
            updated: 0,
        };
        assert_eq!(progress(live, true, 0, NOW).duration_ms, None);
        assert_eq!(progress(live, true, 0, NOW).position_ms, 0);
        let overrun = Timeline {
            position: i64::MAX,
            ..timeline()
        };
        assert_eq!(progress(overrun, true, 0, NOW).position_ms, 200_000);
    }

    #[test]
    fn seeking_offsets_by_the_start_time_without_overflow() {
        assert_eq!(seek_ticks(50_000_000, 30_000), 350_000_000);
        assert_eq!(seek_ticks(1, u64::MAX), i64::MAX);
    }

    #[test]
    fn rate_falls_back_to_normal_speed() {
        assert_eq!(playback_rate(Some(1.5)), 1.5);
        for bad in [None, Some(0.0), Some(-1.0), Some(f64::NAN)] {
            assert_eq!(playback_rate(bad), 1.0);
        }
    }

    #[test]
    fn names_common_players() {
        for (id, name) in [
            ("Spotify.exe", "Spotify"),
            ("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Spotify"),
            ("Chrome", "Chrome"),
            ("Chrome._crx_abcdef", "Chrome"),
            ("MSEdge", "Edge"),
            (
                "Microsoft.MicrosoftEdge_8wekyb3d8bbwe!MicrosoftEdge",
                "Edge",
            ),
            ("308046B0AF4A39CB", "Firefox"),
            ("firefox.exe", "Firefox"),
            ("AppleInc.AppleMusicWin_nzyj5cx40ttqa!App", "Apple Music"),
            (r"{6D809377}\VideoLAN\VLC\vlc.exe", "VLC"),
            ("foobar2000.EXE", "foobar2000"),
            ("0123456789ABCDEF", ""),
            ("", ""),
            ("é.é", "é"),
        ] {
            assert_eq!(source_name(id), name, "{id}");
        }
    }

    #[test]
    fn track_ids_keep_fields_apart() {
        assert_ne!(track_id("a", "bc", "d", ""), track_id("a", "b", "cd", ""));
    }

    #[test]
    fn reads_power_flags() {
        assert_eq!(
            power_state(1, 8, 55),
            Some(PowerState {
                percent: 55,
                plugged_in: true,
                charging: true,
            })
        );
        assert_eq!(
            power_state(0, 0, 101),
            Some(PowerState {
                percent: 100,
                plugged_in: false,
                charging: false,
            })
        );
        assert_eq!(power_state(1, 128, 50), None);
        assert_eq!(power_state(0, 0, 255), None);
        assert_eq!(power_state(255, 255, 255), None);
    }
}
