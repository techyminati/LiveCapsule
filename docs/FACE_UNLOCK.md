<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

# Face unlock

<p align="center"><img src="pictures/face-unlock.webp" width="720" alt="The pill on the lock screen: it finds a face, the padlock opens, and a check mark draws itself"></p>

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
sound and haptics. The animation is small, as in the picture above. Under Animation you can make it bigger or turn
it off. If you don't use face unlock for 30 days it switches itself off until you confirm that it's you, and Turn Off
If Unused For changes that. If it's dark, it can light up the edges of your screen so the camera sees you (on a Mac).
You can also have it work only on Wi-Fi networks and at places you trust.

If it doesn't work, open the Face Unlock menu. Its first line says what is missing.

## How safe is it?

- **It's a convenience, not a stronger lock.** A webcam sees a flat picture. LiveCapsule looks for signs of a photo or a
  screen and turns those away, but someone determined, or someone who looks a lot like you, may get past it. If that
  worries you, set Spoof Check to Heavy, or leave it off.
- Your face never leaves your computer. No pictures are saved, only a list of numbers made from them, and that is
  encrypted. So is your password. On Linux no password is saved at all.
- You confirm that it's you, with Touch ID, Windows Hello or your password, when you set face unlock up or switch it
  on, and again after 30 days without using it (or what you chose). Not at each start of LiveCapsule, so face unlock
  works right after you log in.
- That means logging in to your account is what protects the key to your faces and password. It is in your login
  keychain on a Mac, sealed for your account on Windows, and in your keyring, or a file only your account can read, on
  Linux. A computer that logs in by itself, without a password, opens it too.
- Your password, PIN and fingerprint keep working as before.
- With face unlock on, updates don't install by themselves. You get the reminder and decide.

## macOS

- **Camera**: asked for when you add a face. Change it in System Settings, Privacy & Security, Camera.
- **Accessibility**: needed to type your password on the lock screen. Switch LiveCapsule on in System Settings, Privacy
  & Security, Accessibility.
- **Input Monitoring**: only for scanning when you press the space bar.
- **Location Services**: only for trusted places, as macOS gives out the name of the Wi-Fi network only with it.

From version 1.5 on, updates keep all of this. The update from an older version asks once more, see
[Updates](UPDATES.md#permissions-on-a-mac). If something is missing when LiveCapsule starts, it asks for it right away, as
nobody can answer on the lock screen. The first line of the Face Unlock menu also says what's missing.

## Use it for sudo on a Mac

A command in Terminal that asks for your password can take your face instead. It's off until you turn it on: with face
unlock set up, choose Use for sudo in Terminal in the Face Unlock menu. macOS asks for an administrator once, to add a
small part to sudo.

After that, when you run something with `sudo`:

1. The island shows the command and asks "Allow sudo?". The camera is off.
2. Click Allow. Only then does LiveCapsule look for your face.
3. It recognizes you, and the command runs.

It always asks you to click Allow, because any program can call `sudo` while you happen to be sitting in front of the
camera. Read the command before you allow it. If you didn't start anything, click Use Password.

- To type your password as usual, press Return, type it and press Return, or click Use Password.
- If it doesn't recognize you, or you don't answer for 30 seconds, the terminal asks for your password.
- It does the same when LiveCapsule isn't running, the screen is locked, or you're not at a trusted place.
- It doesn't work over ssh, where you need your password.
- The pop-ups of macOS that ask for an administrator still need your password or Touch ID.

Before you delete the app, turn Use for sudo in Terminal off, or choose Reset Face Unlock.

To remove it by hand, keep this order. First delete the lines from `# LiveCapsule begin` to `# LiveCapsule end`, both
included, from `/etc/pam.d/sudo_local`. Only then delete
`/Library/PrivilegedHelperTools/com.techyminati.livecapsule.pam.so`. If the file is gone while the line is still there,
sudo may not start at all.

## Windows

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

## Linux

It works where the lock screen listens to logind: GNOME, KDE Plasma, Cinnamon, Xfce, and MATE. It does not work with
swaylock, hyprlock, i3lock, xscreensaver, or light-locker, and the menu says so. No password is saved. Your account has
to be allowed to use the camera, which is the case on most desktops; if not, add it to the `video` group.

## Where things are

| System | Faces | Key and password |
| --- | --- | --- |
| macOS | `~/Library/Application Support/LiveCapsule/face` | Your login keychain |
| Windows | `%APPDATA%\LiveCapsule\face` | `%LOCALAPPDATA%\LiveCapsule\face`, sealed for your account |
| Linux | `~/.config/livecapsule/face` | Your keyring, or without one a file in `~/.local/state/livecapsule` that only you can read |

The faces are encrypted, and useless without the key. Reset Face Unlock deletes all of it.
