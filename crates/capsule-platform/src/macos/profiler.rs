// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Headphone batteries in `system_profiler SPBluetoothDataType -json`. Pure, so
//! the tests run on any host.

use crate::battery::{address, lowest};
use serde_json::Value;

/// One connected device. The report keys each entry by the device's name.
fn devices(report: &Value) -> impl Iterator<Item = (&String, &Value)> {
    report["SPBluetoothDataType"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|controller| controller["device_connected"].as_array())
        .flatten()
        .filter_map(Value::as_object)
        .flatten()
}

/// The charge of one device. The case's own is not wanted.
fn charge(device: &Value) -> Option<u8> {
    let percent = |key: &str| {
        let text = device[key].as_str()?;
        text.trim().strip_suffix('%')?.trim_end().parse().ok()
    };
    lowest([
        percent("device_batteryLevelLeft"),
        percent("device_batteryLevelRight"),
    ])
    .or_else(|| lowest([percent("device_batteryLevelMain")]))
}

/// The battery of the CoreAudio output with this UID and name. A Bluetooth
/// output's UID holds its address; the name decides when it does not.
pub fn battery(json: &[u8], uid: &str, name: &str) -> Option<u8> {
    let report: Value = serde_json::from_slice(json).ok()?;
    let of = |device: &Value| address(device["device_address"].as_str()?);
    if let Some(wanted) = address(uid) {
        if let Some((_, device)) = devices(&report).find(|(_, d)| of(d).as_ref() == Some(&wanted)) {
            return charge(device);
        }
    }
    let mut named = devices(&report).filter(|(key, _)| *key == name);
    let (_, device) = named.next()?;
    // Two of the same name cannot be told apart.
    named.next().is_none().then(|| charge(device)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"{"SPBluetoothDataType":[{
      "controller_properties":{"controller_address":"00:00:00:00:00:00",
        "controller_state":"attrib_on"},
      "device_connected":[
        {"Sam’s Buds":{"device_address":"0A:1B:2C:3D:4E:01",
          "device_batteryLevelCase":"15%","device_batteryLevelLeft":"80%",
          "device_batteryLevelRight":"74%","device_minorType":"Headphones"}},
        {"One Bud":{"device_address":"0A:1B:2C:3D:4E:02",
          "device_batteryLevelCase":"90%","device_batteryLevelLeft":"0%",
          "device_batteryLevelRight":"55%"}},
        {"Over Ear":{"device_address":"0A:1B:2C:3D:4E:03",
          "device_batteryLevelMain":"40%"}},
        {"Quiet Speaker":{"device_address":"0A:1B:2C:3D:4E:04",
          "device_minorType":"Speaker"}},
        {"Twin":{"device_address":"0A:1B:2C:3D:4E:05","device_batteryLevelMain":"30%"}},
        {"Twin":{"device_address":"0A:1B:2C:3D:4E:06","device_batteryLevelMain":"60%"}}
      ],
      "device_not_connected":[
        {"Away":{"device_address":"0A:1B:2C:3D:4E:07","device_batteryLevelMain":"99%"}}
      ]}]}"#;

    fn read(uid: &str, name: &str) -> Option<u8> {
        battery(REPORT.as_bytes(), uid, name)
    }

    #[test]
    fn matches_by_the_address_in_the_uid() {
        assert_eq!(read("0A-1B-2C-3D-4E-01:output", "renamed"), Some(74));
        assert_eq!(read("0a-1b-2c-3d-4e-06:output", "Twin"), Some(60));
        // The address wins even when that device reports nothing.
        assert_eq!(read("0A-1B-2C-3D-4E-04:output", "Over Ear"), None);
    }

    #[test]
    fn falls_back_to_an_unambiguous_name() {
        assert_eq!(read("opaque", "Over Ear"), Some(40));
        assert_eq!(read("opaque", "Sam’s Buds"), Some(74));
        assert_eq!(read("opaque", "Twin"), None);
        assert_eq!(read("opaque", "Away"), None);
    }

    #[test]
    fn an_earbud_in_its_case_and_the_case_do_not_count() {
        assert_eq!(read("", "One Bud"), Some(55));
    }

    #[test]
    fn survives_reports_without_devices() {
        for json in ["", "{}", r#"{"SPBluetoothDataType":[{}]}"#] {
            assert_eq!(battery(json.as_bytes(), "x", "Over Ear"), None);
        }
    }
}
