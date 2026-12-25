// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Pure parsing for the Linux backends. No D-Bus types, so it is tested on any host.

use crate::battery;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use capsule_core::{NowPlaying, PowerState};
use percent_encoding::percent_decode_str;
use std::collections::HashMap;

pub const ART_LIMIT: usize = 8 * 1024 * 1024;
const NO_TRACK: &str = "/org/mpris/MediaPlayer2/TrackList/NoTrack";

/// A D-Bus value reduced to the shapes the backends care about.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Str(String),
    List(Vec<Val>),
    Dict(Props),
    Other,
}

pub type Props = HashMap<String, Val>;

impl Val {
    fn text(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Players disagree on integer types, so accept any non-negative number.
    pub fn unsigned(&self) -> Option<u64> {
        match *self {
            Val::Int(n) => u64::try_from(n).ok(),
            Val::UInt(n) => Some(n),
            Val::Float(f) if f.is_finite() && f >= 0.0 => Some(f as u64),
            _ => None,
        }
    }

    pub fn float(&self) -> Option<f64> {
        match *self {
            Val::Float(f) => Some(f),
            Val::Int(n) => Some(n as f64),
            Val::UInt(n) => Some(n as f64),
            _ => None,
        }
    }

    pub fn flag(&self) -> Option<bool> {
        match *self {
            Val::Bool(b) => Some(b),
            _ => None,
        }
    }

    /// A string, or a list of strings joined for display.
    fn joined(&self) -> String {
        match self {
            Val::Str(s) => s.clone(),
            Val::List(items) => items
                .iter()
                .filter_map(Val::text)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        }
    }
}

/// The parts of `org.mpris.MediaPlayer2.Player` that are shown or acted on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Player {
    pub playing: bool,
    pub stopped: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: String,
    /// The player's own track id, present only when it is a usable object path.
    pub track_path: Option<String>,
    pub length_us: Option<u64>,
    /// `None` when the player does not report a position.
    pub position_us: Option<u64>,
    pub rate: f64,
    pub can_next: bool,
    pub can_previous: bool,
    pub can_seek: bool,
}

impl Player {
    pub fn parse(props: &Props) -> Player {
        let status = props.get("PlaybackStatus").and_then(Val::text);
        let empty = Props::new();
        let meta = match props.get("Metadata") {
            Some(Val::Dict(meta)) => meta,
            _ => &empty,
        };
        let text = |key: &str| meta.get(key).map(Val::joined).unwrap_or_default();
        let flag = |key: &str| props.get(key).and_then(Val::flag).unwrap_or(false);
        Player {
            playing: status == Some("Playing"),
            stopped: !matches!(status, Some("Playing" | "Paused")),
            title: text("xesam:title"),
            artist: text("xesam:artist"),
            album: text("xesam:album"),
            art_url: text("mpris:artUrl"),
            track_path: meta
                .get("mpris:trackid")
                .and_then(Val::text)
                .filter(|p| p.starts_with('/') && p.len() > 1 && *p != NO_TRACK)
                .map(str::to_owned),
            // Live streams report 0 or a huge sentinel.
            length_us: meta
                .get("mpris:length")
                .and_then(Val::unsigned)
                .filter(|&n| n > 0 && n < 1_000_000_000_000_000),
            position_us: props.get("Position").and_then(Val::unsigned),
            rate: props
                .get("Rate")
                .and_then(Val::float)
                .filter(|r| r.is_finite() && *r > 0.0)
                .unwrap_or(1.0),
            can_next: flag("CanGoNext"),
            can_previous: flag("CanGoPrevious"),
            can_seek: flag("CanSeek"),
        }
    }

    pub fn has_session(&self) -> bool {
        self.playing || !self.title.is_empty()
    }

