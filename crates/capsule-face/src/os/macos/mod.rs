// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

pub mod camera;
mod frame;
mod haptic;
pub mod input_monitoring;
mod keychain;
pub mod lock;
mod password;
pub mod places;
mod sealed;
mod spacebar;
pub mod sudo;
mod typing;
pub mod vault;
pub use haptic::haptic;

use block2::RcBlock;
use objc2_core_foundation::{kCFRunLoopCommonModes, CFRunLoop};
use std::cell::Cell;

/// Queues `f` for the main thread's run loop. Not the main dispatch queue,
/// which would stay blocked for as long as `f` runs a dialog.
fn on_main(f: impl FnOnce() + 'static + Send) {
    let f = Cell::new(Some(f));
    let block = RcBlock::new(move || {
        if let Some(f) = f.take() {
            f();
        }
    });
    let Some(main) = CFRunLoop::main() else {
        return;
    };
    // SAFETY: a system constant.
    let modes = unsafe { kCFRunLoopCommonModes };
    let Some(modes) = modes else {
        return;
    };
    // SAFETY: the mode is a string, and the block only holds `f`, which is
    // Send, and runs it once.
    unsafe { main.perform_block(Some(modes), Some(&block)) };
    main.wake_up();
}
