// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What the app and the sign-in provider agree on. Both compile this file, so
//! it must not use anything beyond the standard library and `zeroize`.
//!
//! The app sends one message over a pipe that the provider serves while the
//! lock screen is up, and gets one byte back.

use zeroize::Zeroizing;

/// The provider's class id.
pub const CLSID: u128 = 0xe236b83f_584d_4d1a_a9bf_24884a876579;
/// The same, as the registry writes it.
pub const CLSID_TEXT: &str = "{E236B83F-584D-4D1A-A9BF-24884A876579}";

/// Raise this when the installed DLL has to be replaced: the app then asks to
/// set the provider up again. An ordinary app update does not.
pub const PROVIDER_VERSION: u32 = 1;

/// The longest password, in bytes of UTF-8.
pub const MAX_PASSWORD: usize = 1024;

/// Magic, format version, and the length of what follows.
pub const HEADER: usize = 7;
const MAGIC: [u8; 4] = *b"LCFU";
const FORMAT: u8 = 1;

pub const REFUSED: u8 = 0;
pub const ACCEPTED: u8 = 1;

pub fn pipe_name(session: u32) -> String {
    format!(r"\\.\pipe\LiveCapsule.SignIn.{session}")
}

/// `None` for a password that cannot be sent.
pub fn encode(password: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    decode_password(password)?;
    let length = u16::try_from(password.len()).ok()?;
    // Sized once, so that no copy is left behind by growing.
    let mut message = Zeroizing::new(Vec::with_capacity(HEADER + password.len()));
    message.extend_from_slice(&MAGIC);
    message.push(FORMAT);
    message.extend_from_slice(&length.to_le_bytes());
    message.extend_from_slice(password);
    Some(message)
}

/// How many bytes follow this header, if it is one of ours.
pub fn body_len(header: &[u8; HEADER]) -> Option<usize> {
    if header[..4] != MAGIC || header[4] != FORMAT {
        return None;
    }
    let length = usize::from(u16::from_le_bytes([header[5], header[6]]));
    (1..=MAX_PASSWORD).contains(&length).then_some(length)
}

/// The body as the UTF-16 that Windows wants, without a terminator.
pub fn decode_password(body: &[u8]) -> Option<Zeroizing<Vec<u16>>> {
    if body.is_empty() || body.len() > MAX_PASSWORD || body.contains(&0) {
        return None;
    }
    let text = std::str::from_utf8(body).ok()?;
    let mut wide = Zeroizing::new(Vec::with_capacity(body.len()));
    wide.extend(text.encode_utf16());
    Some(wide)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(message: &[u8]) -> [u8; HEADER] {
        let mut header = [0; HEADER];
        header.copy_from_slice(&message[..HEADER]);
        header
    }

    #[test]
    fn a_password_comes_out_as_it_went_in() {
        let password = "pässwörd 🔑";
        let message = encode(password.as_bytes()).expect("encodes");
        assert_eq!(body_len(&header(&message)), Some(password.len()));
        let wide = decode_password(&message[HEADER..]).expect("decodes");
        assert_eq!(String::from_utf16_lossy(&wide), password);
    }

    #[test]
    fn what_cannot_be_a_password_is_not_sent() {
        assert!(encode(b"").is_none());
        assert!(encode(b"a\0b").is_none());
        assert!(encode(&[0xff, 0xfe]).is_none());
        assert!(encode(&[b'a'; MAX_PASSWORD + 1]).is_none());
        assert!(encode(&[b'a'; MAX_PASSWORD]).is_some());
    }

    #[test]
    fn strange_headers_are_turned_away() {
        let good = header(&encode(b"secret").expect("encodes"));
        for at in 0..5 {
            let mut bad = good;
            bad[at] ^= 1;
            assert_eq!(body_len(&bad), None);
        }
        let mut long = good;
        long[5..].copy_from_slice(&u16::MAX.to_le_bytes());
        assert_eq!(body_len(&long), None);
        long[5..].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(body_len(&long), None);
    }

    #[test]
    fn the_two_spellings_of_the_class_id_match() {
        let digits: String = CLSID_TEXT.chars().filter(char::is_ascii_hexdigit).collect();
        assert_eq!(u128::from_str_radix(&digits, 16), Ok(CLSID));
    }
}
