// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The enrolled faces: one file, sealed by the [`Vault`]. Next to it, when the
//! vault was last put to use, sealed too so that only its key can set it.

use crate::{
    vault::{Vault, VaultError},
    Embedding,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const FILE: &str = "faces.sealed";
const USED: &str = "used.sealed";
const VERSION: u32 = 1;

// Neither type is `Debug`: an embedding must not end up in a log.

#[derive(Clone, Serialize, Deserialize)]
pub struct Sample {
    pub embedding: Vec<f32>,
    /// Which pose of the enrollment this is.
    pub pose: String,
    pub quality: Option<f32>,
    pub at_ms: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Identity {
    pub id: u64,
    pub name: String,
    /// Switched off, a face stays enrolled and unlocks nothing.
    pub enabled: bool,
    /// The model that made the samples.
    pub model: String,
    pub samples: Vec<Sample>,
}

#[derive(Serialize, Deserialize)]
struct Contents {
    version: u32,
    identities: Vec<Identity>,
}

#[derive(Debug)]
pub enum StoreError {
    /// Not read yet, or not readable. Writing would lose what is there.
    NotLoaded,
    NameTaken,
    /// No such identity, or nothing to save.
    Invalid,
    Vault(VaultError),
    Io(io::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotLoaded => write!(f, "the enrolled faces could not be read"),
            Self::NameTaken => write!(f, "a face with this name is already enrolled"),
            Self::Invalid => write!(f, "there is no such face"),
            Self::Vault(e) => e.fmt(f),
            Self::Io(e) => write!(f, "the enrolled faces could not be saved: {e}"),
        }
    }
}

enum State {
    /// The vault was closed the last time anyone looked.
    NotLoaded,
    Loaded(Vec<Identity>),
    Unreadable,
}

pub struct Store {
    path: PathBuf,
    state: State,
}

impl Store {
    pub fn new(folder: &Path) -> Self {
        Self {
            path: folder.join(FILE),
            state: State::NotLoaded,
        }
    }

    /// Reads the file, unless that has been done. No file means no faces; a
    /// file that cannot be read means nothing at all, and is left alone.
    pub fn load(&mut self, vault: &dyn Vault) {
        if !matches!(self.state, State::NotLoaded) || !vault.is_open() {
            return;
        }
        let sealed = match fs::read(&self.path) {
            Ok(sealed) => sealed,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.state = State::Loaded(Vec::new());
                return;
            }
            Err(e) => {
                log::warn!("cannot read the enrolled faces: {e}");
                self.state = State::Unreadable;
                return;
            }
        };
        self.state = match vault.unseal(&sealed) {
            Ok(plain) => match serde_json::from_slice::<Contents>(plain.bytes()) {
                Ok(contents) if contents.version == VERSION => State::Loaded(contents.identities),
                _ => State::Unreadable,
            },
            Err(VaultError::Closed) => State::NotLoaded,
            Err(_) => State::Unreadable,
        };
    }

    /// Drops what was read, for when the vault closes.
    pub fn forget(&mut self) {
        self.state = State::NotLoaded;
    }

    pub fn is_unreadable(&self) -> bool {
        matches!(self.state, State::Unreadable)
    }

    pub fn is_loaded(&self) -> bool {
        matches!(self.state, State::Loaded(_))
    }

    /// Empty while nothing has been read.
    pub fn identities(&self) -> &[Identity] {
        match &self.state {
            State::Loaded(identities) => identities,
            _ => &[],
        }
    }

    /// Ignores case: "alex" and "Alex" are one person to whoever typed them.
    pub fn name_taken(&self, name: &str, except: Option<u64>) -> bool {
        let name = name.trim().to_lowercase();
        self.identities()
            .iter()
            .any(|i| Some(i.id) != except && i.name.to_lowercase() == name)
    }

    /// Saves a whole enrollment. With `replace`, that identity's samples are
    /// redone; should it be gone by now, saving a new one beats losing it.
    pub fn commit(
        &mut self,
        vault: &dyn Vault,
        replace: Option<u64>,
        name: &str,
        model: &str,
        samples: Vec<Sample>,
    ) -> Result<u64, StoreError> {
        let name = name.trim();
        if name.is_empty() || samples.is_empty() {
            return Err(StoreError::Invalid);
        }
        if self.name_taken(name, replace) {
            return Err(StoreError::NameTaken);
        }
        let mut id = 0;
        self.change(vault, |list| {
            match list.iter_mut().find(|i| Some(i.id) == replace) {
                Some(identity) => {
                    identity.name = name.into();
                    identity.model = model.into();
                    identity.samples = samples;
                    id = identity.id;
                }
                None => {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |d| d.as_millis() as u64);
                    id = list.iter().map(|i| i.id + 1).max().unwrap_or(0).max(now);
                    list.push(Identity {
                        id,
                        name: name.into(),
                        enabled: true,
                        model: model.into(),
                        samples,
                    });
                }
            }
            true
        })?;
        Ok(id)
    }

    pub fn set_enabled(&mut self, vault: &dyn Vault, id: u64, on: bool) -> Result<(), StoreError> {
        self.change(vault, |list| {
            let identity = list.iter_mut().find(|i| i.id == id);
            identity.map(|i| i.enabled = on).is_some()
        })
    }

    pub fn rename(&mut self, vault: &dyn Vault, id: u64, name: &str) -> Result<(), StoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(StoreError::Invalid);
        }
        if self.name_taken(name, Some(id)) {
            return Err(StoreError::NameTaken);
        }
        self.change(vault, |list| {
            let identity = list.iter_mut().find(|i| i.id == id);
            identity.map(|i| i.name = name.into()).is_some()
        })
    }

    pub fn delete(&mut self, vault: &dyn Vault, id: u64) -> Result<(), StoreError> {
        self.change(vault, |list| {
            let before = list.len();
            list.retain(|i| i.id != id);
            list.len() < before
        })
    }

    /// Removes the file, readable or not. The one way out of an unreadable one.
    pub fn delete_all(&mut self) -> Result<(), StoreError> {
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(StoreError::Io(e)),
            _ => {
                self.state = State::NotLoaded;
                Ok(())
            }
        }
    }

    pub fn has_used(&self) -> bool {
        self.used_path().is_file()
    }

    /// `None` when it was never kept, or cannot be read with this key.
    pub fn used(&self, vault: &dyn Vault) -> Option<SystemTime> {
        let plain = vault.unseal(&fs::read(self.used_path()).ok()?).ok()?;
        let seconds = u64::from_le_bytes(plain.bytes().try_into().ok()?);
        UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
    }

    pub fn set_used(&self, vault: &dyn Vault, at: SystemTime) -> Result<(), StoreError> {
        let seconds = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let sealed = vault
            .seal(&seconds.to_le_bytes())
            .map_err(StoreError::Vault)?;
        write_atomically(&self.used_path(), &sealed).map_err(StoreError::Io)
    }

    pub fn forget_used(&self) {
        match fs::remove_file(self.used_path()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                log::warn!("cannot delete when face unlock was last used: {e}");
            }
            _ => {}
        }
    }

    fn used_path(&self) -> PathBuf {
        self.path.with_file_name(USED)
    }

    /// Memory changes only once the file has.
    fn change(
        &mut self,
        vault: &dyn Vault,
        edit: impl FnOnce(&mut Vec<Identity>) -> bool,
    ) -> Result<(), StoreError> {
        let State::Loaded(identities) = &self.state else {
            return Err(StoreError::NotLoaded);
        };
        let mut contents = Contents {
            version: VERSION,
            identities: identities.clone(),
        };
        if !edit(&mut contents.identities) {
            return Err(StoreError::Invalid);
        }
        let plain =
            Zeroizing::new(serde_json::to_vec(&contents).map_err(|e| StoreError::Io(e.into()))?);
        let sealed = vault.seal(&plain).map_err(StoreError::Vault)?;
        write_atomically(&self.path, &sealed).map_err(StoreError::Io)?;
        self.state = State::Loaded(contents.identities);
        Ok(())
    }

    /// The enrolled face this is, if any. It has to be close both to the
    /// average of the samples and to one of them: averaging can blur poses that
    /// should not be blended. Only the closest average is considered.
    pub fn matching(&self, face: &Embedding, model: &str, threshold: f32) -> Option<&Identity> {
        let (identity, average) = self
            .identities()
            .iter()
            .filter(|i| i.enabled && i.model == model)
            .filter_map(|i| {
                let template = template(i.samples.iter().map(|s| s.embedding.as_slice()))?;
                Some((i, similarity(&face.0, &template)))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        let closest = identity
            .samples
            .iter()
            .map(|s| similarity(&face.0, &s.embedding))
            .fold(f32::MIN, f32::max);
        // Written so that a NaN never passes.
        (threshold > 0.0 && average >= threshold && closest >= threshold).then_some(identity)
    }
}

/// Cosine similarity; 0 for anything that cannot be compared.
pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b).map(|(a, b)| a * b).sum();
    let norm = length(a) * length(b);
    let cosine = dot / norm;
    if norm > 0.0 && cosine.is_finite() {
        cosine
    } else {
        0.0
    }
}

fn length(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

/// The average direction of several embeddings, each counting the same.
pub fn template<'a>(samples: impl Iterator<Item = &'a [f32]>) -> Option<Vec<f32>> {
    let mut sum: Vec<f32> = Vec::new();
    for sample in samples {
        if sum.is_empty() {
            sum = vec![0.0; sample.len()];
        }
        let norm = length(sample);
        if sample.len() == sum.len() && norm > 0.0 {
            sum.iter_mut().zip(sample).for_each(|(s, x)| *s += x / norm);
        }
    }
    let norm = length(&sum);
    (norm > 0.0).then(|| sum.into_iter().map(|x| x / norm).collect())
}

/// A crash leaves the old file or the new one, never half of either.
fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let part = path.with_extension("part");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file: File = options.open(&part)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&part, path)
}