    /// Some players keep one `mpris:trackid` for every track, so the id also
    /// carries the names.
    pub fn track_id(&self) -> String {
        format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{}",
            self.track_path.as_deref().unwrap_or(""),
            self.title,
            self.artist,
            self.album
        )
    }

    pub fn snapshot(&self, source: &str, position_ms: u64, at_ms: u64) -> NowPlaying {
        NowPlaying {
            track_id: self.track_id(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            source: source.to_owned(),
            artwork: None,
            duration_ms: self.length_us.map(|us| us / 1000),
            position_ms,
            position_at_ms: at_ms,
            playing: self.playing,
            rate: self.rate,
            can_next: self.can_next,
            can_previous: self.can_previous,
            can_seek: self.can_seek && self.length_us.is_some(),
        }
    }
}

/// Picks the player to show. `players` holds `(name, playing, last_active)`.
/// A playing player wins; the current one is kept while nothing beats it.
pub fn select_active<'a>(
    players: &[(&'a str, bool, u64)],
    current: Option<&str>,
) -> Option<&'a str> {
    let held = players.iter().find(|p| Some(p.0) == current);
    if let Some(&(name, true, _)) = held {
        return Some(name);
    }
    let playing = players.iter().filter(|p| p.1).max_by_key(|p| p.2);
    playing
        .or(held)
        .or_else(|| players.iter().max_by_key(|p| p.2))
        .map(|p| p.0)
}

/// Where a piece of artwork has to be read from.
#[derive(Debug, PartialEq)]
pub enum ArtSource {
    File(Vec<u8>),
    Inline(Vec<u8>),
    Https(String),
}

pub fn art_source(url: &str) -> Option<ArtSource> {
    if let Some(rest) = url.strip_prefix("file://") {
        let path = rest.strip_prefix("localhost").unwrap_or(rest);
        return path
            .starts_with('/')
            .then(|| ArtSource::File(percent_decode_str(path).collect()));
    }
    if let Some(rest) = url.strip_prefix("data:") {
        let (kind, data) = rest.split_once(',')?;
        if data.len() > ART_LIMIT * 2 {
            return None;
        }
        let raw: Vec<u8> = percent_decode_str(data).collect();
        let bytes = if kind.ends_with(";base64") {
            let compact: Vec<u8> = raw
                .into_iter()
                .filter(|b| !b.is_ascii_whitespace())
                .collect();
            STANDARD.decode(compact).ok()?
        } else {
            raw
        };
        return (!bytes.is_empty() && bytes.len() <= ART_LIMIT).then_some(ArtSource::Inline(bytes));
    }
    // Spotify advertises a host that does not serve the image.
    if let Some(id) = url.strip_prefix("https://open.spotify.com/image/") {
        return Some(ArtSource::Https(format!("https://i.scdn.co/image/{id}")));
    }
    url.starts_with("https://")
        .then(|| ArtSource::Https(url.to_owned()))
}

/// One entry of `/sys/class/power_supply`.
#[derive(Debug, Default)]
pub struct Supply {
    pub kind: String,
    pub scope: String,
    pub status: String,
    pub capacity: Option<u8>,
    pub online: bool,
}

pub fn sysfs_power(supplies: &[Supply]) -> Option<PowerState> {
    // Scope "Device" marks the battery of a mouse or other peripheral.
    let batteries: Vec<&Supply> = supplies
        .iter()
        .filter(|s| s.kind == "Battery" && s.scope != "Device" && s.capacity.is_some())
        .collect();
    let total: u32 = batteries
        .iter()
        .filter_map(|s| s.capacity)
        .map(|c| u32::from(c.min(100)))
        .sum();
    let percent = total.checked_div(u32::try_from(batteries.len()).ok()?)?;
    let charging = batteries.iter().any(|s| s.status == "Charging");
    let mains: Vec<&Supply> = supplies
        .iter()
        .filter(|s| s.kind != "Battery" && s.scope != "Device")
        .collect();
    let plugged_in = if mains.is_empty() {
        !batteries.iter().any(|s| s.status == "Discharging")
    } else {
        charging || mains.iter().any(|s| s.online)
    };
    Some(PowerState {
        percent: u8::try_from(percent).ok()?,
        plugged_in,
        charging,
    })
}

