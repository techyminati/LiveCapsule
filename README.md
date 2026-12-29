<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

<p align="center"><img src="assets/banner.png" alt="LiveCapsule: a small black island for your laptop, with face unlock"></p>

# LiveCapsule

LiveCapsule puts a small black pill at the top of your laptop screen, and unlocks your laptop when you look at it.
It runs on Windows, Linux and Mac.

Most of the time it just sits there. Play a song and it grows a bit to show the cover. Click it and you
get the full player. Move your mouse away and it shrinks back.

<p align="center"><img src="docs/pictures/face-unlock.webp" width="720" alt="The pill on the lock screen: it finds a face, the padlock opens, and a check mark draws itself"></p>

**Your laptop gets face unlock too.** Lock the screen, look at it, and you're in. It uses the webcam you already
have, and your face never leaves your computer. [Here's how to set it up](#face-unlock).

| | |
| --- | --- |
| ![The player, open](docs/pictures/music.webp) | ![A focus round](docs/pictures/focus.webp) |
| Your music, one click away | Focus rounds and timers |
| ![A meeting with a Join button](docs/pictures/meeting.webp) | ![Files on the shelf](docs/pictures/files.webp) |
| Your next call, with a Join button | A shelf for files on the move |
| ![Headphones and their battery](docs/pictures/sound.webp) | ![The full face unlock animation](docs/pictures/face-unlock-full.webp) |
| Headphones and their battery | Face unlock, with the animation set to Full |

The pill in these pictures is drawn by the app's own code. The backgrounds are made up.

<details>
<summary>Screenshots from Windows, macOS and Linux</summary>

| | Idle | Playing | Open |
| --- | --- | --- | --- |
| Windows | ![Windows, idle](docs/screenshots/windows-x64-idle.png) | ![Windows, playing](docs/screenshots/windows-x64-compact.png) | ![Windows, open](docs/screenshots/windows-x64-expanded.png) |
| macOS | ![macOS, idle](docs/screenshots/macos-idle.png) | ![macOS, playing](docs/screenshots/macos-compact.png) | ![macOS, open](docs/screenshots/macos-expanded.png) |
| Debian (X11) | ![Debian (X11), idle](docs/screenshots/debian-x64-idle.png) | ![Debian (X11), playing](docs/screenshots/debian-x64-compact.png) | ![Debian (X11), open](docs/screenshots/debian-x64-expanded.png) |
| Debian on arm64 | ![Debian on arm64, idle](docs/screenshots/debian-arm64-idle.png) | ![Debian on arm64, playing](docs/screenshots/debian-arm64-compact.png) | ![Debian on arm64, open](docs/screenshots/debian-arm64-expanded.png) |
| Arch (Wayland) | ![Arch (Wayland), idle](docs/screenshots/arch-x64-idle.png) | ![Arch (Wayland), playing](docs/screenshots/arch-x64-compact.png) | ![Arch (Wayland), open](docs/screenshots/arch-x64-expanded.png) |

These come from the real app running on each system, cropped to the top of the screen.

</details>

## What it does

- **Music**: cover, progress, and play, pause and skip, for any player your system knows about.
- **Face unlock**: look at your laptop and it opens.
- **Meetings**: your next one shows up ten minutes before it starts, with a Join button.
- **Focus and timers**: rounds of work with breaks in between, or a plain countdown.
- **File shelf**: drag files onto the pill, go somewhere else, and drag them out again.
- **Downloads**: see how far your browser is, and click when it's done.
- **Battery, volume and headphones**: a short look when something changes.
- **A quick look**: click the empty pill for the time, date and battery, with buttons for focus, a timer, files and mute.
- **Mic and camera**: a dot when something is using them. Click the orange one to mute the mic everywhere.

On a MacBook Air or MacBook Pro with a notch, the pill hides behind the notch and grows out of it. On everything else
it floats just under the top edge of the screen. The [guide](docs/GUIDE.md) has all the details and options.

## Get it

Grab the file for your system from the [Releases page](../../releases).

| System | File |
| --- | --- |
| Windows 10 (1809) or newer | `windows-x64.zip`, or `windows-arm64.zip` for Arm laptops |
| macOS 10.15 or newer | `macos-universal.dmg`, for both Intel and Apple silicon |
| Debian, Ubuntu | `amd64.deb` or `arm64.deb` |
| Arch Linux | `x86_64.pkg.tar.zst` |
| Any other Linux | `linux-x64.tar.gz` or `linux-arm64.tar.gz` |

I don't pay Apple or Microsoft for a signing certificate, so your computer will complain the first time
you open it.

- Windows: click More info, then Run anyway.
- Mac: open the disk image and drag LiveCapsule to Applications. Then try to open it once, then allow it in System Settings, under Privacy & Security.
- Linux: no complaints.

Stuck? The [install guide](docs/INSTALL.md) goes through it step by step.

After that, LiveCapsule [updates itself](docs/UPDATES.md).

## Face unlock

It's off until you turn it on. In the tray menu, open Face Unlock and choose Use Face Unlock. It walks you through the
rest: confirm it's you, look at the camera, and turn your head slowly until the ring is full. Then lock the screen and
look at it.

You see the animation on the lock screen on a Mac. On Windows and Linux the lock screen just opens.

On a Mac it can also [answer `sudo` in Terminal](docs/FACE_UNLOCK.md#use-it-for-sudo-on-a-mac), after you click Allow.

It's a convenience, not a stronger lock. LiveCapsule turns away photos and screens where it can tell, but someone
determined, or someone who looks a lot like you, may get past it. Your password keeps working as before. There's more
about [how it works and how safe it is](docs/FACE_UNLOCK.md).

## More to read

| | |
| --- | --- |
| [Guide](docs/GUIDE.md) | Everything the pill does, and its options |
| [Face unlock](docs/FACE_UNLOCK.md) | Setting it up, and what each system asks for |
| [Installing](docs/INSTALL.md) | Step by step for Windows, Mac and Linux |
| [Updates](docs/UPDATES.md) | How LiveCapsule keeps itself up to date |
| [Building](docs/BUILDING.md) | Building it yourself, and making a release |
| [Architecture](docs/ARCHITECTURE.md) and [design](docs/DESIGN.md) | How it's made |

## Where the idea came from

The pill is inspired by the Dynamic Island on the MacBook Pro with the PROLED XDR Display. LiveCapsule
brings that style to the laptops that didn't get one. It's a separate project, and Apple has nothing to
do with it.

## License

© 2019 – 2026 The CipherOS Project. All Rights Reserved.

LiveCapsule is licensed under the CipherOS License 2.0. See [LICENSE](LICENSE).

The text in the app is set in Inter, which has its own license, the
[SIL Open Font License 1.1](assets/Inter-OFL.txt).
