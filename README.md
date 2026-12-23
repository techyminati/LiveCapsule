<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

# LiveCapsule

LiveCapsule is a dynamic island for laptops. It is a small black capsule at the top centre of the
screen that shows what is playing. Click it to expand it. It is written in Rust, with no GTK and no
webview, and it is built for Windows, Linux and macOS.

This is an early version. It has not been tested on every platform, and parts of it are still in
progress.

## Platforms

| Platform | Architectures | Media source | Window |
| --- | --- | --- | --- |
| Windows 10 1809 and later | x64, arm64 | System media transport controls | Layered window |
| Linux | x64, arm64 | MPRIS over D-Bus | Layer shell on Wayland, X11 window on X11 |
| macOS 10.15 and later | Intel and Apple silicon (universal build) | MediaRemote through `osascript` | Borderless panel |

On GNOME under Wayland, which has no layer shell, LiveCapsule runs through XWayland.

## Download a build

Builds are produced by GitHub Actions. Open the Actions tab of the repository, choose a successful
CI run, and download the artifact for your platform. Artifacts are kept for 14 days. Tagged versions
(`v*`) also create a draft release with the same files and a `SHA256SUMS` file.

See [docs/INSTALL.md](docs/INSTALL.md) for what each file contains and how to install it.

## Build from source

You need a stable Rust toolchain.

```sh
cargo build --release -p livecapsule
```

The binary is written to `target/release/livecapsule` (`livecapsule.exe` on Windows). Run the tests
with `cargo test --workspace`.

## How it behaves

- The island sits at the top centre of the screen and does not block clicks outside its shape.
- When nothing is playing it stays small. When a media session exists it shows the artwork and a
  waveform.
- Click the compact island to expand it. Move the pointer away to collapse it.
- The tray menu offers play or pause, next, previous, show or hide the island, the lens, open at
  login, and quit.

## First open

Builds are not signed with a paid certificate, so the system warns the first time you open them.

- **macOS**: the app is ad-hoc signed. Open it with Control-click, then Open, or allow it in
  System Settings under Privacy & Security. Only do this for a build you downloaded from this
  project.
- **Windows**: SmartScreen may say the app is unrecognised. Choose More info, then Run anyway.
- **Linux**: no warning. The `.deb` package and the Arch package are the easiest way to install.

## Known limits

- Not every platform has been tested. Please report what you see.
- Some features, such as parts of the tray menu and open at login, are not finished in this version.
- Album art on Linux uses `curl`, which must be installed.
- Battery information on Linux needs UPower.
- The Inter font is included under the SIL Open Font License 1.1. The license text is in every
  package.

## License

© 2019 – 2026 The CipherOS Project. All Rights Reserved.

LiveCapsule is licensed under the CipherOS License 2.0. See [LICENSE](LICENSE).
