<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

# Updates

From version 1.3.0 on, LiveCapsule updates itself. The pill tells you when there's a new version. Click it, or
choose Update Now in the tray menu, under Updates. It downloads the new version, checks it, swaps it in and starts again,
which takes a few seconds. A timer that's running ends when that happens, and the shelf forgets its files.

Want to know right now? Choose Check for Updates Now in the same menu. It always gives you an answer, even if you
switched the automatic check off.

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

## What happens on each system

| Installed as | What happens |
| --- | --- |
| Windows zip, Linux tarball | The executable is replaced where it is, on Windows with `capsule_signin.dll` |
| macOS app | `LiveCapsule.app` is replaced where it is |
| Debian or Ubuntu package | `pkexec apt-get install` with the new package, after you enter your password |
| Arch package, x86_64 | `pkexec pacman -U` with the new package, after you enter your password |
| Anything it may not change | The release's page opens |

## Permissions on a Mac

macOS remembers what you allowed for an app by who signed it. Up to version 1.4 every version looked like a
new app to it, so an update could quietly take away Accessibility, the camera, the calendars and the keychain, and
face unlock stopped working.

From version 1.5 on, every version is signed with the same certificate, and what you allowed stays. The update
to 1.5 itself is the last one that asks. LiveCapsule brings up the questions right after it starts:

1. Confirm that it's you, and let it use the keychain. That's where your face unlock password is. It asks twice.
2. Allow the camera, and the calendars if you use them.
3. Switch LiveCapsule on under Accessibility. If you see an older LiveCapsule in that list, you can remove it.

Your faces, your password and your settings stay. LiveCapsule only installs an update that is signed with the same
certificate as the version you have.

If a notification says that LiveCapsule was prevented from
modifying apps, allow it in System Settings, Privacy & Security, App Management, and try again.
