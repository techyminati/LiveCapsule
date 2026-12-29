<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

# Architecture

LiveCapsule is one native Rust binary. It has no webview, no JavaScript, and no GTK.

```text
capsule-core      types and traits everyone agrees on: NowPlaying, Island, Canvas
capsule-platform  media, battery, calendar, updates  one module per OS
capsule-window    the transparent overlay window   one module per window system
capsule-shell     tray menu, settings, open at login, single instance
capsule-face      the face unlock: camera, recognition, liveness, vault, lock screen  one module per OS
capsule-signin    the Windows credential provider, a DLL for the lock screen
capsule-mediaremote  the macOS now-playing session, also built as a loadable library
capsule-draw      shapes, text, glyphs, artwork, waveform (tiny-skia, cosmic-text)
capsule-ui        presentation state, springs, scene
livecapsule       the binary: connects all of the above
```

`capsule-draw` and `capsule-ui` are identical on every OS and draw into a plain pixel buffer, so
the island looks the same everywhere and can be rendered to a PNG in tests.

## Platform support

| | Media | Battery | Window |
| --- | --- | --- | --- |
| Windows 10 1809+ (x64, arm64) | System media transport controls | `GetSystemPowerStatus` | Layered window |
| Linux (x64, arm64) | MPRIS over D-Bus | UPower over D-Bus | layer-shell on Wayland, ARGB window on X11 |
| macOS 10.15+ (Intel, Apple silicon) | MediaRemote | IOKit | Borderless `NSPanel` |

GNOME on Wayland has no layer-shell, so the X11 backend runs through XWayland there.

## The window

The window is a fixed 420 x 240 transparent rectangle. Only the shape inside it animates, because
resizing a native window every frame tears. Clicks outside `Island::hit_region` pass through.

## Fullscreen apps and displays

`Island::placement` tells the window which display to use and whether to look out for fullscreen apps. The
window only reports what it sees through `Island::set_covered`. The island decides whether to hide.

| | Fullscreen apps | Display with the pointer |
| --- | --- | --- |
| Windows | Foreground and location events | Looked up twice a second |
| macOS | Window list, on space and app changes | Followed with the pointer |
| X11 | Active window and its state | Looked up twice a second |
| wlroots (Sway, Hyprland) | Foreign toplevel protocol | Display of the focused window |
| KDE on Wayland | The compositor puts them above the island | Chosen by the compositor |
| GNOME on Wayland | X11 apps only | Only while over X11 apps |

## Files dragged on and off

The window reports files that are dragged over the island through `Island::files`, and only local ones. After
each movement with the button down it asks `Island::take_drag` whether the press has become a drag off the
shelf. Such a drag offers copies only, so no app can move or delete the original.

| | Mechanism |
| --- | --- |
| Windows | OLE drag and drop, with the shell's own data object |
| macOS | `NSDraggingDestination` and `NSDraggingSource` |
| X11 | XDND version 5 |
| Wayland | `wl_data_device`, version 3 for dragging out |

The shelf keeps paths in memory and nothing else. A click opens a file only if its type is on a short list of
documents, pictures, sound and video in `capsule-ui/src/files.rs`. Everything else is shown in its folder.

## Downloads

| | Source | Size known |
| --- | --- | --- |
| macOS | The `NSProgress` that browsers publish for Finder. The folder is never read, so macOS asks for no permission | Yes |
| Windows, Linux | Partial files in the Downloads folder (`.crdownload`, `.part` and so on), with change notifications | No |

## Muting the microphone

The system's own mute of the default input, so it holds for every app: Core Audio on Windows and macOS, and
`pactl` on Linux. A Mac microphone without a mute has its input volume set to zero, and back. The island shows a
change only after the system reports it. Quitting leaves the microphone as it is.

## Face unlock

`capsule-face` does it all, on one thread of its own (`engine.rs`). Nothing else calls `Lock::unlock`. Until someone
turns it on or adds a face, none of it runs: no thread, no camera, no key.

1. The system reports that the screen was locked or woke up (`lock.rs`). Any program can fake such a report, so it only
   starts a scan. Whether the screen is locked is asked of the system itself, again right before the unlock.
2. `camera.rs` opens the webcam, and `vision.rs` finds the face in each picture, straightens it, and turns it into an
   embedding: a list of numbers that is close to another one of the same person.
3. `liveness/` watches the same pictures for the outline of a phone or tablet around the face and for the flat glare
   of glass. Either one ends the scan. With Heavy it also waits for a sign of life: a blink, a turned head, or depth
   when the head moves.
