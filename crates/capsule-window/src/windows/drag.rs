// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Dragging files onto the island and off it, with OLE.
//!
//! The drop target answers OLE at once from the shared state and queues what
//! happened for the event loop, like the window procedure does.

use super::logic::{self, Input};
use super::window::{self, Event, Shared};
use ::windows::core::{implement, Ref, Result, PCWSTR};
use ::windows::Win32::Foundation::{HWND, POINT, POINTL};
use ::windows::Win32::Storage::FileSystem::GetDriveTypeW;
use ::windows::Win32::System::Com::{
    CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL,
};
use ::windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop,
    ReleaseStgMedium, RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY,
};
use ::windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use ::windows::Win32::System::WindowsProgramming::DRIVE_REMOTE;
use ::windows::Win32::UI::Shell::Common::ITEMIDLIST;
use ::windows::Win32::UI::Shell::{
    BHID_DataObject, CLSID_DragDropHelper, DragQueryFileW, IDropTargetHelper, ILCreateFromPathW,
    ILFree, SHCreateShellItemArrayFromIDLists, SHDoDragDrop, HDROP,
};
use capsule_core::FileDrag;
use std::cell::Cell;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

/// OLE on the window thread, which makes it a single-threaded apartment. The
/// event loop already pumps the messages such an apartment depends on.
pub struct Ole(bool);

impl Ole {
    pub fn new() -> Self {
        // SAFETY: balanced by `drop` on the same thread when it succeeds. It
        // fails, changing nothing, on a thread that is already multithreaded.
        let result = unsafe { OleInitialize(None) };
        if let Err(e) = &result {
            log::warn!("no drag and drop: {e}");
        }
        Self(result.is_ok())
    }
}

impl Drop for Ole {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful `OleInitialize` of this thread.
            unsafe { OleUninitialize() };
        }
    }
}

#[implement(IDropTarget)]
pub struct DropTarget {
    hwnd: HWND,
    /// Draws the source's drag image while it is over our window.
    image: Option<IDropTargetHelper>,
    /// The drag now over the window brings local files from someone else.
    offered: Cell<bool>,
}

/// The window's registration as a drop target, revoked on drop.
pub struct Registration(HWND);

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: revokes what `register` registered, on the same thread.
        if let Err(e) = unsafe { RevokeDragDrop(self.0) } {
            log::debug!("RevokeDragDrop: {e}");
        }
    }
}

impl DropTarget {
    /// `hwnd` must be the island's window.
    pub fn register(hwnd: HWND) -> Option<Registration> {
        // SAFETY: creates the shell's in-process helper; fails without COM.
        let image =
            unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok();
        let target: IDropTarget = Self {
            hwnd,
            image,
            offered: Cell::new(false),
        }
        .into();
        // SAFETY: a live window of this thread. OLE keeps its own reference.
        match unsafe { RegisterDragDrop(hwnd, &target) } {
            Ok(()) => Some(Registration(hwnd)),
            Err(e) => {
                log::warn!("files cannot be dropped on the island: {e}");
                None
            }
        }
    }

    fn shared(&self) -> Option<&Shared> {
        // SAFETY: `hwnd` is the island's window, and the reference does not
        // outlive the OLE call that asked for it.
        unsafe { window::shared_of(self.hwnd) }
    }

    /// Looks where the files are, tells the island, and returns the effect.
    fn follow(&self, shared: &Shared, at: &POINTL, allowed: u32) -> u32 {
        let (point, inside) = locate(shared, at);
        let region = shared.region.get();
        let effect = logic::drop_effect(self.offered.get(), allowed, region, point);
        let now = (effect != logic::DROPEFFECT_NONE).then_some(point);
        if let Some(event) = logic::file_step(shared.file_over.replace(now), now) {
            shared.push(Event::Files(event));
        }
        // What is behind the window gets the drag, as with a click. The event
        // loop takes input back when the pointer reaches the region.
        if !inside && !shared.pressed.get() {
            shared.set_pass_through(self.hwnd, true);
        }
        effect
    }
}

