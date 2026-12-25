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

## Going online

Album covers, calendar links, and the update check use the system's `curl`, over `https` only. The calendar
and the update check start switched off. The update check reads where GitHub's "latest release" page leads.
Links found in calendar events open only if they are `https` and on a list of known video call services.

## Idle cost

The app runs all day on a battery. Backends react to events instead of polling where the OS allows
it, and windows draw nothing while `Island::next_frame` is `Idle`.

## Media on macOS

macOS 15.4 and later answer MediaRemote requests only from Apple's own binaries. There, the app
starts `/usr/bin/perl`, which loads `libcapsule_mediaremote.dylib` and exchanges JSON lines with the
app over pipes. Older systems call the same code in-process. The helper exits when the app does.
