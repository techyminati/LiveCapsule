// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Keeps the password and the embeddings. The person proves who they are to set
//! it up, and again after long without an unlock. In between, a start of the
//! app opens it without asking.

use crate::os;
use std::{fmt, sync::Arc};
use zeroize::Zeroizing;

/// Wiped from memory when dropped. Has no `Debug`, so it cannot be logged.
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    /// Call [`Vault::open`] first.
    Closed,
    /// The person said no, or could not prove who they are.
    Refused,
    /// What is kept was sealed on another computer, or is damaged.
    Unreadable,
    Other(String),
}

/// In words for a person.
impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "it was not confirmed that it's you",
            Self::Refused => "the system could not confirm that it's you",
            Self::Unreadable => {
                "what was saved is damaged, or belongs to another computer. \
                 Reset the face unlock to start again"
            }
            Self::Other(why) => why,
        })
    }
}

pub trait Vault: Send + Sync {
    fn is_open(&self) -> bool;
    /// Asks for a fingerprint, face, PIN, or password with the system's own
    /// dialog, unless open already. `reason` completes "LiveCapsule wants to".
    /// Blocks.
    fn open(&self, reason: &str) -> Result<(), VaultError>;
    /// Opens without asking who is there. Only for a person who proved it
    /// lately, which is the caller's to check.
    fn reopen(&self) -> Result<(), VaultError>;
    /// Forgets the key.
    fn close(&self);
    fn seal(&self, bytes: &[u8]) -> Result<Vec<u8>, VaultError>;
    fn unseal(&self, sealed: &[u8]) -> Result<Secret, VaultError>;
    /// Asks for the person's login password with a dialog of the system's kind.
    /// `None` when they cancel. Blocks.
    fn ask_for_password(&self) -> Option<Secret>;
    fn has_password(&self) -> bool;
    fn save_password(&self, password: &Secret) -> Result<(), VaultError>;
    fn password(&self) -> Result<Secret, VaultError>;
    /// Deletes the key and the password.
    fn clear(&self) -> Result<(), VaultError>;
}

pub fn system() -> Arc<dyn Vault> {
    os::vault::system()
}
