// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What the person chose, in `places.json`.

use serde::{Deserialize, Serialize};
use std::{
    fmt, fs,
    io::{self, Write},
    path::Path,
};

const FILE: &str = "places.json";
const PART: &str = "places.json.tmp";

/// The radii to offer, in meters. Positions come from Wi-Fi, so anything
/// tighter is often below their own accuracy.
pub const RADII: [u32; 4] = [50, 100, 250, 500];
pub const DEFAULT_RADIUS: u32 = 100;

/// A circle around where the computer was when it was added.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Location {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
    /// Meters.
    pub radius: u32,
}

/// Without the coordinates, so that they cannot end up in a log.
impl fmt::Debug for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Location({} m)", self.radius)
    }
}

/// The face unlock's choices that do not fit the app's main settings.
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    /// Trusted places are required.
    pub on: bool,
    /// Wi-Fi names, so that every access point of a mesh counts.
    pub networks: Vec<String>,
    pub locations: Vec<Location>,
    /// Say on the lock screen that places paused the face unlock.
    pub show_notice: bool,
    /// The id of the chosen camera.
    pub camera: Option<String>,
}

/// Without the network names.
impl fmt::Debug for Choices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Choices(on: {}, {} networks, {} locations)",
            self.on,
            self.networks.len(),
            self.locations.len()
        )
    }
}

/// The choices, and whether the file could not be read. Then places are on
/// with nothing trusted, rather than everything allowed.
pub(super) fn load(dir: &Path) -> (Choices, bool) {
    let read = match fs::read(dir.join(FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| ()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Choices::default()),
        Err(_) => Err(()),
    };
    match read {
        Ok(choices) => (choices, false),
        Err(()) => {
            log::warn!("cannot read the trusted places, so no place is trusted");
            let choices = Choices {
                on: true,
                ..Choices::default()
            };
            (choices, true)
        }
    }
}

/// Written whole beside the old file and then moved over it.
pub(super) fn save(dir: &Path, choices: &Choices) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(choices)?;
    fs::create_dir_all(dir)?;
    let part = dir.join(PART);
    // A leftover would keep its old permissions.
    match fs::remove_file(&part) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&part)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(part, dir.join(FILE))
}
