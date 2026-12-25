// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What both backends share of file drag and drop: `text/uri-list` in both
//! directions, and what the island hears about a drag coming in.

use capsule_core::{FileDrag, Rect};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{ffi::OsString, fmt::Write as _};

pub const URI_LIST: &str = "text/uri-list";

/// A longer list is refused: another app decides how much it sends.
pub const MAX_LIST: usize = 1 << 20;

/// Each file is looked up on the event loop.
const MAX_FILES: usize = 1000;

/// How long the other app gets to hand over its list.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the other app gets to say that it is done with a drop.
pub const FINISH_TIMEOUT: Duration = Duration::from_secs(10);

/// The name that `file://` addresses may carry for this computer.
pub fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .unwrap_or_default()
}

/// The paths of a `text/uri-list` that name files on this computer. Anything
/// else in it is left out.
pub fn local_paths(list: &[u8], host: &str) -> Vec<PathBuf> {
    if list.len() > MAX_LIST {
        return Vec::new();
    }
    list.split(|&b| b == b'\n')
        // Some sources end the list with a NUL, as C strings do.
        .map(|line| line.trim_ascii_end())
        .map(|line| line.strip_suffix(b"\0").unwrap_or(line))
        .filter(|line| !line.starts_with(b"#"))
        .filter_map(|line| local_path(line, host))
        .take(MAX_FILES)
        .collect()
}

/// [`local_paths`], without those that are not there.
pub fn existing_files(list: &[u8], host: &str) -> Vec<PathBuf> {
    let mut paths = local_paths(list, host);
    paths.retain(|path| path.exists());
    paths
}

fn local_path(uri: &[u8], host: &str) -> Option<PathBuf> {
    let (scheme, rest) = uri.split_at_checked(7)?;
    if !scheme.eq_ignore_ascii_case(b"file://") {
        return None;
    }
    let slash = rest.iter().position(|&b| b == b'/')?;
    let (authority, path) = rest.split_at(slash);
    let here = authority.is_empty()
        || authority.eq_ignore_ascii_case(b"localhost")
        || (!host.is_empty() && authority.eq_ignore_ascii_case(host.as_bytes()));
    if !here {
        return None;
    }
    Some(OsString::from_vec(percent_decode(path)?).into())
}

/// `None` for a broken escape, and for a NUL, which no path holds.
fn percent_decode(text: &[u8]) -> Option<Vec<u8>> {
    let digit = |b: u8| char::from(b).to_digit(16);
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.iter().copied();
    while let Some(mut byte) = bytes.next() {
        if byte == b'%' {
            let high = digit(bytes.next()?)?;
            let low = digit(bytes.next()?)?;
            byte = u8::try_from(high * 16 + low).ok()?;
        }
        if byte == 0 {
            return None;
        }
        out.push(byte);
    }
    Some(out)
}

/// The `text/uri-list` offering these files. Relative paths have no address
/// and are left out.
pub fn uri_list(files: &[PathBuf]) -> Vec<u8> {
    let mut list = String::new();
    for file in files.iter().filter(|file| file.is_absolute()) {
        push_uri(&mut list, file);
    }
    list.into_bytes()
}

fn push_uri(list: &mut String, path: &Path) {
    list.push_str("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            list.push(char::from(byte));
        } else {
            // Writing to a String cannot fail.
            let _ = write!(list, "%{byte:02X}");
        }
    }
    list.push_str("\r\n");
}

#[derive(Debug, PartialEq)]
enum List {
    /// Asked for, not here yet.
    Pending,
    Files(Vec<PathBuf>),
    /// Nothing in it that the island takes.
    Refused,
}

/// A drag from another app that is over the window. The island only hears of it
/// once it is known to hold local files.
#[derive(Debug)]
pub struct Incoming {
    list: List,
    at: (f32, f32),
    /// The island has had an `Over` and is owed a `Left` or a `Dropped`.
    shown: bool,
}

impl Incoming {
    pub fn new(at: (f32, f32)) -> Self {
        Self {
            list: List::Pending,
            at,
            shown: false,
        }
    }

    pub fn move_to(&mut self, at: (f32, f32)) {
        self.at = at;
    }

    /// Whether the island was told, and has not been told otherwise since.
    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn pending(&self) -> bool {
        self.list == List::Pending
    }

    /// The list arrived. An empty one refuses the drag.
    pub fn resolve(&mut self, files: Vec<PathBuf>) {
        self.list = if files.is_empty() {
            List::Refused
        } else {
            List::Files(files)
        };
    }

    /// Whether to tell the source that a drop would be taken here.
    pub fn wanted(&self, hit: Rect) -> bool {
        self.list != List::Refused && hit.contains(self.at.0, self.at.1)
    }

