// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The names browsers give to files they have not finished.

/// Chrome, Edge, Brave and Vivaldi; Safari; Firefox; Opera.
const SUFFIXES: [&str; 4] = [".crdownload", ".download", ".part", ".opdownload"];

/// The name without its partial suffix, and that suffix. `None` for any other
/// name.
pub(super) fn split_partial(name: &str) -> Option<(&str, &'static str)> {
    SUFFIXES.iter().find_map(|&suffix| {
        let at = name.len().checked_sub(suffix.len())?;
        let found = name.get(at..)?.eq_ignore_ascii_case(suffix);
        (found && at > 0).then(|| (&name[..at], suffix))
    })
}

/// What Chrome calls a file before it has settled on the name, such as
/// "Unconfirmed 123456".
pub(super) fn is_placeholder(stem: &str) -> bool {
    stem.strip_prefix("Unconfirmed ")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_partial_names() {
        assert_eq!(
            split_partial("a.zip.crdownload"),
            Some(("a.zip", ".crdownload"))
        );
        assert_eq!(
            split_partial("a.dmg.Download"),
            Some(("a.dmg", ".download"))
        );
        assert_eq!(split_partial("x.iso.part"), Some(("x.iso", ".part")));
        assert_eq!(split_partial("é.opdownload"), Some(("é", ".opdownload")));
        for other in ["a.zip", ".part", "part", "", "a.partial", "éééé"] {
            assert_eq!(split_partial(other), None, "{other:?}");
        }
    }

    #[test]
    fn knows_names_not_told_yet() {
        assert!(is_placeholder("Unconfirmed 123456"));
        for real in ["Unconfirmed ", "Unconfirmed report", "a.zip"] {
            assert!(!is_placeholder(real), "{real:?}");
        }
    }
}
