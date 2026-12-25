// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Reads the records that Linux and Windows report folder changes in.

use std::ffi::OsString;

/// What happened to a file in the watched folder.
#[derive(Debug, PartialEq)]
pub(super) enum Change {
    Created(OsString),
    Removed(OsString),
    Renamed(OsString, OsString),
}

/// Half a rename or a whole change, in the order the system told them.
#[derive(Debug, PartialEq)]
pub(super) enum Record {
    Whole(Change),
    /// The key is the same for both halves.
    From(u32, OsString),
    To(u32, OsString),
}

/// Joins the halves of renames. A half alone is a file that left the folder, or
/// came into it.
pub(super) fn pair(records: Vec<Record>) -> Vec<Change> {
    let mut changes: Vec<Change> = Vec::new();
    // Where in `changes` each unmatched first half stands, as a removal.
    let mut open: Vec<(u32, usize)> = Vec::new();
    for record in records {
        match record {
            Record::Whole(change) => changes.push(change),
            Record::From(key, name) => {
                open.push((key, changes.len()));
                changes.push(Change::Removed(name));
            }
            Record::To(key, name) => {
                let half = open.iter().position(|&(k, _)| k == key);
                match half.map(|at| open.swap_remove(at).1) {
                    Some(at) => {
                        if let Change::Removed(from) = &mut changes[at] {
                            let from = std::mem::take(from);
                            changes[at] = Change::Renamed(from, name);
                        }
                    }
                    None => changes.push(Change::Created(name)),
                }
            }
        }
    }
    changes
}

/// Whether some rename still misses its second half.
#[cfg_attr(windows, allow(dead_code))]
pub(super) fn is_split(records: &[Record]) -> bool {
    records.iter().any(|record| match record {
        Record::From(key, _) => !records
            .iter()
            .any(|other| matches!(other, Record::To(k, _) if k == key)),
        _ => false,
    })
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let word = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_ne_bytes(word.try_into().ok()?))
}

/// The `inotify_event`s in `bytes`: mask, cookie and name of each.
#[cfg_attr(windows, allow(dead_code))]
pub(super) fn inotify(mut bytes: &[u8]) -> Vec<(u32, u32, &[u8])> {
    // Watch, mask, cookie and length of the name, then the name padded with zeros.
    const HEAD: usize = 16;
    let mut events = Vec::new();
    while let (Some(mask), Some(cookie), Some(length)) =
        (word(bytes, 4), word(bytes, 8), word(bytes, 12))
    {
        let end = HEAD.saturating_add(length as usize);
        let Some(name) = bytes.get(HEAD..end) else {
            break;
        };
        let name = name.split(|&b| b == 0).next().unwrap_or_default();
        events.push((mask, cookie, name));
        bytes = &bytes[end..];
    }
    events
}

/// The `FILE_NOTIFY_INFORMATION`s in `bytes`: action and name of each.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn notify_information(mut bytes: &[u8]) -> Vec<(u32, Vec<u16>)> {
    // Offset of the next one, action and length of the name in bytes, then the name.
    const HEAD: usize = 12;
    let mut events = Vec::new();
    while let (Some(next), Some(action), Some(length)) =
        (word(bytes, 0), word(bytes, 4), word(bytes, 8))
    {
        let Some(name) = bytes.get(HEAD..HEAD.saturating_add(length as usize)) else {
            break;
        };
        let name = name
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&unit| u16::from_ne_bytes(unit))
            .collect();
        events.push((action, name));
        match bytes.get(next as usize..) {
            Some(rest) if next > 0 => bytes = rest,
            _ => break,
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_ne_bytes()).collect()
    }

    #[test]
    fn pairs_renames_and_splits_the_rest() {
        let records = vec![
            Record::From(1, "a".into()),
            Record::From(2, "gone".into()),
            Record::To(1, "b".into()),
            Record::To(3, "new".into()),
        ];
        assert!(is_split(&records));
        assert_eq!(
            pair(records),
            [
                Change::Renamed("a".into(), "b".into()),
                Change::Removed("gone".into()),
                Change::Created("new".into()),
            ]
        );
        assert!(!is_split(&[
            Record::From(1, "a".into()),
            Record::To(1, "b".into())
        ]));
    }

    #[test]
    fn reads_inotify_events() {
        let mut bytes = words(&[1, 0x100, 7, 8]);
        bytes.extend(b"ab\0\0\0\0\0\0");
        bytes.extend(words(&[1, 0x4000, 0, 0]));
        let events = inotify(&bytes);
        assert_eq!(events, [(0x100, 7, &b"ab"[..]), (0x4000, 0, &b""[..])]);
        assert!(inotify(&bytes[..20]).is_empty());
    }

    #[test]
    fn reads_windows_notifications() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        let name: Vec<u8> = units("ab").iter().flat_map(|u| u.to_ne_bytes()).collect();
        let mut bytes = words(&[16, 4, 4]);
        bytes.extend(&name);
        bytes.extend(words(&[0, 5, 2]));
        bytes.extend(&name[..2]);
        assert_eq!(
            notify_information(&bytes),
            [(4, units("ab")), (5, units("a"))]
        );
        assert!(notify_information(&bytes[..10]).is_empty());
    }
}
