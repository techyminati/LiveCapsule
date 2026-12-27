// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The format of everything kept: a magic number, a fresh nonce, and the
//! AES-256-GCM ciphertext. What it is for is authenticated with it, so that
//! one kind of data cannot be passed off as another.

use aes_gcm::aead::{Aead, Nonce, Payload};
use aes_gcm::{Aes256Gcm, KeyInit};

pub const DATA: &[u8] = b"data";
pub const PASSWORD: &[u8] = b"password";

const MAGIC: &[u8; 4] = b"LCF1";
pub const NONCE: usize = 12;
pub const KEY: usize = 32;

pub fn seal(key: &[u8], purpose: &[u8], plain: &[u8], nonce: [u8; NONCE]) -> Option<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let payload = Payload {
        msg: plain,
        aad: purpose,
    };
    let sealed = cipher
        .encrypt(&Nonce::<Aes256Gcm>::from(nonce), payload)
        .ok()?;
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE + sealed.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Some(out)
}

/// `None` for another key, another purpose, or changed bytes.
pub fn unseal(key: &[u8], purpose: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let rest = sealed.strip_prefix(MAGIC)?;
    let (nonce, msg) = rest.split_first_chunk::<NONCE>()?;
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let payload = Payload { msg, aad: purpose };
    cipher
        .decrypt(&Nonce::<Aes256Gcm>::from(*nonce), payload)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_sealed_comes_back_only_whole_and_for_the_same_use() {
        let key = [7; KEY];
        let sealed = seal(&key, DATA, b"a face", [1; NONCE]).unwrap();
        assert_eq!(unseal(&key, DATA, &sealed).unwrap(), b"a face");
        assert_eq!(&sealed[..4], MAGIC);
        assert_eq!(sealed.len(), 4 + NONCE + 6 + 16);
        assert!(!sealed.windows(6).any(|w| w == b"a face"));
        assert!(unseal(&[8; KEY], DATA, &sealed).is_none());
        assert!(unseal(&key, PASSWORD, &sealed).is_none());
        for i in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[i] ^= 1;
            assert!(unseal(&key, DATA, &changed).is_none(), "byte {i}");
            assert!(unseal(&key, DATA, &sealed[..i]).is_none(), "cut at {i}");
        }
    }

    #[test]
    fn a_short_key_is_refused() {
        assert!(seal(&[1; 16], DATA, b"x", [0; NONCE]).is_none());
    }
}