/// State from UPower's DisplayDevice properties and the daemon's `OnBattery`.
pub fn upower_power(device: &Props, on_battery: bool) -> Option<PowerState> {
    const BATTERY: u64 = 2;
    const CHARGING: u64 = 1;
    let number = |key: &str| device.get(key).and_then(Val::unsigned);
    if device.get("IsPresent").and_then(Val::flag) != Some(true) || number("Type") != Some(BATTERY)
    {
        return None;
    }
    let percent = device.get("Percentage").and_then(Val::float)?;
    Some(PowerState {
        percent: percent.clamp(0.0, 100.0).round() as u8,
        plugged_in: !on_battery,
        charging: number("State") == Some(CHARGING),
    })
}

/// What a battery service says about one peripheral.
#[derive(Debug, Clone, PartialEq)]
pub struct Peripheral {
    pub address: Option<String>,
    pub name: String,
    pub percent: Option<u8>,
}

fn percentage(value: Option<&Val>) -> Option<u8> {
    let percent = value?.float()?.round();
    // Out of range values, and NaN, say nothing.
    (1.0..=100.0).contains(&percent).then_some(percent as u8)
}

fn string(props: &Props, key: &str) -> String {
    props
        .get(key)
        .and_then(Val::text)
        .unwrap_or_default()
        .to_owned()
}

/// A `org.freedesktop.UPower.Device`, unless it powers the computer itself.
pub fn upower_peripheral(device: &Props) -> Option<Peripheral> {
    // Line power, the system battery, and a UPS.
    let system = matches!(device.get("Type").and_then(Val::unsigned), Some(1..=3));
    let absent = device.get("IsPresent").and_then(Val::flag) == Some(false);
    (!system && !absent).then(|| Peripheral {
        // BlueZ devices have their address for a serial number.
        address: battery::address(&string(device, "Serial")),
        name: string(device, "Model"),
        percent: percentage(device.get("Percentage")),
    })
}

/// A BlueZ object, given as its interfaces, that has a battery.
pub fn bluez_peripheral(interfaces: &HashMap<String, Props>) -> Option<Peripheral> {
    let charge = interfaces.get("org.bluez.Battery1")?;
    let device = interfaces.get("org.bluez.Device1")?;
    // The alias is the name the user gave it, which the sound server shows.
    let alias = string(device, "Alias");
    Some(Peripheral {
        address: battery::address(&string(device, "Address")),
        name: if alias.is_empty() {
            string(device, "Name")
        } else {
            alias
        },
        percent: percentage(charge.get("Percentage")),
    })
}

