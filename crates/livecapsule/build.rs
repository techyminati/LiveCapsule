// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Gives the Windows program its icon and the details in its Properties window.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    #[cfg(windows)]
    windows_details();
}

/// Only on a Windows host, because it needs the resource compiler from there.
#[cfg(windows)]
fn windows_details() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // The version itself comes from Cargo.toml.
    winresource::WindowsResource::new()
        .set_icon("../../assets/icon.ico")
        .set("ProductName", "LiveCapsule")
        .set("FileDescription", "LiveCapsule")
        .set("OriginalFilename", "livecapsule.exe")
        .set("LegalCopyright", "© 2019 – 2026 The CipherOS Project")
        .compile()
        .expect("the Windows resources should compile");
}
