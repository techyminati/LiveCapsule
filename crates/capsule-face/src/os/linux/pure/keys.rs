// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Where the key comes from, and what it seals.

use aes_gcm::{
    aead::{Aead, Nonce},
    Aes256Gcm, KeyInit,
};
use zeroize::Zeroizing;

/// Our polkit action, which asks for the person's own password. It exists only
/// where a package installed the `.policy` file next to this backend.
pub const ACTION: &str = "org.cipheros.livecapsule.face-unlock";
/// Every system with logind has this one. It reads "Authentication is required
/// to lock or unlock active sessions", and asks for an administrator, which on a
/// desktop is normally the person.
pub const STOCK_ACTION: &str = "org.freedesktop.login1.lock-sessions";

pub const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;

/// What the keyring said when asked for the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyring {
    Found,
    Missing,
    /// No keyring service, or one that does not answer.
    Unavailable,
    /// The person would not unlock it.
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    UseKeyring,
    /// Make a key: in the keyring if it takes it, else in the file.
    Create,
    CreateFile,
    Refuse,
    /// The key is kept in a keyring that is not there right now. A new one
    /// would make everything sealed so far unreadable for good.
    Wait,
    /// The keyring is there and the key is gone.
    Lost,
}

/// For when there is no key file. `kept` says a key was put in the keyring.
pub fn plan(kept: bool, keyring: Keyring) -> Plan {
    match (keyring, kept) {
        (Keyring::Found, _) => Plan::UseKeyring,
        (Keyring::Refused, _) => Plan::Refuse,
        (Keyring::Missing, false) => Plan::Create,
        (Keyring::Missing, true) => Plan::Lost,
        (Keyring::Unavailable, false) => Plan::CreateFile,
        (Keyring::Unavailable, true) => Plan::Wait,
    }
}

/// The nonce, then the ciphertext and its tag.
pub fn seal(key: &[u8], bytes: &[u8]) -> Option<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let mut nonce = [0; NONCE_LEN];
    getrandom::fill(&mut nonce).ok()?;
    let sealed = cipher
        .encrypt(&Nonce::<Aes256Gcm>::from(nonce), bytes)
        .ok()?;
    Some([&nonce[..], &sealed].concat())
}

pub fn unseal(key: &[u8], sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let (nonce, rest) = sealed.split_first_chunk::<NONCE_LEN>()?;
    let nonce = Nonce::<Aes256Gcm>::from(*nonce);
    cipher.decrypt(&nonce, rest).ok().map(Zeroizing::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_policy_file_declares_the_action() {
        let policy =
            include_str!("../../../../../../packaging/linux/org.cipheros.livecapsule.policy");
        assert!(policy.contains(&format!("<action id=\"{ACTION}\">")));
        assert!(policy.contains("<allow_active>auth_self</allow_active>"));
    }

    #[test]
    fn opens_only_what_the_same_key_sealed() {
        let key = [3; KEY_LEN];
        let mut sealed = seal(&key, b"embedding").unwrap();
        assert_eq!(unseal(&key, &sealed).unwrap().as_slice(), b"embedding");
        assert!(unseal(&[4; KEY_LEN], &sealed).is_none());
        assert_ne!(sealed, seal(&key, b"embedding").unwrap());
        *sealed.last_mut().unwrap() ^= 1;
        assert!(unseal(&key, &sealed).is_none());
        assert!(unseal(&key, &sealed[..5]).is_none());
    }

    #[test]
    fn never_replaces_a_key_that_may_still_exist() {
        assert_eq!(plan(false, Keyring::Missing), Plan::Create);
        assert_eq!(plan(false, Keyring::Unavailable), Plan::CreateFile);
        assert_eq!(plan(true, Keyring::Unavailable), Plan::Wait);
        assert_eq!(plan(true, Keyring::Missing), Plan::Lost);
        assert_eq!(plan(true, Keyring::Refused), Plan::Refuse);
        assert_eq!(plan(false, Keyring::Found), Plan::UseKeyring);
    }
}
