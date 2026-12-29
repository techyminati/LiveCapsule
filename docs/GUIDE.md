<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

# Using LiveCapsule

Everything the pill does, and how to change it. Face unlock has [a page of its own](FACE_UNLOCK.md), which also says how to
[use it for sudo on a Mac](FACE_UNLOCK.md#use-it-for-sudo-on-a-mac).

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
- Timers, which you start from the tray menu or the pill itself.
- Focus rounds, started the same way: 4 times 25 minutes with short breaks, or 2 times 50 with a longer one. They
  move on by themselves and tell you when it's time for a break.

It's a shelf for files too. Drag some onto the pill and it opens up and keeps them for you. Go to where you
need them, open the pill, and drag them out again. The files themselves never move, the shelf only remembers
where they are, and it forgets when you quit. There's room for five drops.

Nothing going on? Click the pill anyway. You get the time, the date and your battery, with buttons to start focus
rounds or a five minute timer, open the shelf, or mute the mic.

If two things are going on at once, the second one gets its own little circle next to the pill.

On a MacBook Air or MacBook Pro with a notch, the pill hides behind the notch and grows out of it. On everything else
it floats just under the top edge of the screen.

## Options

They're all in the tray menu, under Options.

- **Hide When Idle**: the pill only shows up when something is playing or going on, and disappears again
  after. Off by default.
- **Hide in Fullscreen**: the pill gets out of the way of fullscreen videos, games and slides. The one
  exception is a timer or focus round you started, which still tells you when it's done. On by default.
- **Open on Hover**: rest your pointer on the pill for a moment and it opens, no click needed. Everything else, like
  installing an update or muting the mic, still takes a click. Off by default.
- **Show Song Titles**: the title and artist when the song changes. On by default.
- **Show Downloads**: your browser's downloads. On by default.
- **Show Meetings**: reads your calendar. On by default. On a Mac, the system asks for your permission the
  first time. On Windows and Linux nothing happens until you choose Set Calendar Link and paste your
  calendar's private link into the text file that opens. Google Calendar calls it "Secret address in iCal
  format". Outlook gives you an ICS link when you publish a calendar.

If you have more than one screen, Show On lets you keep the pill on the main one or have it follow your
pointer.

## Updates

The tray menu has an Updates section. The first line says where you stand, like Up to Date or Version 1.6.0 Is
Available.

- **Check for Updates Now**: looks right away and tells you what it found. If there's a new version, you can install it
  from there.
- **Update Now**: installs the new version and starts again.
- **Check Automatically**: asks GitHub every few hours if there's a newer version, and tells you if there is. If you
  don't update, the pill mentions it again once a day. On by default.
- **Update Automatically**: installs a new version by itself when you're not busy. Off by default, and it needs
  Check Automatically.

There's more about how that works in [Updates](UPDATES.md).

## Calendar links on Windows and Linux

Choose Set Calendar Link in the tray menu, under Options. `calendar.txt` opens in your text editor. Put one private `https` or `webcal` link on each line and
save. The app notices the change within a minute, and reads the calendars again every ten minutes.

| System | File |
| --- | --- |
| Windows | `%APPDATA%\LiveCapsule\calendar.txt` |
| Linux | `~/.config/livecapsule/calendar.txt` |

Anyone who has such a link can read your calendar, so keep the file to yourself. On Linux only your own
account can read it.

## Good to know

- The version you're running is at the bottom of the tray menu, or run `livecapsule --version`.
- On Linux, a few things lean on tools you probably already have: `curl` for album covers, calendar links
  and updates, UPower for the battery, and `pactl` for volume and the mic.
- The app only goes online for album covers, your calendar links and the update check. You can turn the last
  two off under Options.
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