    /// What to tell the island after a move, or after the list arrived.
    pub fn report(&mut self, hit: Rect) -> Option<FileDrag> {
        let (x, y) = self.at;
        if matches!(self.list, List::Files(_)) && hit.contains(x, y) {
            self.shown = true;
            Some(FileDrag::Over { x, y })
        } else {
            self.leave()
        }
    }

    /// The drag is gone, or no longer over the island.
    pub fn leave(&mut self) -> Option<FileDrag> {
        std::mem::take(&mut self.shown).then_some(FileDrag::Left)
    }

    /// The drop, once the list is in: what to tell the island, and whether the
    /// files were taken.
    pub fn finish(mut self, hit: Rect) -> (Vec<FileDrag>, bool) {
        let (x, y) = self.at;
        match std::mem::replace(&mut self.list, List::Refused) {
            List::Files(files) if hit.contains(x, y) => {
                let over = (!self.shown).then_some(FileDrag::Over { x, y });
                let dropped = FileDrag::Dropped { x, y, files };
                (over.into_iter().chain([dropped]).collect(), true)
            }
            _ => (self.leave().into_iter().collect(), false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIT: Rect = Rect::new(100.0, 6.0, 200.0, 30.0);

    fn paths(list: &str) -> Vec<PathBuf> {
        local_paths(list.as_bytes(), "box")
    }

    #[test]
    fn only_local_file_addresses_are_read() {
        let list = "# from a file manager\r\nfile:///tmp/a%20b\r\nFILE://localhost/c\r\n\
                    file://BOX/d\nfile://elsewhere/e\nhttp://box/f\n/g\nfile:h\n\r\n\0";
        assert_eq!(
            paths(list),
            ["/tmp/a b", "/c", "/d"].map(PathBuf::from).to_vec()
        );
        assert!(local_paths(b"file://box/d", "").is_empty());
        assert!(local_paths(&vec![b'a'; MAX_LIST + 1], "box").is_empty());
    }

    #[test]
    fn broken_escapes_and_nuls_are_refused() {
        assert!(paths("file:///a%2").is_empty());
        assert!(paths("file:///a%zz").is_empty());
        assert!(paths("file:///a%00b").is_empty());
        assert_eq!(paths("file:///a%23%3f#b"), [PathBuf::from("/a#?#b")]);
    }

    #[test]
    fn addresses_are_encoded_and_round_trip() {
        let odd = PathBuf::from(OsString::from_vec(b"/a b/\xff#%?\n".to_vec()));
        let list = uri_list(&[odd.clone(), "relative".into(), "/x.y_z-~".into()]);
        assert_eq!(
            list,
            b"file:///a%20b/%FF%23%25%3F%0A\r\nfile:///x.y_z-~\r\n"
        );
        assert_eq!(local_paths(&list, ""), [odd, "/x.y_z-~".into()]);
    }

    #[test]
    fn files_that_are_not_there_are_left_out() {
        let list = b"file:///\r\nfile:///no/such/livecapsule/file\r\n";
        assert_eq!(existing_files(list, ""), [PathBuf::from("/")]);
    }

    #[test]
    fn the_island_hears_of_a_drag_only_once_it_holds_files() {
        let mut drag = Incoming::new((150.0, 20.0));
        assert!(drag.wanted(HIT) && drag.pending());
        assert_eq!(drag.report(HIT), None);
        drag.resolve(vec!["/a".into()]);
        let over = FileDrag::Over { x: 150.0, y: 20.0 };
        assert_eq!(drag.report(HIT), Some(over.clone()));
        assert_eq!(drag.report(HIT), Some(over));
        drag.move_to((10.0, 200.0));
        assert!(!drag.wanted(HIT));
        assert_eq!(drag.report(HIT), Some(FileDrag::Left));
        assert_eq!(drag.report(HIT), None);
        assert_eq!(drag.leave(), None);
    }

    #[test]
    fn a_refused_drag_is_never_reported() {
        let mut drag = Incoming::new((150.0, 20.0));
        drag.resolve(Vec::new());
        assert!(!drag.wanted(HIT) && !drag.pending());
        assert_eq!(drag.report(HIT), None);
        assert_eq!(drag.finish(HIT), (Vec::new(), false));
    }

    #[test]
    fn a_drop_is_announced_even_when_the_list_was_late() {
        let mut drag = Incoming::new((150.0, 20.0));
        drag.resolve(vec!["/a".into()]);
        let (events, taken) = drag.finish(HIT);
        assert!(taken);
        assert_eq!(
            events,
            [
                FileDrag::Over { x: 150.0, y: 20.0 },
                FileDrag::Dropped {
                    x: 150.0,
                    y: 20.0,
                    files: vec!["/a".into()]
                },
            ]
        );
        let mut outside = Incoming::new((150.0, 20.0));
        outside.resolve(vec!["/a".into()]);
        outside.report(HIT);
        outside.move_to((0.0, 0.0));
        assert_eq!(outside.finish(HIT), (vec![FileDrag::Left], false));
    }
}
