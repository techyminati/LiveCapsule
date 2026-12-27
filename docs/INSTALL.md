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
| Arch Linux | `livecapsule-VERSION-1-ARCH.pkg.tar.zst` | Built from the checkout, see below |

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

The Arch package is built from a checkout of the repository. It is not a binary download.

```sh
git clone <repository URL> livecapsule
cd livecapsule/packaging/arch
makepkg -si
```

`makepkg` needs the `cargo` package listed in makedepends. It writes its work into
`packaging/arch/src` and `packaging/arch/pkg`, and the build uses the repository's `target`
directory. Remove those directories when you are done.
The package supports `x86_64` and `aarch64`. CI builds the `x86_64` package.

## Face unlock

Choose Face Unlock, Use Face Unlock in the tray menu and follow the steps. The first line of that menu says what is
missing when it does not work.

### macOS

- **Camera**: asked for when you add a face. Change it in System Settings, Privacy & Security, Camera.
- **Accessibility**: needed to type your password on the lock screen. Switch LiveCapsule on in System Settings, Privacy
  & Security, Accessibility.
- **Input Monitoring**: only for scanning when you press the space bar.
- **Location Services**: only for trusted places, as macOS gives out the name of the Wi-Fi network only with it.

The app is ad-hoc signed, so to macOS each version is a new app. After an update you may have to switch Accessibility off
and on again, and allow the keychain once more.

### Windows

Windows asks for an administrator once. LiveCapsule then copies `capsule_signin.dll` to `C:\Program Files\LiveCapsule`
and registers it as a credential provider. It shows itself only at the moment your face was recognized. Your password,
PIN, and Windows Hello stay as they are.

Before you delete the app, choose Reset Face Unlock, which removes all of it. If you deleted it already, or the lock
screen ever misbehaves, sign in with your password or PIN and run this in a terminal as administrator. It also works in
Safe Mode:

```bat
reg delete "HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\Credential Providers\{E236B83F-584D-4D1A-A9BF-24884A876579}" /f
reg delete "HKLM\SOFTWARE\Classes\CLSID\{E236B83F-584D-4D1A-A9BF-24884A876579}" /f
reg delete "HKLM\SOFTWARE\LiveCapsule" /f
```

Then restart and delete `C:\Program Files\LiveCapsule`.

### Linux

It works where the lock screen listens to logind: GNOME, KDE Plasma, Cinnamon, Xfce, and MATE. It does not work with
swaylock, hyprlock, i3lock, xscreensaver, or light-locker, and the menu says so. No password is saved. Your account has
to be allowed to use the camera, which is the case on most desktops; if not, add it to the `video` group.

### Where things are

| System | Faces | Key and password |
| --- | --- | --- |
| macOS | `~/Library/Application Support/LiveCapsule/face` | Your login keychain |
| Windows | `%APPDATA%\LiveCapsule\face` | `%LOCALAPPDATA%\LiveCapsule\face`, sealed for your account |
| Linux | `~/.config/livecapsule/face` | Your keyring, or without one a file in `~/.local/state/livecapsule` that only you can read |

The faces are encrypted, and useless without the key. Reset Face Unlock deletes all of it.

## Calendar links on Windows and Linux

Choose Set Calendar Link in the tray menu, under Options. `calendar.txt` opens in your text editor. Put one private `https` or `webcal` link on each line and
save. The app notices the change within a minute, and reads the calendars again every ten minutes.

| System | File |
| --- | --- |
| Windows | `%APPDATA%\LiveCapsule\calendar.txt` |
| Linux | `~/.config/livecapsule/calendar.txt` |

Anyone who has such a link can read your calendar, so keep the file to yourself. On Linux only your own
account can read it.

## Updating from the app

Update Now in the tray menu installs the newest release, from version 1.3.0 on. With Options, Update
Automatically on, that happens without a click, once nothing is going on that a restart would lose. It is off by
default. It does not work for the Debian and Arch packages, which ask for a password, or for a copy that cannot
be changed where it is. Those remind you once a day. So does every copy with the face unlock on, because you have to
confirm that it's you after each start.

| Installed as | What happens |
| --- | --- |
| Windows zip, Linux tarball | The executable is replaced where it is, on Windows with `capsule_signin.dll` |
| macOS app | `LiveCapsule.app` is replaced where it is |
| Debian or Ubuntu package | `pkexec apt-get install` with the new package, after you enter your password |
| Arch package, x86_64 | `pkexec pacman -U` with the new package, after you enter your password |
| Anything it may not change | The release's page opens |

macOS can ask again for your calendars after an update. If a notification says that LiveCapsule was prevented from
modifying apps, allow it in System Settings, Privacy & Security, App Management, and try again.

## Licenses

The CipherOS License 2.0, for LiveCapsule, is in `LICENSE`. The Inter font is under the SIL Open Font License
1.1, in `Inter-OFL.txt`. Both files are included in every package.

## Building the packages yourself

Build the binary first:

```sh
cargo build --release --locked -p livecapsule
```

On macOS, build the media library as well:

```sh
cargo build --release --locked -p capsule-mediaremote
```

Then run the package script for your system. The last two values are the version and the output folder:

```sh
scripts/bundle-macos.sh target/release/livecapsule \
    target/release/libcapsule_mediaremote.dylib 1.3.0 dist
scripts/bundle-dmg.sh dist/LiveCapsule.app 1.3.0 dist
scripts/bundle-deb.sh target/release/livecapsule amd64 1.3.0 dist
```

The first two must run on macOS. They use `PlistBuddy`, `plutil`, `codesign` and `hdiutil`. `bundle-deb.sh`
needs `dpkg-deb`.
