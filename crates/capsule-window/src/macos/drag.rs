// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What the island's file drags need from AppKit, and the decisions they rest
//! on. The window in `macos.rs` keeps the state and talks to the island.

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2::{AnyThread, ClassType};
use objc2_app_kit::{
    NSDragOperation, NSDraggingItem, NSDraggingSource, NSEvent, NSPasteboard,
    NSPasteboardURLReadingFileURLsOnlyKey, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString, NSURL};
use std::path::{Path, PathBuf};

/// The local files on a drag pasteboard. Text and web links give none, and so
/// do file promises, which name no file yet.
pub(super) fn read_files(pasteboard: &NSPasteboard) -> Vec<PathBuf> {
    let classes: Retained<NSArray<AnyClass>> = NSArray::from_slice(&[NSURL::class()]);
    let yes = NSNumber::new_bool(true);
    let yes: &AnyObject = &yes;
    // SAFETY: AppKit's option key constant is always initialized.
    let key = unsafe { NSPasteboardURLReadingFileURLsOnlyKey };
    let options = NSDictionary::from_slices(&[key], &[yes]);
    // SAFETY: NSURL can be read from a pasteboard, and the option takes a
    // boolean number.
    let read = unsafe { pasteboard.readObjectsForClasses_options(&classes, Some(&options)) };
    let paths = read
        .into_iter()
        .flat_map(|objects| objects.iter().collect::<Vec<_>>())
        .filter_map(|object| object.downcast::<NSURL>().ok())
        .filter(|url| url.isFileURL())
        .filter_map(|url| url.path())
        .map(|path| PathBuf::from(path.to_string()));
    local_files(paths, Path::exists)
}

/// Keeps the absolute paths that name something.
pub(super) fn local_files(
    paths: impl IntoIterator<Item = PathBuf>,
    exists: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    paths
        .into_iter()
        .filter(|path| path.is_absolute() && exists(path))
        .collect()
}

/// What the window knows about a drag that is over it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Offer {
    /// The island's own drag, which is the only one this app ever starts.
    pub own: bool,
    pub copy_allowed: bool,
    pub over_region: bool,
    pub has_files: bool,
}

impl Offer {
    pub(super) fn accepted(self) -> bool {
        !self.own && self.copy_allowed && self.over_region && self.has_files
    }
}

/// Whether a button is held for something that did not start on the island,
/// such as another app's drag. The island hears of no movement then, so that a
/// file drag never looks like hovering.
pub(super) fn held_elsewhere(held: bool, pressed: bool) -> bool {
    held && !pressed
}

/// Side of a drag image, in points.
const ICON: f64 = 48.0;

/// Where the image of the `index`th file starts: centered on the pointer, the
/// first few fanned out so that several files look like several.
pub(super) fn icon_frame(pointer: NSPoint, index: usize) -> NSRect {
    let shift = index.min(4) as f64 * 4.0;
    NSRect::new(
        NSPoint::new(
            pointer.x - ICON / 2.0 + shift,
            pointer.y - ICON / 2.0 - shift,
        ),
        NSSize::new(ICON, ICON),
    )
}

/// Starts the system's drag from a mouse event on `view`. False if there was
/// nothing left to drag.
pub(super) fn begin(
    view: &NSView,
    source: &ProtocolObject<dyn NSDraggingSource>,
    event: &NSEvent,
    files: &[PathBuf],
) -> bool {
    let pointer = view.convertPoint_fromView(event.locationInWindow(), None);
    let workspace = NSWorkspace::sharedWorkspace();
    let items: Vec<Retained<NSDraggingItem>> = local_files(files.to_vec(), Path::exists)
        .iter()
        .filter_map(|file| file.to_str())
        .enumerate()
        .map(|(index, file)| {
            let path = NSString::from_str(file);
            let url = NSURL::fileURLWithPath(&path);
            let item = NSDraggingItem::initWithPasteboardWriter(
                NSDraggingItem::alloc(),
                ProtocolObject::from_ref(&*url),
            );
            let icon = workspace.iconForFile(&path);
            // SAFETY: an NSImage is a documented type for the contents.
            unsafe { item.setDraggingFrame_contents(icon_frame(pointer, index), Some(&icon)) };
            item
        })
        .collect();
    if items.is_empty() {
        return false;
    }
    let items = NSArray::from_retained_slice(&items);
    view.beginDraggingSessionWithItems_event_source(&items, event, source);
    true
}

/// Never a move or a link, so the originals stay where they are.
pub(super) const OFFERED: NSDragOperation = NSDragOperation::Copy;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_absolute_paths_that_exist_are_files() {
        let paths = ["/a", "b", "/missing", "/c d"].map(PathBuf::from);
        let found = local_files(paths, |path| path != Path::new("/missing"));
        assert_eq!(found, ["/a", "/c d"].map(PathBuf::from));
    }

    #[test]
    fn a_drop_needs_files_from_elsewhere_over_the_island() {
        let good = Offer {
            own: false,
            copy_allowed: true,
            over_region: true,
            has_files: true,
        };
        assert!(good.accepted());
        for bad in [
            Offer { own: true, ..good },
            Offer {
                copy_allowed: false,
                ..good
            },
            Offer {
                over_region: false,
                ..good
            },
            Offer {
                has_files: false,
                ..good
            },
        ] {
            assert!(!bad.accepted(), "{bad:?}");
        }
    }

    #[test]
    fn a_button_held_elsewhere_is_not_hovering() {
        assert!(held_elsewhere(true, false));
        assert!(!held_elsewhere(true, true));
        assert!(!held_elsewhere(false, false));
    }

    #[test]
    fn icons_start_under_the_pointer_and_fan_out() {
        let pointer = NSPoint::new(100.0, 100.0);
        let first = icon_frame(pointer, 0);
        assert_eq!(first.origin, NSPoint::new(76.0, 76.0));
        assert_eq!(first.size, NSSize::new(48.0, 48.0));
        assert_eq!(icon_frame(pointer, 1).origin, NSPoint::new(80.0, 72.0));
        assert_eq!(icon_frame(pointer, 4), icon_frame(pointer, 40));
    }
}