/// The battery of a sink, from the first source that knows it. The address
/// decides; the name only matters when the sink or the entry has none.
pub fn peripheral_battery(
    sources: &[Vec<Peripheral>],
    address: Option<&str>,
    name: &str,
) -> Option<u8> {
    sources.iter().find_map(|source| {
        let by_address: Vec<&Peripheral> = source
            .iter()
            .filter(|p| address.is_some() && p.address.as_deref() == address)
            .collect();
        let matches = if by_address.is_empty() {
            let named: Vec<&Peripheral> = source
                .iter()
                .filter(|p| p.name == name && (address.is_none() || p.address.is_none()))
                .collect();
            // Two devices of the same name cannot be told apart.
            let one = named.windows(2).all(|p| p[0].address == p[1].address);
            if one {
                named
            } else {
                Vec::new()
            }
        } else {
            by_address
        };
        battery::lowest(matches.iter().map(|p| p.percent))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Val {
        Val::Str(s.into())
    }

    fn props(pairs: &[(&str, Val)]) -> Props {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn player(meta: &[(&str, Val)]) -> Player {
        Player::parse(&props(&[
            ("PlaybackStatus", text("Playing")),
            ("CanSeek", Val::Bool(true)),
            ("Metadata", Val::Dict(props(meta))),
        ]))
    }

    #[test]
    fn metadata_types_are_tolerated() {
        for length in [Val::Int(2_000_000), Val::UInt(2_000_000), Val::Float(2e6)] {
            assert_eq!(
                player(&[("mpris:length", length)]).length_us,
                Some(2_000_000)
            );
        }
        for bad in [Val::Int(-1), Val::Int(i64::MAX), text("9"), Val::Other] {
            assert_eq!(player(&[("mpris:length", bad)]).length_us, None);
        }
        let artists = Val::List(vec![text("A"), text("B")]);
        assert_eq!(player(&[("xesam:artist", artists)]).artist, "A, B");
        assert_eq!(player(&[("xesam:artist", text("A"))]).artist, "A");
        assert_eq!(player(&[("xesam:title", Val::Int(3))]).title, "");
    }

    #[test]
    fn track_id_follows_the_track_without_a_usable_path() {
        let one = player(&[("xesam:title", text("One"))]);
        let two = player(&[("xesam:title", text("Two"))]);
        assert_eq!(one.track_path, None);
        assert_ne!(one.track_id(), two.track_id());
        assert_eq!(
            player(&[("mpris:trackid", text(NO_TRACK))]).track_path,
            None
        );
        let same = [
            ("mpris:trackid", text("/fixed")),
            ("xesam:title", text("a")),
        ];
        assert_eq!(player(&same).track_path.as_deref(), Some("/fixed"));
        assert_ne!(player(&same).track_id(), player(&same[..1]).track_id());
    }

    #[test]
    fn active_player_prefers_playing_and_stays_put() {
        let list = [("a", false, 9), ("b", true, 1), ("c", true, 2)];
        assert_eq!(select_active(&list, None), Some("c"));
        assert_eq!(select_active(&list, Some("b")), Some("b"));
        assert_eq!(select_active(&list, Some("a")), Some("c"));
        let paused = [("a", false, 9), ("b", false, 1)];
        assert_eq!(select_active(&paused, Some("b")), Some("b"));
        assert_eq!(select_active(&paused, Some("gone")), Some("a"));
        assert_eq!(select_active(&[], Some("a")), None);
    }

    #[test]
    fn artwork_urls() {
        assert_eq!(
            art_source("file:///tmp/a%20b%E2%99%AA.png"),
            Some(ArtSource::File("/tmp/a b\u{266a}.png".into()))
        );
        assert_eq!(
            art_source("data:image/png;base64,aGk="),
            Some(ArtSource::Inline(b"hi".to_vec()))
        );
        assert_eq!(
            art_source("https://open.spotify.com/image/abc"),
            Some(ArtSource::Https("https://i.scdn.co/image/abc".into()))
        );
        for bad in ["http://x/a.png", "-o/etc/x", "file://host/a", "data:x", ""] {
            assert_eq!(art_source(bad), None, "{bad}");
        }
    }

    fn supply(kind: &str, status: &str, capacity: Option<u8>, online: bool) -> Supply {
        Supply {
            kind: kind.into(),
            status: status.into(),
            capacity,
            online,
            ..Supply::default()
        }
    }

    #[test]
    fn sysfs_battery() {
        let mut mouse = supply("Battery", "Discharging", Some(5), false);
        mouse.scope = "Device".into();
        assert_eq!(sysfs_power(&[mouse, supply("Mains", "", None, true)]), None);
        let state = sysfs_power(&[
            supply("Battery", "Not charging", Some(80), false),
            supply("Mains", "", None, true),
        ]);
        assert_eq!(
            state,
            Some(PowerState {
                percent: 80,
                plugged_in: true,
                charging: false
            })
        );
        let state = sysfs_power(&[supply("Battery", "Discharging", Some(40), false)]);
        assert_eq!(state.map(|s| s.plugged_in), Some(false));
    }

    #[test]
    fn upower_battery() {
        let mut device = props(&[
            ("IsPresent", Val::Bool(true)),
            ("Type", Val::UInt(2)),
            ("State", Val::UInt(1)),
            ("Percentage", Val::Float(56.6)),
        ]);
        assert_eq!(
            upower_power(&device, false),
            Some(PowerState {
                percent: 57,
                plugged_in: true,
                charging: true
            })
        );
        device.insert("IsPresent".into(), Val::Bool(false));
        assert_eq!(upower_power(&device, false), None);
    }

    fn upower(kind: u64, serial: &str, model: &str, percent: f64) -> Props {
        props(&[
            ("Type", Val::UInt(kind)),
            ("Serial", text(serial)),
            ("Model", text(model)),
            ("Percentage", Val::Float(percent)),
            ("IsPresent", Val::Bool(true)),
        ])
    }

    fn bluez(address: &str, alias: &str, percent: u64) -> HashMap<String, Props> {
        HashMap::from([
            (
                "org.bluez.Device1".to_string(),
                props(&[("Address", text(address)), ("Alias", text(alias))]),
            ),
            (
                "org.bluez.Battery1".to_string(),
                props(&[("Percentage", Val::UInt(percent))]),
            ),
        ])
    }

    const HEADSET: &str = "0A:1B:2C:3D:4E:01";
    const SPEAKER: &str = "0A:1B:2C:3D:4E:02";

    #[test]
    fn upower_lists_peripherals_but_not_the_computer() {
        for kind in [1, 2, 3] {
            assert_eq!(upower_peripheral(&upower(kind, "", "DELL", 50.0)), None);
        }
        assert_eq!(
            upower_peripheral(&upower(17, HEADSET, "WH-1000XM4", 69.6)),
            Some(Peripheral {
                address: Some(HEADSET.into()),
                name: "WH-1000XM4".into(),
                percent: Some(70),
            })
        );
        let unread = upower_peripheral(&upower(28, HEADSET, "Buds", 0.0));
        assert_eq!(unread.and_then(|p| p.percent), None);
        let mut gone = upower(17, HEADSET, "Buds", 50.0);
        gone.insert("IsPresent".into(), Val::Bool(false));
        assert_eq!(upower_peripheral(&gone), None);
    }

    #[test]
    fn bluez_counts_only_objects_with_a_battery() {
        let mut object = bluez(HEADSET, "My Buds", 55);
        assert_eq!(
            bluez_peripheral(&object),
            Some(Peripheral {
                address: Some(HEADSET.into()),
                name: "My Buds".into(),
                percent: Some(55),
            })
        );
        object.remove("org.bluez.Battery1");
        assert_eq!(bluez_peripheral(&object), None);
    }

    #[test]
    fn two_connected_devices_are_matched_apart() {
        let one = |props| upower_peripheral(&props).into_iter();
        let upower: Vec<Peripheral> = one(upower(17, HEADSET, "Cans", 80.0))
            .chain(one(upower(18, SPEAKER, "Box", 0.0)))
            .collect();
        let bluez: Vec<Peripheral> = [bluez(SPEAKER, "Box", 30), bluez(HEADSET, "Cans", 75)]
            .iter()
            .filter_map(bluez_peripheral)
            .collect();
        let sources = [upower, bluez];
        let read = |address, name| peripheral_battery(&sources, address, name);
        assert_eq!(read(Some(HEADSET), "renamed"), Some(80));
        // UPower has nothing for the speaker yet, so BlueZ answers.
        assert_eq!(read(Some(SPEAKER), "Box"), Some(30));
        assert_eq!(read(None, "Cans"), Some(80));
        // Another device of the same name is not this one.
        assert_eq!(read(Some("0A:1B:2C:3D:4E:09"), "Cans"), None);
        assert_eq!(read(None, "Nothing"), None);
    }

    #[test]
    fn same_names_without_an_address_are_ambiguous() {
        let twin = |address: &str| Peripheral {
            address: Some(address.into()),
            name: "Twin".into(),
            percent: Some(40),
        };
        let sources = [vec![twin(HEADSET), twin(SPEAKER)]];
        assert_eq!(peripheral_battery(&sources, None, "Twin"), None);
    }
}
