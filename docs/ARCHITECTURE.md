<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

# Architecture

```text
crates/capsule-core       shared types and the MediaController trait; no platform code
crates/capsule-platform   media sessions and battery, one module per OS
src-tauri                 window shell: placement, click-through, tray, settings, event bridge
ui                        the island itself: TypeScript, no framework
```

Data flows one way. A platform thread sends `PlatformEvent`s over a channel, the shell keeps the
latest snapshot and emits it to the UI, and the UI sends `MediaCommand`s back. The wire format is
defined in `crates/capsule-core/src/lib.rs` and mirrored in `ui/src/contract.ts`.

## Platform support

| | Media | Battery | Always on top |
| --- | --- | --- | --- |
| Windows 10 1809+ (x64, arm64) | Global System Media Transport Controls | `GetSystemPowerStatus` | topmost tool window |
| Linux (x64, arm64) | MPRIS over D-Bus | UPower over D-Bus | layer-shell on Wayland, dock window on X11 |
| macOS 10.15+ (Intel, Apple silicon) | MediaRemote through `osascript` | `pmset` | status-level window on all Spaces |

GNOME on Wayland has no layer-shell, so the app runs through XWayland there.

## The window

The window is a fixed 420 x 240 transparent rectangle. Only the shape inside it animates, because
resizing a native window every frame tears on every platform. The UI reports the island's current
rectangle with `set_hit_region`, and everything outside it passes clicks through:

- macOS and Windows: the shell compares the pointer to the region and toggles cursor pass-through.
- Linux: the region becomes the window's input shape.
