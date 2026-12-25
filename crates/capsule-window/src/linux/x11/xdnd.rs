// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The fields of the XDND client messages, and the choices of a drag source.
//! Windows and atoms are plain numbers here.

/// The version this window speaks, and the oldest it deals with.
pub const VERSION: u32 = 5;
const OLDEST: u32 = 3;

/// The version to speak with a window whose `XdndAware` says `aware`.
pub fn negotiate(aware: u32) -> Option<u32> {
    (aware >= OLDEST).then_some(aware.min(VERSION))
}

/// Where the messages for `window` go. A proxy counts only when its own
/// `XdndProxy` names itself, which a stale property does not.
pub fn recipient(window: u32, proxy: Option<u32>, proxy_of_proxy: Option<u32>) -> u32 {
    match proxy {
        Some(proxy) if proxy != 0 && proxy_of_proxy == Some(proxy) => proxy,
        _ => window,
    }
}

#[derive(Debug, PartialEq)]
pub struct Enter {
    pub source: u32,
    pub version: u32,
    /// There are more than three types, listed in `XdndTypeList`.
    pub more: bool,
    pub types: [u32; 3],
}

/// `None` for a version this window does not speak.
pub fn read_enter([source, flags, a, b, c]: [u32; 5]) -> Option<Enter> {
    let version = flags >> 24;
    // A source must not go above the version that the target announced.
    (OLDEST..=VERSION).contains(&version).then_some(Enter {
        source,
        version,
        more: flags & 1 != 0,
        types: [a, b, c],
    })
}

/// Offers one type.
pub fn enter(source: u32, version: u32, kind: u32) -> [u32; 5] {
    [source, version << 24, kind, 0, 0]
}

/// Root coordinates, x in the high half.
pub fn pack_point((x, y): (i16, i16)) -> u32 {
    u32::from(x as u16) << 16 | u32::from(y as u16)
}

pub fn unpack_point(packed: u32) -> (i16, i16) {
    ((packed >> 16) as u16 as i16, packed as u16 as i16)
}

pub fn position(source: u32, at: (i16, i16), time: u32, action: u32) -> [u32; 5] {
    [source, 0, pack_point(at), time, action]
}

/// The empty rectangle, with the second flag, asks for every move.
pub fn status(target: u32, accept: bool, copy: u32) -> [u32; 5] {
    let action = if accept { copy } else { 0 };
    [target, u32::from(accept) | 2, 0, 0, action]
}

/// Whether a status allows the drop. A target that would move or link the
/// files, or ask which, gets nothing: only copies are on offer.
pub fn status_accepts([_, flags, _, _, action]: [u32; 5], copy: u32, private: u32) -> bool {
    flags & 1 != 0 && (action == copy || action == private || action == 0)
}

pub fn finished(target: u32, taken: bool, copy: u32) -> [u32; 5] {
    [target, u32::from(taken), if taken { copy } else { 0 }, 0, 0]
}

/// Before version 5, a finished drop could not report failure.
pub fn finished_taken(version: u32, [_, flags, ..]: [u32; 5]) -> bool {
    version < 5 || flags & 1 != 0
}

/// What letting go of the button does.
#[derive(Debug, PartialEq, Eq)]
pub enum Release {
    Drop,
    /// The target has not answered the last position yet.
    Wait,
    Cancel,
}

pub fn on_release(has_target: bool, awaiting: bool, accepted: bool) -> Release {
    match (has_target, awaiting, accepted) {
        (false, ..) => Release::Cancel,
        (true, true, _) => Release::Wait,
        (true, false, true) => Release::Drop,
        (true, false, false) => Release::Cancel,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_negotiated_and_checked() {
        assert_eq!(negotiate(2), None);
        assert_eq!(negotiate(3), Some(3));
        assert_eq!(negotiate(u32::MAX), Some(5));
        assert_eq!(read_enter([7, 6 << 24, 0, 0, 0]), None);
        assert_eq!(read_enter([7, 2 << 24, 0, 0, 0]), None);
        assert_eq!(
            read_enter([7, 5 << 24 | 1, 1, 2, 3]),
            Some(Enter {
                source: 7,
                version: 5,
                more: true,
                types: [1, 2, 3]
            })
        );
        assert_eq!(
            read_enter(enter(9, 4, 2)).map(|e| (e.version, e.more)),
            Some((4, false))
        );
    }

    #[test]
    fn points_are_signed_halves() {
        assert_eq!(pack_point((10, 20)), 0x000A_0014);
        assert_eq!(unpack_point(pack_point((-300, -7))), (-300, -7));
        assert_eq!(position(1, (1, 2), 3, 4), [1, 0, 0x0001_0002, 3, 4]);
    }

    #[test]
    fn only_a_copy_is_dropped() {
        let (copy, private, moving) = (10, 11, 12);
        assert!(status_accepts(status(1, true, copy), copy, private));
        assert!(!status_accepts(status(1, false, copy), copy, private));
        assert!(status_accepts([1, 1, 0, 0, private], copy, private));
        assert!(!status_accepts([1, 1, 0, 0, moving], copy, private));
        assert!(finished_taken(5, finished(1, true, copy)));
        assert!(!finished_taken(5, finished(1, false, copy)));
        assert!(finished_taken(4, finished(1, false, copy)));
    }

    #[test]
    fn proxies_must_name_themselves() {
        assert_eq!(recipient(1, None, None), 1);
        assert_eq!(recipient(1, Some(2), Some(2)), 2);
        assert_eq!(recipient(1, Some(2), None), 1);
        assert_eq!(recipient(1, Some(2), Some(3)), 1);
        assert_eq!(recipient(1, Some(0), Some(0)), 1);
    }

    #[test]
    fn a_release_waits_for_the_last_answer() {
        assert_eq!(on_release(false, true, true), Release::Cancel);
        assert_eq!(on_release(true, true, true), Release::Wait);
        assert_eq!(on_release(true, false, true), Release::Drop);
        assert_eq!(on_release(true, false, false), Release::Cancel);
    }
}
