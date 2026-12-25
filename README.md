<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

<p align="center"><img src="assets/banner.png" alt="LiveCapsule: a small black island for the top of your laptop screen"></p>

# LiveCapsule

LiveCapsule puts a small black pill at the top of your laptop screen. It runs on Windows, Linux and Mac.

Most of the time it just sits there. Play a song and it grows a bit to show the cover. Click it and you
get the full player. Move your mouse away and it shrinks back.

## Screenshots

| | Idle | Playing | Open |
| --- | --- | --- | --- |
| Windows | ![Windows, idle](docs/screenshots/windows-x64-idle.png) | ![Windows, playing](docs/screenshots/windows-x64-compact.png) | ![Windows, open](docs/screenshots/windows-x64-expanded.png) |
| macOS | ![macOS, idle](docs/screenshots/macos-idle.png) | ![macOS, playing](docs/screenshots/macos-compact.png) | ![macOS, open](docs/screenshots/macos-expanded.png) |
| Debian (X11) | ![Debian (X11), idle](docs/screenshots/debian-x64-idle.png) | ![Debian (X11), playing](docs/screenshots/debian-x64-compact.png) | ![Debian (X11), open](docs/screenshots/debian-x64-expanded.png) |
| Debian on arm64 | ![Debian on arm64, idle](docs/screenshots/debian-arm64-idle.png) | ![Debian on arm64, playing](docs/screenshots/debian-arm64-compact.png) | ![Debian on arm64, open](docs/screenshots/debian-arm64-expanded.png) |
| Arch (Wayland) | ![Arch (Wayland), idle](docs/screenshots/arch-x64-idle.png) | ![Arch (Wayland), playing](docs/screenshots/arch-x64-compact.png) | ![Arch (Wayland), open](docs/screenshots/arch-x64-expanded.png) |

These come from the real app running on each system, cropped to the top of the screen.

## What it shows

- The song you're playing, with its cover, progress, and play, pause and skip buttons. You can drag the
  progress bar. Any player that shows up in your system's own media controls will work. When the song
  changes, the pill shows the title and artist for a few seconds.
- Your battery when you plug in, unplug, run low or finish charging.
- The volume while you change it.
- Headphones and speakers when they connect, with their battery if they report one.
- Your next meeting, from ten minutes before it starts, with a Join button if it has a video call. You have
  to turn this one on first, see below.
- An orange dot when something is using the mic, and a green one for the camera.
- Timers, which you start from the tray menu. If music is playing too, the timer gets its own little
  circle next to the pill.

On a MacBook Air with a notch, the pill hides behind the notch and grows out of it. On everything else
it floats just under the top edge of the screen.

## Options

They're all in the tray menu, under Options.

- **Hide When Idle**: the pill only shows up when something is playing or going on, and disappears again
  after. Off by default.
- **Hide in Fullscreen**: the pill gets out of the way of fullscreen videos, games and slides. The one
  exception is a timer you set, which still tells you when it's done. On by default.
- **Show Song Titles**: the title and artist when the song changes. On by default.
- **Show Meetings**: reads your calendar. Off by default. On a Mac, the system asks for your permission.
  On Windows and Linux, a text file opens where you paste your calendar's private link. Google Calendar
  calls it "Secret address in iCal format". Outlook gives you an ICS link when you publish a calendar.
- **Check for Updates**: asks GitHub once a day if there's a newer version, and tells you if there is. It
  never installs anything by itself. Off by default.

If you have more than one screen, Show On lets you keep the pill on the main one or have it follow your
pointer.

## Get it

Grab the file for your system from the [Releases page](../../releases).

| System | File |
| --- | --- |
| Windows 10 (1809) or newer | `windows-x64.zip`, or `windows-arm64.zip` for Arm laptops |
| macOS 10.15 or newer | `macos-universal.zip`, for both Intel and Apple silicon |
| Debian, Ubuntu | `amd64.deb` or `arm64.deb` |
| Arch Linux | `x86_64.pkg.tar.zst` |
| Any other Linux | `linux-x64.tar.gz` or `linux-arm64.tar.gz` |

I don't pay Apple or Microsoft for a signing certificate, so your computer will complain the first time
you open it.

- Windows: click More info, then Run anyway.
- Mac: try to open it once, then allow it in System Settings, under Privacy & Security.
- Linux: no complaints.

There's more detail in the [install guide](docs/INSTALL.md).

## Build it yourself

It's all Rust. No Electron, no web view, no GTK. You need a stable Rust toolchain, then:

```sh
cargo build --release -p livecapsule
```

On a Mac, build the media library too. The app looks for it right next to its own binary:

```sh
cargo build --release -p capsule-mediaremote
```

You'll find the app in `target/release`. Run the tests with `cargo test --workspace`. If you want to
know how the pieces fit together, start with the [architecture notes](docs/ARCHITECTURE.md). Sizes,
colors and motion are written down in the [design notes](docs/DESIGN.md).

### Making a release

The version lives in one place, `Cargo.toml`. Change it there, run `cargo check` so `Cargo.lock` follows,
and commit both. Then push a tag with the same number, like `v1.1.0`. GitHub builds everything and leaves
a draft on the Releases page for you to publish.

## Good to know

- The version you're running is at the bottom of the tray menu, or run `livecapsule --version`.
- On Linux, a few things lean on tools you probably already have: `curl` for album covers, calendar links
  and updates, UPower for the battery, and `pactl` for volume and the mic.
- The app only goes online for album covers, your calendar links and the update check. The last two stay off
  until you turn them on.
- Your calendar link is as good as a password for your calendar. It stays on your computer, in
  `calendar.txt` next to the app's settings.
- GNOME on Wayland doesn't let apps pin themselves to the top of the screen, so there LiveCapsule runs
  through XWayland.
- Timers pause while your laptop sleeps, so they end late by that much.
- On GNOME with Wayland, the pill can't see native Wayland apps, so it stays on top when those go
  fullscreen, and it may not follow your pointer to another screen. You can hide it from the tray menu.
- On KDE with Wayland, a panel at the top of the screen may cover the pill. If it does, turn off Hide in
  Fullscreen. Sway and Hyprland don't share where your pointer is, so there the pill follows the window
  you're using.

## Where the idea came from

The pill is inspired by the Dynamic Island on the MacBook Pro with the PROLED XDR Display. LiveCapsule
brings that style to the laptops that didn't get one. It's a separate project, and Apple has nothing to
do with it.

## License

© 2019 – 2026 The CipherOS Project. All Rights Reserved.

LiveCapsule is licensed under the CipherOS License 2.0. See [LICENSE](LICENSE).

The text in the app is set in Inter, which has its own license, the
[SIL Open Font License 1.1](assets/Inter-OFL.txt).
