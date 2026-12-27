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
have, and your face never leaves your computer. [Here's how it works](#face-unlock).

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

## What it shows

- The song you're playing, with its cover, progress, and play, pause and skip buttons. You can drag the
  progress bar. Any player that shows up in your system's own media controls will work. When the song
  changes, the pill shows the title and artist for a few seconds.
- Your battery when you plug in, unplug, run low or finish charging.
- The volume while you change it.
- Headphones and speakers when they connect, with their battery if they report one.
- Your next meeting, from ten minutes before it starts, with a Join button if it has a video call.
- Your browser's downloads while they run. When one is done, click the pill to open it. Programs, archives and
  anything else that isn't a plain document only get shown in their folder.
- An orange dot when something is using the mic, and a green one for the camera. Click the dot to mute
  the mic for every app at once, and again to unmute it. While it's muted you see a red crossed out mic.
- Timers, which you start from the tray menu.
- Focus rounds, also in the tray menu: 4 times 25 minutes with short breaks, or 2 times 50 with a longer one. They
  move on by themselves and tell you when it's time for a break.

It's a shelf for files too. Drag some onto the pill and it opens up and keeps them for you. Go to where you
need them, open the pill, and drag them out again. The files themselves never move, the shelf only remembers
where they are, and it forgets when you quit. There's room for five drops.

If two things are going on at once, the second one gets its own little circle next to the pill.

On a MacBook Air with a notch, the pill hides behind the notch and grows out of it. On everything else
it floats just under the top edge of the screen.

## Face unlock

Look at your laptop and it unlocks. It works with the webcam you already have, and it's off until you turn it on.

To set it up, choose Use Face Unlock in the tray menu, under Face Unlock. It walks you through the rest: confirm
it's you, look at the camera and turn your head slowly until the ring is full, then allow what your system asks for.
After that, lock the screen and look at it.

| | Lock screen | What it asks for |
| --- | --- | --- |
| Mac | The pill opens on the lock screen, scans, and types your password for you | Camera, Accessibility, your login password |
| Windows | A small sign-in part hands your password to Windows. The animation plays once you're in | Camera, an administrator once, your login password |
| Linux | It tells your desktop to unlock. Works on GNOME, KDE Plasma, Cinnamon, Xfce and MATE | The camera and your password once |

In the same menu you can add more faces, pick the camera, choose when it scans and how picky it is, and switch the
sound and haptics. The animation is small, as in the picture at the top. Under Animation you can make it bigger or turn
it off. If you don't use face unlock for 30 days it switches itself off until you confirm that it's you, and Turn Off
If Unused For changes that. If it's dark, it can light up the edges of your screen so the camera sees you (on a Mac).
You can also have it work only on Wi-Fi networks and at places you trust.

A few honest words about it:

- **It's a convenience, not a stronger lock.** A webcam sees a flat picture. LiveCapsule looks for signs of a photo or a
  screen and turns those away, but someone determined, or someone who looks a lot like you, may get past it. If that
  worries you, set Spoof Check to Heavy, or leave it off.
- Your face never leaves your computer. No pictures are saved, only a list of numbers made from them, and that is
  encrypted. So is your password. On Linux no password is saved at all.
- Each time LiveCapsule starts, you confirm once that it's you, with Touch ID, Windows Hello or your password.
- Your password, PIN and fingerprint keep working as before. After a restart of the computer you always need those first.
- With face unlock on, updates don't install by themselves. You get the reminder and decide.

## Options

They're all in the tray menu, under Options.

- **Hide When Idle**: the pill only shows up when something is playing or going on, and disappears again
  after. Off by default.
- **Hide in Fullscreen**: the pill gets out of the way of fullscreen videos, games and slides. The one
  exception is a timer or focus round you started, which still tells you when it's done. On by default.
- **Show Song Titles**: the title and artist when the song changes. On by default.
- **Show Downloads**: your browser's downloads. On by default.
- **Show Meetings**: reads your calendar. On by default. On a Mac, the system asks for your permission the
  first time. On Windows and Linux nothing happens until you choose Set Calendar Link and paste your
  calendar's private link into the text file that opens. Google Calendar calls it "Secret address in iCal
  format". Outlook gives you an ICS link when you publish a calendar.
- **Check for Updates**: asks GitHub every few hours if there's a newer version, and tells you if there is. If you
  don't update, the pill mentions it again once a day. On by default.
- **Update Automatically**: installs a new version by itself when you're not busy. Off by default, and it needs
  Check for Updates.

If you have more than one screen, Show On lets you keep the pill on the main one or have it follow your
pointer.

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

There's more detail in the [install guide](docs/INSTALL.md).

## Updates

From version 1.3.0 on, LiveCapsule updates itself. The pill tells you when there's a new version. Click it, or
choose Update Now in the tray menu. It downloads the new version, checks it, swaps it in and starts again,
which takes a few seconds. A timer that's running ends when that happens, and the shelf forgets its files.

If you miss the notice, it comes back once a day, at a random time between 10 in the morning and 8 in the
evening. If your laptop was asleep or LiveCapsule wasn't running then, you see it a few minutes after it's
back. It waits while a fullscreen app has the screen.

With Update Automatically on, you don't have to click anything. It waits until there's no timer, the shelf is
empty, nothing is downloading, no meeting is about to start or has just started, and no card is open, then
installs the new version and starts again. If that fails, it tries again the next day, and you get the
reminder in the meantime. It never opens a web page by itself. It can't do this for the Debian and Arch
packages, which need your password, or where the app can't replace itself, so there you get the reminder.

If you installed the Debian or Arch package, your system asks for your password, because the package manager
does the installing. If the app sits somewhere it can't change, like on the disk image, you get the download page
instead. When something goes wrong, the version you have stays as it is.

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
and commit both. Then push a tag with the same number, like `v1.2.0`. GitHub builds everything and
publishes the release. The changelog is the list of commits since the last version, so write commit titles
that make sense to people. To see it first, run `scripts/changelog.sh v1.2.0` once you've made the tag.

## Good to know

- The version you're running is at the bottom of the tray menu, or run `livecapsule --version`.
- On Linux, a few things lean on tools you probably already have: `curl` for album covers, calendar links
  and updates, UPower for the battery, and `pactl` for volume and the mic.
- The app only goes online for album covers, your calendar links and the update check. You can turn the last
  two off under Options.
- Before you delete LiveCapsule from a Windows laptop, choose Reset Face Unlock. That takes its part out of the
  lock screen again.
- Windows and Linux browsers don't say how big a download is, so there you see how much has arrived
  and not a percentage.
- With Hide When Idle on, there's no pill to drop files on while nothing is going on. Use Open Shelf in the tray menu.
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
