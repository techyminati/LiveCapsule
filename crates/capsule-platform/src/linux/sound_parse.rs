// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Pure parsing of `pactl` and `pw-dump` output, so it is tested on any host.
//!
//! `pactl -f json` exists since 16.0, so every list also has a plain text parser.

use crate::battery;
use capsule_core::{AudioOutput, OutputKind, Volume};
use serde_json::Value;
use std::collections::HashMap;

/// Level meters record from the microphone without anyone listening.
const METERS: [&str; 2] = ["org.PulseAudio.pavucontrol", "org.gnome.VolumeControl"];

/// Profile names that PulseAudio and PipeWire append to ALSA descriptions.
const PROFILES: [&str; 8] = [
    " Analog Stereo",
    " Analog Mono",
    " Analog Surround 2.1",
    " Analog Surround 4.0",
    " Analog Surround 5.1",
    " Analog Surround 7.1",
    " Digital Stereo (IEC958)",
    " Digital Stereo",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// A sink.
    Output,
    /// A source.
    Source,
    /// The server, which names the default sink and source.
    Server,
    /// A recording stream.
    Capture,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sink {
    pub name: String,
    pub description: String,
    pub muted: bool,
    /// The loudest channel.
    pub percent: Option<u64>,
    pub props: HashMap<String, String>,
    pub port: String,
    pub port_description: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stream {
    pub source: Option<u64>,
    pub corked: bool,
    pub props: HashMap<String, String>,
}

/// A line of `pactl subscribe`, such as `Event 'change' on sink #47`.
pub fn change(line: &str) -> Option<Change> {
    let (_, target) = line.split_once("' on ")?;
    match target.split_whitespace().next()? {
        "sink" => Some(Change::Output),
        "source" => Some(Change::Source),
        "server" => Some(Change::Server),
        "source-output" => Some(Change::Capture),
        _ => None,
    }
}

/// The `Default Sink:` line of `pactl info`, for pactl without `get-default-sink`.
pub fn default_sink(info: &str) -> Option<&str> {
    info.lines()
        .find_map(|line| line.strip_prefix("Default Sink:"))
        .map(str::trim)
}

/// The `Default Source:` line of `pactl info`.
pub fn default_source(info: &str) -> Option<&str> {
    info.lines()
        .find_map(|line| line.strip_prefix("Default Source:"))
        .map(str::trim)
}

/// Whether the named source is muted, from `pactl list sources`. `None` when
/// there is no such source, or it only records what an output plays.
pub fn source_muted(list: &str, default: &str) -> Option<bool> {
    if default.ends_with(".monitor") {
        return None;
    }
    let source = blocks(list, "Source #")
        .into_iter()
        .find(|block| block.field("Name") == default)?;
    match source.field("Mute") {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn properties(value: &Value) -> HashMap<String, String> {
    value["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
        .collect()
}

/// A percentage such as `65%`.
fn percent(text: &str) -> Option<u64> {
    text.strip_suffix('%')?.parse().ok()
}

pub fn sinks_json(json: &str) -> Option<Vec<Sink>> {
    let list: Vec<Value> = serde_json::from_str(json).ok()?;
    let sinks = list.iter().map(|sink| {
        let port = text(sink, "active_port");
        let port_description = sink["ports"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["name"].as_str() == Some(&port))
            .map(|p| text(p, "description"))
            .unwrap_or_default();
        Sink {
            name: text(sink, "name"),
            description: text(sink, "description"),
            muted: sink["mute"].as_bool().unwrap_or(false),
            percent: sink["volume"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(_, channel)| percent(channel["value_percent"].as_str()?.trim()))
                .max(),
            props: properties(sink),
            port,
            port_description,
        }
    });
    Some(sinks.collect())
}

/// One entry of a plain `pactl list`.
#[derive(Default)]
struct Block<'a> {
    fields: HashMap<&'a str, &'a str>,
    props: HashMap<String, String>,
    /// Port names and their descriptions.
    ports: HashMap<&'a str, &'a str>,
}

impl Block<'_> {
    fn field(&self, key: &str) -> &str {
        self.fields.get(key).copied().unwrap_or_default()
    }
}

/// Splits at unindented headings. Fields have one tab, properties and ports two.
fn blocks<'a>(list: &'a str, heading: &str) -> Vec<Block<'a>> {
    let mut blocks: Vec<Block<'a>> = Vec::new();
    let mut inside = false;
    for line in list.lines() {
        if !line.starts_with(['\t', ' ']) {
            inside = line.starts_with(heading);
            if inside {
                blocks.push(Block::default());
            }
            continue;
        }
        let Some(block) = blocks.last_mut().filter(|_| inside) else {
            continue;
        };
        if let Some(nested) = line.strip_prefix("\t\t") {
            if let Some((key, value)) = nested.split_once(" = ") {
                let value = value
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .unwrap_or(value);
                block.props.insert(key.to_owned(), value.to_owned());
            } else if let Some((name, rest)) = nested.split_once(": ") {
                let description = rest.rsplit_once(" (").map_or(rest, |(d, _)| d);
                block.ports.insert(name, description);
            }
        } else if let Some(field) = line.strip_prefix('\t') {
            if let Some((key, value)) = field.split_once(':') {
                block.fields.insert(key, value.trim());
            }
        }
    }
    blocks
}

pub fn sinks_text(list: &str) -> Vec<Sink> {
    blocks(list, "Sink #")
        .into_iter()
        .map(|block| {
            let port = block.field("Active Port").to_owned();
            Sink {
                name: block.field("Name").to_owned(),
                description: block.field("Description").to_owned(),
                muted: block.field("Mute") == "yes",
                // Each channel reads `name: raw /  40% / -23.88 dB`.
                percent: block
                    .field("Volume")
                    .split_whitespace()
                    .filter_map(percent)
                    .max(),
                port_description: block
                    .ports
                    .get(port.as_str())
                    .map_or_else(String::new, |d| (*d).to_owned()),
                props: block.props,
                port,
            }
        })
        .collect()
}

pub fn streams_json(json: &str) -> Option<Vec<Stream>> {
    let list: Vec<Value> = serde_json::from_str(json).ok()?;
    let streams = list.iter().map(|stream| Stream {
        source: stream["source"].as_u64(),
        corked: stream["corked"].as_bool().unwrap_or(false),
        props: properties(stream),
    });
    Some(streams.collect())
}

pub fn streams_text(list: &str) -> Vec<Stream> {
    blocks(list, "Source Output #")
        .into_iter()
        .map(|block| Stream {
            source: block.field("Source").parse().ok(),
            corked: block.field("Corked") == "yes",
            props: block.props,
        })
        .collect()
}

/// Indices of the monitor sources in `pactl list short sources`.
pub fn monitors(short: &str) -> Vec<u64> {
    short
        .lines()
        .filter_map(|line| {
            let mut columns = line.split('\t');
            let index = columns.next()?.parse().ok()?;
            columns.next()?.ends_with(".monitor").then_some(index)
        })
        .collect()
}

pub fn microphone_in_use(streams: &[Stream], monitors: &[u64]) -> bool {
    streams.iter().any(|stream| {
        let is = |key: &str, value: &str| stream.props.get(key).is_some_and(|v| v == value);
        !stream.corked
            && !stream.source.is_some_and(|s| monitors.contains(&s))
            && !is("stream.capture.sink", "true")
            && !is("stream.monitor", "true")
            // Filters such as echo cancellation that idle until someone records them.
            && !is("node.passive", "true")
            && !METERS.iter().any(|id| is("application.id", id))
    })
}

impl Sink {
    /// A property under either spelling; PipeWire's own keys use hyphens.
    fn prop(&self, key: &str) -> &str {
        self.props
            .get(key)
            .or_else(|| self.props.get(&key.replace('_', "-")))
            .map_or("", String::as_str)
    }

    fn wireless(&self) -> bool {
        self.prop("device.bus") == "bluetooth"
            || self.prop("device.api").starts_with("bluez")
            || self.name.starts_with("bluez")
    }

    /// The Bluetooth address: a property, or part of the sink's name.
    fn address(&self) -> Option<String> {
        ["api.bluez5.address", "device.string"]
            .iter()
            .find_map(|key| battery::address(self.prop(key)))
            .or_else(|| battery::address(&self.name))
    }

    fn kind(&self) -> OutputKind {
        let port = self.port.to_lowercase();
        let form = self.prop("device.form_factor");
        if matches!(form, "headphone" | "headset" | "hands-free")
            || port.contains("headphone")
            || port.contains("headset")
        {
            return OutputKind::Headphones;
        }
        let onboard = matches!(self.prop("device.bus"), "pci" | "platform" | "isa")
            || self.name.starts_with("alsa_output.pci-")
            || self.name.starts_with("alsa_output.platform-")
            || form == "internal";
        let external = ["hdmi", "iec958", "lineout"]
            .iter()
            .any(|word| port.contains(word) || self.name.to_lowercase().contains(word));
        if onboard && !external && !self.wireless() {
            OutputKind::BuiltIn
        } else {
            OutputKind::Other
        }
    }

    fn label(&self, kind: OutputKind) -> String {
        // Built-in descriptions name the sound chip; the port says "Speakers".
        if kind == OutputKind::BuiltIn && !self.port_description.is_empty() {
            return self.port_description.clone();
        }
        let mut name = self.description.trim().to_owned();
        for profile in PROFILES {
            name = name.replace(profile, "");
        }
        if name.is_empty() {
            self.name.clone()
        } else {
            name
        }
    }
}

/// Volume and device of the default sink. Both are `None` when there is no real one.
pub fn output(sinks: &[Sink], default: &str) -> (Option<Volume>, Option<AudioOutput>) {
    // `auto_null` is the placeholder a server creates when it has no device.
    let Some(sink) = sinks
        .iter()
        .find(|s| s.name == default && s.name != "auto_null")
    else {
        return (None, None);
    };
    let volume = sink.percent.map(|percent| Volume {
        percent: percent.min(100) as u8,
        muted: sink.muted,
    });
    let kind = sink.kind();
    let device = AudioOutput {
        name: sink.label(kind),
        kind,
        wireless: sink.wireless(),
        battery: None,
    };
    (volume, Some(device))
}

/// What the default sink's battery is looked up by: its Bluetooth address, or
/// its name when it shows none.
pub fn battery_id(sinks: &[Sink], default: &str) -> Option<String> {
    let sink = sinks.iter().find(|s| s.name == default)?;
    sink.wireless()
        .then(|| sink.address().unwrap_or_else(|| sink.name.clone()))
}

/// Whether `pw-dump` shows a camera that is delivering frames to someone.
pub fn camera_streaming(dump: &str) -> bool {
    serde_json::from_str::<Vec<Value>>(dump).is_ok_and(|objects| {
        objects.iter().any(|object| {
            let info = &object["info"];
            info["props"]["media.class"] == "Video/Source" && info["state"] == "running"
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIPEWIRE_JSON: &str = r#"[
      {"index":47,"state":"RUNNING",
       "name":"alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__hw_sofhdadsp__sink",
       "description":"Tiger Lake-LP Smart Sound Technology Audio Controller Speaker",
       "mute":false,
       "volume":{"front-left":{"value":26214,"value_percent":"40%","db":"-23.88 dB"},
                 "front-right":{"value":42598,"value_percent":"65%","db":"-11.22 dB"}},
       "base_volume":{"value":65536,"value_percent":"100%","db":"0.00 dB"},
       "properties":{"device.api":"alsa","device.bus":"pci","device.form_factor":"internal"},
       "ports":[{"name":"[Out] Speaker","description":"Speaker","type":"Speaker"}],
       "active_port":"[Out] Speaker"},
      {"index":52,"name":"alsa_output.pci-0000_01_00.1.hdmi-stereo",
       "description":"HDA NVidia Digital Stereo (HDMI)","mute":true,
       "volume":{"front-left":{"value_percent":"100%"}},
       "properties":{"device.bus":"pci"},
       "ports":[{"name":"hdmi-output-0","description":"HDMI / DisplayPort"}],
       "active_port":"hdmi-output-0"},
      {"index":60,"name":"bluez_output.AA_BB_CC_DD_EE_FF.1","description":"WH-1000XM4",
       "mute":false,"volume":{"mono":{"value_percent":"130%"}},
       "properties":{"device.api":"bluez5","device.form-factor":"headset"},
       "ports":[{"name":"headset-output","description":"Headset"}],
       "active_port":"headset-output"}
    ]"#;

    const PULSE_TEXT: &str = "Sink #0
\tState: RUNNING
\tName: alsa_output.pci-0000_00_1f.3.analog-stereo
\tDescription: Built-in Audio Analog Stereo
\tDriver: module-alsa-card.c
\tMute: no
\tVolume: front-left: 26214 /  40% / -23.88 dB,   front-right: 29491 /  45% / -20.81 dB
\t        balance 0.11
\tBase Volume: 65536 / 100% / 0.00 dB
\tProperties:
\t\talsa.card = \"0\"
\t\tdevice.bus = \"pci\"
\t\tdevice.form_factor = \"internal\"
\tPorts:
\t\tanalog-output-speaker: Speakers (type: Speaker, priority: 10000, availability unknown)
\t\tanalog-output-headphones: Headphones (type: Headphones, priority: 9900, not available)
\tActive Port: analog-output-speaker
\tFormats:
\t\tpcm

Sink #3
\tName: bluez_sink.AA_BB_CC_DD_EE_FF.a2dp_sink
\tDescription: Jabra Elite 75t
\tMute: yes
\tVolume: mono: 32768 /  50% / -18.06 dB
\tProperties:
\t\tdevice.bus = \"bluetooth\"
\tPorts:
\t\theadset-output: Headset (priority: 0)
\tActive Port: headset-output
";

    fn read(sinks: &[Sink], name: &str) -> (Option<Volume>, AudioOutput) {
        let (volume, device) = output(sinks, name);
        (volume, device.expect("sink exists"))
    }

    fn volume(percent: u8, muted: bool) -> Option<Volume> {
        Some(Volume { percent, muted })
    }

    fn device(name: &str, kind: OutputKind, wireless: bool) -> AudioOutput {
        AudioOutput {
            name: name.into(),
            kind,
            wireless,
            battery: None,
        }
    }

    #[test]
    fn pipewire_json_sinks() {
        let sinks = sinks_json(PIPEWIRE_JSON).expect("valid");
        assert_eq!(
            read(&sinks, &sinks[0].name),
            (
                volume(65, false),
                device("Speaker", OutputKind::BuiltIn, false)
            )
        );
        assert_eq!(
            read(&sinks, &sinks[1].name),
            (
                volume(100, true),
                device("HDA NVidia (HDMI)", OutputKind::Other, false)
            )
        );
        assert_eq!(
            read(&sinks, "bluez_output.AA_BB_CC_DD_EE_FF.1"),
            (
                volume(100, false),
                device("WH-1000XM4", OutputKind::Headphones, true)
            )
        );
        assert_eq!(output(&sinks, "gone"), (None, None));
        assert_eq!(sinks_json("Sink #0\n"), None);
    }

    #[test]
    fn pulseaudio_text_sinks() {
        let mut sinks = sinks_text(PULSE_TEXT);
        assert_eq!(
            read(&sinks, "alsa_output.pci-0000_00_1f.3.analog-stereo"),
            (
                volume(45, false),
                device("Speakers", OutputKind::BuiltIn, false)
            )
        );
        assert_eq!(
            read(&sinks, "bluez_sink.AA_BB_CC_DD_EE_FF.a2dp_sink"),
            (
                volume(50, true),
                device("Jabra Elite 75t", OutputKind::Headphones, true)
            )
        );
        sinks[0].port = "analog-output-headphones".into();
        let (_, plugged) = read(&sinks, "alsa_output.pci-0000_00_1f.3.analog-stereo");
        assert_eq!(
            plugged,
            device("Built-in Audio", OutputKind::Headphones, false)
        );
    }

    #[test]
    fn usb_speakers_and_the_dummy_sink() {
        let mut sink = Sink {
            name: "alsa_output.usb-Generic_Speaker.analog-stereo".into(),
            description: "USB Speaker Analog Stereo".into(),
            ..Sink::default()
        };
        sink.props.insert("device.bus".into(), "usb".into());
        let (no_volume, usb) = read(std::slice::from_ref(&sink), &sink.name);
        assert_eq!(no_volume, None);
        assert_eq!(usb, device("USB Speaker", OutputKind::Other, false));
        sink.name = "auto_null".into();
        assert_eq!(output(&[sink], "auto_null"), (None, None));
    }

    #[test]
    fn bluetooth_sinks_are_identified_by_address() {
        let sinks = sinks_json(PIPEWIRE_JSON).expect("valid");
        assert_eq!(battery_id(&sinks, &sinks[0].name), None);
        assert_eq!(
            battery_id(&sinks, "bluez_output.AA_BB_CC_DD_EE_FF.1").as_deref(),
            Some("AA:BB:CC:DD:EE:FF")
        );
        let mut sink = Sink {
            name: "bluez_output.headset".into(),
            ..Sink::default()
        };
        let id = |sink: &Sink| battery_id(std::slice::from_ref(sink), &sink.name);
        assert_eq!(id(&sink).as_deref(), Some("bluez_output.headset"));
        sink.props
            .insert("api.bluez5.address".into(), "0a:1b:2c:3d:4e:5f".into());
        assert_eq!(id(&sink).as_deref(), Some("0A:1B:2C:3D:4E:5F"));
    }

    #[test]
    fn subscribe_lines_and_default_sink() {
        assert_eq!(change("Event 'change' on sink #47"), Some(Change::Output));
        assert_eq!(change("Event 'change' on server #0"), Some(Change::Server));
        assert_eq!(change("Event 'change' on source #55"), Some(Change::Source));
        assert_eq!(
            change("Event 'new' on source-output #120"),
            Some(Change::Capture)
        );
        assert_eq!(change("Event 'new' on sink-input #9"), None);
        assert_eq!(change("Event 'remove' on client #9"), None);
        assert_eq!(
            default_sink("Server Name: pulseaudio\nDefault Sink: alsa_output.x\n"),
            Some("alsa_output.x")
        );
    }

    #[test]
    fn mute_of_the_default_source() {
        let list = "Source #54
\tName: alsa_output.x.monitor
\tMute: no

Source #55
\tState: SUSPENDED
\tName: alsa_input.x
\tMute: yes
\tProperties:
\t\tdevice.class = \"sound\"

Source #56
\tName: usb
\tMute: no
";
        assert_eq!(source_muted(list, "alsa_input.x"), Some(true));
        assert_eq!(source_muted(list, "usb"), Some(false));
        assert_eq!(source_muted(list, "alsa_output.x.monitor"), None);
        assert_eq!(source_muted(list, "unplugged"), None);
        assert_eq!(
            default_source("Default Sink: a\nDefault Source: alsa_input.x\n"),
            Some("alsa_input.x")
        );
    }

    #[test]
    fn microphone_ignores_monitors_corked_streams_and_meters() {
        let monitors = monitors(
            "54\talsa_output.x.monitor\tPipeWire\ts32le 2ch 48000Hz\tIDLE\n\
             55\talsa_input.x\tPipeWire\ts32le 2ch 48000Hz\tRUNNING\n",
        );
        assert_eq!(monitors, [54]);

        let json = r#"[
          {"index":1,"source":54,"corked":false,"properties":{"application.name":"cava"}},
          {"index":2,"source":55,"corked":true,"properties":{}},
          {"index":3,"source":55,"corked":false,
           "properties":{"application.id":"org.PulseAudio.pavucontrol"}},
          {"index":4,"source":4294967295,"corked":false,
           "properties":{"stream.capture.sink":"true"}}
        ]"#;
        let idle = streams_json(json).expect("valid");
        assert!(!microphone_in_use(&idle, &monitors));

        let text = "Source Output #120
\tDriver: PipeWire
\tSource: 55
\tCorked: no
\tProperties:
\t\tapplication.name = \"Firefox\"
";
        let live = streams_text(text);
        assert_eq!(live[0].source, Some(55));
        assert_eq!(live[0].props["application.name"], "Firefox");
        assert!(microphone_in_use(&live, &monitors));
        assert!(!microphone_in_use(&streams_text(""), &monitors));
    }

    #[test]
    fn a_camera_counts_only_while_streaming() {
        let dump = |state: &str| {
            format!(
                r#"[{{"id":40,"type":"PipeWire:Interface:Node","info":{{"state":"{state}",
                  "props":{{"media.class":"Video/Source","device.api":"v4l2"}}}}}}]"#
            )
        };
        assert!(camera_streaming(&dump("running")));
        assert!(!camera_streaming(&dump("suspended")));
        assert!(!camera_streaming("not json"));
    }
}