4. The camera goes off, the vault gives out the password, and the lock takes it. It is used once per lock, so that a
   wrong one cannot lock the account.

| | Unlocks with | Key |
| --- | --- | --- |
| macOS | The password, typed as key events that go to `loginwindow` alone | Keychain, after Touch ID or the password |
| Windows | The password, over a pipe that only SYSTEM can open, to `capsule-signin` in LogonUI | DPAPI, after Windows Hello or the password |
| Linux | `UnlockSession` of logind, no password | Secret Service or a private file, after polkit |

The faces and the password are encrypted with a key that is in memory only while the vault is open. The person proves
who they are when the face unlock is set up or switched on, and again after the chosen number of days without an unlock.
The time of the last use is kept next to the faces, sealed with that key, so a start of the app within those days opens
the vault without asking. A computer that logs in by itself therefore opens it too. Pictures are never written down, and
nothing about a face is logged.

`places.rs` can limit it to trusted Wi-Fi networks and locations. While it does not know where it is, such as right
after waking up, it does not unlock.

The pill shows up on the lock screen on macOS only, in a space above it, and only while the face unlock has something to
show there: never a song or a meeting. Windows and Linux do not let a window do that, so there the animation plays on
the desktop once it is unlocked.

On macOS `sudo` can be answered too, if the person turns it on. A small module in `/etc/pam.d/sudo_local`, written in C
because `sudo` is arm64e, asks the running app over a Unix socket in the person's own folder. It never says yes itself:
it gets the password back and OpenDirectory checks it, so a program that pretends to be the app gains nothing. The app
answers only `/usr/bin/sudo` running as root, shows the command on the island, and turns the camera on only after a click
on Allow. Every failure, a 30 second wait or a press of Return ends in the ordinary password prompt. Passwords are wiped
from memory on both sides and never logged.

Other programs of the same account can read the screen and press keys already, so they are not what this guards
against. Someone at the keyboard is, and so is a copy of the disk.

## Going online

Album covers, calendar links, and the update check use the system's `curl`, over `https` only. The calendar
and the update check can be switched off in the tray menu. The update check reads where GitHub's "latest release" page leads.
Links found in calendar events open only if they are `https` and on a list of known video call services.

## Updating itself

When someone clicks Update, or unasked with Update Automatically, `capsule-platform/src/updates/install.rs`:

1. Downloads the release's file for this system and `SHA256SUMS`, next to what it will replace.
2. Compares the checksum. It guards against a damaged download. Trust in where the file comes from rests on
   `https` and the GitHub account. On macOS the new app also has to meet the running one's designated requirement,
   which names the bundle id and our certificate. That is also what macOS ties permissions and keychain items to.
3. Unpacks the archive with the system's own tool, and runs the new executable with `--version`. One that does not
   start here, or is another version, ends the update.
4. Renames the running copy out of the way and the new one into its place, and back if that fails. On Windows
   `capsule_signin.dll` follows it. A packaged app is
   replaced by `apt-get` or `pacman` through `pkexec`.
5. Starts the new copy with `--updated`, which waits up to 15 s for the old one's lock. On Linux the new program
   takes over the process, because systemd would stop a child together with its parent.

CI goes through steps 1 to 4 on every system with a version that is already published.

### Reminding, and updating unasked

`capsule-shell/src/reminder.rs` decides both from the time, a random number, and `update.json`, which holds when
the version was last spoken of, when to speak of it next, and the last attempt to install one. It lives in the
state folder, not with the settings: `~/Library/Application Support/LiveCapsule`, `%LOCALAPPDATA%\LiveCapsule`,
or `~/.local/state/livecapsule`. The app looks again after each event, and `capsule-platform/src/alarm.rs` wakes
it at the planned moment: the battery watch on Windows and macOS compares the clock every two seconds as it
already runs, and Linux sets a `timerfd` on the wall clock. Both notice a moment that passed while the computer
slept.

Unasked, a version is installed only if this copy can replace itself without a password, at most once a day for
each version, and when a restart would lose nothing. With the face unlock on it never is, because the person has to
prove who they are after each start. If something starts while it downloads, the restart waits.
Nothing opens when it fails.

## Idle cost

The app runs all day on a battery. Backends react to events instead of polling where the OS allows
it, and windows draw nothing while `Island::next_frame` is `Idle`.

## Media on macOS

macOS 15.4 and later answer MediaRemote requests only from Apple's own binaries. There, the app
starts `/usr/bin/perl`, which loads `libcapsule_mediaremote.dylib` and exchanges JSON lines with the
app over pipes. Older systems call the same code in-process. The helper exits when the app does.