/// Screen pixels to the window's logical pixels, and whether that is inside the
/// hit region.
fn locate(shared: &Shared, at: &POINTL) -> ((f32, f32), bool) {
    let (left, top) = shared.origin.get();
    let (x, y) = logic::to_logical((at.x - left, at.y - top), shared.scale.get());
    ((x, y), shared.region.get().contains(x, y))
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        // SAFETY: OLE passes a valid in and out parameter.
        let effect = unsafe { &mut *effect };
        let Some(shared) = self.shared() else {
            *effect = DROPEFFECT(0);
            return Ok(());
        };
        let data = data.as_ref();
        // Our own files are never taken back.
        let offered = !shared.dragging_out.get() && data.and_then(local_files).is_some();
        self.offered.set(offered);
        shared.file_over.set(None);
        // A hover ends before files arrive; no pointer events follow.
        shared.push(Event::Mouse(Input::Leave));
        *effect = DROPEFFECT(self.follow(shared, at, effect.0));
        if let (Some(image), Some(data)) = (&self.image, data) {
            let point = POINT { x: at.x, y: at.y };
            // SAFETY: the arguments outlive the call.
            let _ = unsafe { image.DragEnter(self.hwnd, data, &point, *effect) };
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        // SAFETY: OLE passes a valid in and out parameter.
        let effect = unsafe { &mut *effect };
        *effect = DROPEFFECT(match self.shared() {
            Some(shared) => self.follow(shared, at, effect.0),
            None => logic::DROPEFFECT_NONE,
        });
        if let Some(image) = &self.image {
            let point = POINT { x: at.x, y: at.y };
            // SAFETY: the point outlives the call.
            let _ = unsafe { image.DragOver(&point, *effect) };
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.offered.set(false);
        if let Some(shared) = self.shared() {
            if let Some(event) = logic::file_step(shared.file_over.take(), None) {
                shared.push(Event::Files(event));
            }
        }
        if let Some(image) = &self.image {
            // SAFETY: ends what `DragEnter` started.
            let _ = unsafe { image.DragLeave() };
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        // SAFETY: OLE passes a valid in and out parameter.
        let effect = unsafe { &mut *effect };
        let allowed = effect.0;
        *effect = DROPEFFECT(logic::DROPEFFECT_NONE);
        let data = data.as_ref();
        if let Some(shared) = self.shared() {
            let ((x, y), _) = locate(shared, at);
            let region = shared.region.get();
            let accepted = logic::drop_effect(self.offered.get(), allowed, region, (x, y));
            // Read again: the files can have gone since they arrived.
            let files = data
                .filter(|_| accepted != logic::DROPEFFECT_NONE)
                .and_then(local_files);
            let was_over = shared.file_over.take();
            match files {
                Some(files) => {
                    *effect = DROPEFFECT(accepted);
                    shared.push(Event::Files(FileDrag::Dropped { x, y, files }));
                }
                None => {
                    if let Some(event) = logic::file_step(was_over, None) {
                        shared.push(Event::Files(event));
                    }
                }
            }
        }
        self.offered.set(false);
        if let (Some(image), Some(data)) = (&self.image, data) {
            let point = POINT { x: at.x, y: at.y };
            // SAFETY: the arguments outlive the call.
            let _ = unsafe { image.Drop(data, &point, *effect) };
        }
        Ok(())
    }
}

/// The paths in the data's `CF_HDROP`, if it has one and every path in it is an
/// existing file or folder on a local drive.
fn local_files(data: &IDataObject) -> Option<Vec<PathBuf>> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // SAFETY: `format` outlives the call.
    let mut medium = unsafe { data.GetData(&format) }.ok()?;
    let files = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        // SAFETY: the medium is global memory, as its `tymed` says, holding
        // the format asked for.
        read_drop(HDROP(unsafe { medium.u.hGlobal }.0))
    } else {
        None
    };
    // SAFETY: `GetData` gave the medium to us to release, once.
    unsafe { ReleaseStgMedium(&mut medium) };
    files
}

fn read_drop(drop: HDROP) -> Option<Vec<PathBuf>> {
    // SAFETY: a live drop handle; this index asks for the number of files.
    let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    let mut files = Vec::new();
    for index in 0..count {
        // SAFETY: asks for the length without the terminator.
        let length = unsafe { DragQueryFileW(drop, index, None) } as usize;
        let mut wide = vec![0; length + 1];
        // SAFETY: the buffer has room for the path and its terminator.
        unsafe { DragQueryFileW(drop, index, Some(&mut wide)) };
        wide.truncate(length);
        let root = logic::drive_root(&wide)?;
        // Asked before the file system is, which can stall on a dead share.
        // SAFETY: the root is terminated and outlives the call.
        if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } == DRIVE_REMOTE {
            return None;
        }
        let path = PathBuf::from(OsString::from_wide(&wide));
        if !path.exists() {
            return None;
        }
        files.push(path);
    }
    (!files.is_empty()).then_some(files)
}

/// An absolute item list from the shell, freed on drop.
struct IdList(*mut ITEMIDLIST);

impl Drop for IdList {
    fn drop(&mut self) {
        // SAFETY: allocated by `ILCreateFromPathW` and freed only here.
        unsafe { ILFree(Some(self.0)) };
    }
}

/// Offers copies of `files` with the system's drag loop, and returns once it is
/// over. True when something accepted them.
///
/// The data object is the shell's own, not one holding just a `CF_HDROP`: it
/// carries every format that other apps expect from a file dragged in Explorer,
/// files from different folders included, and `SHDoDragDrop` draws the usual
/// drag image for it. With no drop source given it also supplies the standard
/// one, which drops on release and gives up on Escape or the other button.
pub fn offer(hwnd: HWND, files: &[PathBuf]) -> bool {
    // Files that no longer exist have no item list and are left out.
    let lists: Vec<IdList> = files
        .iter()
        .filter_map(|file| {
            let wide: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: the path is terminated and outlives the call.
            let list = unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())) };
            (!list.is_null()).then(|| IdList(list))
        })
        .collect();
    if lists.is_empty() {
        return false;
    }
    let pointers: Vec<*const ITEMIDLIST> = lists.iter().map(|list| list.0.cast_const()).collect();
    let dragged = || -> Result<DROPEFFECT> {
        // SAFETY: every list is live, and the array copies them.
        let items = unsafe { SHCreateShellItemArrayFromIDLists(&pointers) }?;
        // SAFETY: asks for the items' data object, without a bind context.
        let data: IDataObject = unsafe { items.BindToHandler(None, &BHID_DataObject) }?;
        // Copy only: a source that allows a move may have to delete the file.
        // SAFETY: the window is ours and the data object is live.
        unsafe { SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY) }
    };
    match dragged() {
        Ok(effect) => effect.0 != logic::DROPEFFECT_NONE,
        Err(e) => {
            log::warn!("could not drag the files: {e}");
            false
        }
    }
}
