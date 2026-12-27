<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

# Installing LiveCapsule

Each CI run and each release contains the files below. Check the file names against the
version you downloaded. `VERSION` is the version in `Cargo.toml`.

| Platform | File | Contents |
| --- | --- | --- |
| Linux x64 | `livecapsule-VERSION-linux-x64.tar.gz` | Binary, desktop entry, polkit policy, icon, licenses |
| Linux x64 | `livecapsule_VERSION_amd64.deb` | Debian or Ubuntu package |
| Linux arm64 | `livecapsule-VERSION-linux-arm64.tar.gz` | Binary, desktop entry, polkit policy, icon, licenses |
| Linux arm64 | `livecapsule_VERSION_arm64.deb` | Debian or Ubuntu package |
| Windows x64 | `livecapsule-VERSION-windows-x64.zip` | `livecapsule.exe`, `capsule_signin.dll`, README, licenses |
| Windows arm64 | `livecapsule-VERSION-windows-arm64.zip` | `livecapsule.exe`, `capsule_signin.dll`, README, licenses |
| macOS | `livecapsule-VERSION-macos-universal.dmg` | `LiveCapsule.app`, Intel and Apple silicon |
| macOS | `livecapsule-VERSION-macos-universal.zip` | The same app, for its own updates |
| Arch Linux x64 | `livecapsule-VERSION-1-x86_64.pkg.tar.zst` | Package for `pacman` |

Verify a download against `SHA256SUMS` from the same release:

```sh
sha256sum -c SHA256SUMS --ignore-missing
```

## Windows

1. Unzip the archive. Keep `capsule_signin.dll` next to `livecapsule.exe`: the face unlock installs it for the lock
   screen, and nothing uses it before that.
2. Run `livecapsule.exe`. The build is not signed with a paid certificate, so SmartScreen may
   warn you. Choose More info, then Run anyway.

The Windows build reads media through the system media transport controls, which requires
Windows 10 version 1809 or later.

## macOS

1. Open the disk image and drag LiveCapsule to Applications. From there it can update itself, which it cannot
   from the disk image. Eject the image afterwards.
2. Open it from Applications. The app is ad-hoc signed, not notarized, so Gatekeeper blocks the first open. Control-click
   the app and choose Open, or open System Settings, Privacy & Security, and allow it.
   On some macOS versions you may need to run `xattr -dr com.apple.quarantine /Applications/LiveCapsule.app` in
   Terminal first.

LiveCapsule is an accessory app (`LSUIElement`). It has no Dock icon; use the island and its
tray menu. Timers start from the tray menu, under Start Timer. The minimum version is macOS 10.15.

Show Meetings needs access to your calendars. macOS asks the first time the app runs. If you said no,
change it in System Settings, Privacy & Security, Calendars. macOS may ask again after an update, because
the app is ad-hoc signed.

## Linux, Debian and Ubuntu

```sh
sudo apt install ./livecapsule_VERSION_amd64.deb
```

Use `arm64` in the name on arm64 machines. The package depends on `libc6` and recommends `curl`
(album art, calendar links, and the update check), `upower` (battery), `pulseaudio-utils` (volume, output
device, and the microphone and its mute), `pipewire-bin` (cameras used through PipeWire), `xdg-utils` (opening links),
`pkexec` (updates and the face unlock), and `zenity` or `kdialog` (the questions of the face unlock).
`apt` installs the recommended packages unless you pass
`--no-install-recommends`.

The package installs:

- `/usr/bin/livecapsule`
- `/usr/share/applications/livecapsule.desktop`
- `/usr/share/icons/hicolor/1024x1024/apps/livecapsule.png`
- `/usr/share/polkit-1/actions/org.cipheros.livecapsule.policy`
- `/usr/share/doc/livecapsule/` with the CipherOS License 2.0 and the Inter font license

## Linux, other distributions

Extract the tarball and run the binary:

```sh
tar -xzf livecapsule-VERSION-linux-x64.tar.gz
./livecapsule-VERSION-linux-x64/livecapsule
```

Copy `livecapsule` to a directory on your `PATH`, for example `~/.local/bin`, to run it from
anywhere. Install `curl` and `upower` through your package manager for album art and battery,
`pactl` for volume, output device, and microphone, and `pw-dump` for cameras used through PipeWire. For the face
unlock, install `zenity` or `kdialog`, and copy the policy, so that polkit says what it asks for:

```sh
sudo cp org.cipheros.livecapsule.policy /usr/share/polkit-1/actions/
```

## Arch Linux

Download the `x86_64` package and install it:

```sh
sudo pacman -U livecapsule-VERSION-1-x86_64.pkg.tar.zst
```

On `aarch64`, or to build it yourself, use a checkout of the repository:

```sh
git clone <repository URL> livecapsule
cd livecapsule/packaging/arch
makepkg -si
```

`makepkg` needs the `cargo` package listed in makedepends. It writes its work into
`packaging/arch/src` and `packaging/arch/pkg`, and the build uses the repository's `target`
directory. Remove those directories when you are done.
The package supports `x86_64` and `aarch64`. CI builds the `x86_64` package.

## After installing

- [Using LiveCapsule](GUIDE.md): what the pill does, its options, and calendar links
- [Face unlock](FACE_UNLOCK.md): setting it up, and what each system asks for
- [Updates](UPDATES.md)

Before you delete LiveCapsule from a Windows laptop, choose Reset Face Unlock if you used it. That takes its part out of
the lock screen again.

## Licenses

The CipherOS License 2.0, for LiveCapsule, is in `LICENSE`. The Inter font is under the SIL Open Font License
1.1, in `Inter-OFL.txt`. Both files are included in every package.
