<!--
  SPDX-License-Identifier: LicenseRef-CipherOS-2.0
  © 2019 – 2026 The CipherOS Project. All Rights Reserved.
  Licensed under the CipherOS License 2.0. See the LICENSE file.
-->

# Design specification

LiveCapsule is a floating black capsule at the top center of the screen. It is a complete
pill with desktop visible on every side, never a notch attached to the bezel, unless the Mac has a real one.

All values are logical pixels. The idle, compact, and music shapes were measured from the reference photos. The
rest follows Apple's Human Interface Guidelines for Live Activities at this island's width.

## Presentations

| | Idle | Compact | Expanded |
| --- | --- | --- | --- |
| Size | 58 x 30 | 118 x 30 | 309 x 164 |
| Corner radius | 15 (capsule) | 15 (capsule) | 33, continuous (superellipse-like) |
| Shown when | Nothing is playing | A media session exists | The person clicks the compact pill |

- Top gap: 6 from the screen edge in every presentation. The island grows down and out from its top center.
- Fill: `#000`, opaque. No border, blur, glass, or gradient.
- Shadow: idle and compact have none. Expanded: `0 10px 28px rgba(0,0,0,.35)`, faded in with the expansion.
- On a dark desktop a 0.5 px key line keeps the edge visible. It is `rgba(255,255,255,.08)`, or 24% of the
  color of what the island shows: the artwork's accent, the timer's orange, blue for a download.

## Hide When Idle

Off by default. When it is on, the idle pill shrinks away completely and stops taking clicks. The island comes
back for music, alerts, timers, and the microphone or camera dot. Paused music stays for 10 seconds, counted
from when the pointer leaves, so that it can be resumed.

## Hide in Fullscreen

On by default. While another app is fullscreen on the island's display, the island shrinks away as above,
whatever is going on. Only the end of a timer or a focus round still shows, because someone asked to be told. Maximized windows do
not count.

## Displays with a camera housing

| Mac | Island |
| --- | --- |
| No housing | Floats 6 below the bezel, as above |
| MacBook Air or MacBook Pro with a housing | Idle hides behind it. Compact is as tall as the housing and 40 wider on each side, artwork left and waveform right. The card opens from the top edge with its content moved below the housing |
| Any other Mac with a housing | Floats 6 below the housing, because a pill any higher would be behind the camera |

The housing's size comes from the system. The lens is not drawn on an island that has a real one.

## Compact

- Artwork: 18 x 18, radius 4.5, 10 from the left edge, vertically centered.
- Waveform: 15 x 12, 10.5 from the right edge, vertically centered. Six round-capped bars, 1.6 wide,
  1.0 gap. Resting heights `4 8 12 12 8 4` form a diamond. Colored with the artwork's accent.
- Lens at x = 73.

## Expanded

Coordinates are from the card's top-left corner.

| Element | Geometry | Style |
| --- | --- | --- |
| Artwork | 17, 17, 54 x 54, radius 10 | cover fit |
| Title | left 82, center y 45.5, max right 258 | 14.5 px / 700, `#fff`, tracking -0.01em |
| Artist | left 82, center y 63 | 14.5 px / 400, `#8e8e93` |
| Waveform | 269, center y 44, 18 x 12 | accent color, 6 bars |
| Elapsed | left 17, center y 92 | 11.5 px / 500, tabular, `#98989d` |
| Progress | left 51, right 58, center y 92, 5.5 tall, full radius | track `rgba(255,255,255,.12)`, fill `#808080` |
| Remaining | right 19, center y 92 | as elapsed, prefixed with U+2212 minus |
| Previous | center 73, 131 | 30 x 17 glyph, `#dcdcdc` |
| Play / Pause | center 154, 131 | 22 x 30 glyph, `#dcdcdc` |
| Next | center 235, 131 | 30 x 17 glyph, `#dcdcdc` |
| Lens | center 168, 19 | |

- Transport hit areas are at least 44 x 40. Hover: glyph goes to `#fff` on a round 48 px highlight, white at 10%.
  Press: scale .88, highlight at 18%.
- Play and pause replace each other like SF Symbols do: the old one shrinks and fades as the new one grows, 220 ms.
- Progress grows to 8 tall on hover, fill goes to `#fff`, and dragging scrubs when `canSeek`.
- Long titles fade out at the right edge and scroll once on expand. They are never cut with an ellipsis.
- Missing duration: hide the times, show a full-width dim track. Missing artwork: a dark
  gray tile with a music note.

## Pictures

Things you own look like things: headphones, earbuds, a speaker, a folder, a page, the shelf's tray, a calendar
page, and the cover of a song without one are small shaded pictures in `capsule-draw/assets/pictures`, 192 px
WebP without loss, lit from above. Controls and states stay flat glyphs drawn in code, in one color, so they
read as something to press or a value. The calendar page has the day of the meeting drawn on it.

## Lens

A faint 7 px radial dot, `#1b2440` center fading to black, as in the photos. Purely decorative:
it is hidden from assistive technology and can be turned off from the tray menu.

## Song titles

When another song starts, the compact pill widens for 3 s: title in white 12.5 px / 600, artist in `#8e8e93`,
between the artwork and the waveform. It is as wide as the text needs, up to 300, and long text fades out.
Beside a housing the title is on the left and the artist on the right. What was playing when the app started
is not news, and neither is a song that starts paused.

## Short cards

The timer's and the meeting's cards are capsules, 309 x 72 with radius 36. Apple's shortest expanded island is 84 pt tall and
371 pt wide, which is the same shape. Everything round in them is concentric with the ends: the 44 px buttons
have their centers at 36 and 90, 14 from the edge, and Join sits 18 from the other one.

## Meetings

- **Alert**: 6 s, ten minutes before the start and again at the start. A calendar page with the day on it, the title,
  and "in 10 min" or "Now".
- **Compact**: when there is no music and no timer, the page on the left and "8m" or "Now" on the right,
  until five minutes after the start.
- **Card**: a short card with the title, when it starts, and a green Join button (`#30d158`, black text) if the event
  has a link to a known video call service. Joining puts the meeting away.

## Priorities

One presentation at a time, as on iPhone. An expanded card stays until it is dismissed. Otherwise a brief
alert wins, then ongoing activities: music, a timer or focus round, a meeting, downloads, the shelf. The first gets
the pill. The second gets a separate 30 px circle, 6 to the right of it (the minimal presentation). It splits off with the
same spring, and clicking it opens what it stands for. A meeting never goes there: it has its alerts, and says
little without its minutes.

| In the circle | |
| --- | --- |
| Timer, focus | A 24 px ring with the minutes left inside, 11 px / 600, or the seconds in the last minute |
| Download | The same ring in blue around an arrow |
| Shelf | A tray |

## Downloads

- **Compact**: a ring in `#0a84ff` that fills around an arrow, and the percentage on the right. Without a known size the ring is
  closed and the amount stands on the right, such as "45 MB".
- **Clicked**: the name and the percentage for 2.6 s.
- **Done**: a check mark, the name, and "Open" or "Show" in blue for 5 s, which says what a click does. Only documents,
  pictures, sound and video open. Anything else is shown in its folder.

## File shelf

- **Dropping**: files held over the island open the card, 309 x 92, radius 33. An empty shelf shows an inset container,
  10 from the edge with the radius to match, saying "Drop Files Here". Otherwise the next free place lights up.
- **Places**: five, 47 px each, 57 apart. A document is a white page with its type on it, a folder is a blue folder, and
  files dropped together are a pile. Names are 11 px / 500 in `#98989d` and fade out when long.
- **Taking**: a press that travels 4 px drags the files out as copies. They leave the shelf once another app has
  taken them. A click opens a document. Under the pointer a 20 px button at the corner takes a stack off.
- **Closing**: 1.6 s after a drop, or when the pointer leaves. Opened from the menu it waits 20 s for the pointer.
- **Compact**: a tray and the number of files. A sixth drop says "Shelf Full".

## Sound, privacy, and timers

- **Volume**: on change, 190 x 30 for 1.4 s after the last change. A speaker glyph on the left (waves follow
  the level, a slash when muted) and a 90 x 5.5 level bar on the right, white on `rgba(255,255,255,.12)`,
  gray while muted. The bar follows the value with a short spring, not in jumps. The first reading never alerts.
- **Output connected**: when the output changes to headphones or a wireless device, for 2.6 s: a picture of
  headphones, earbuds or a speaker, the device name (fades out if long), and "Connected" in `#8e8e93`, or the battery if the
  device reports one, red at 20% and below. A reading that comes late joins the alert. Going back to the built-in
  speakers shows nothing. The pill widens up to 250 for the name; beside a housing a name that does not fit is
  left out. Volume alerts wait 800 ms after a change of output, because the new device brings its own level.
- **Unplugged**: "On Battery" with the percentage in white, 2.2 s. **Fully charged**: once, on reaching 100%
  while plugged in, "Fully Charged" in `#30d158`.
- **Microphone and camera**: a steady 5 px dot at the right end of the pill, inside the shape, orange `#ff9f0a` for the
  microphone and green `#30d158` for the camera (green wins when both are on, as on iPhone). It is
  present in every presentation and does not widen the pill, except when idle behind a camera housing, where the
  pill reaches out 16 on each side to show it. On expand it sits at the top right of the card.
- **Muting**: while the microphone is in use, the last 28 px of the pill mute it, or all of an idle pill. Under the
  pointer the dot turns into a microphone, so the button shows itself. Muted, it stays one, crossed out in
  `#ff453a`. Each change says "Muted" or "On" for 1.4 s, wherever it was made. The first reading does not.
- **Timer**: compact shows an 18 px countdown ring on the left, concentric with the pill's end, and the remaining time on the right in `#ff9f0a`,
  12.5 px / 600, tabular. The short card has pause or resume and cancel as 44 px round buttons on the left
  (`#4a2f05` with an orange glyph, `#333336` with a white glyph), "Timer" and the time at 34 px / 400 in orange on
  the right. When it ends, "Timer Done" pulses for 6 s or until clicked. It makes no sound. Beside a housing the
  compact timer is 52 wider on each side, plus 9 for hours.
- **Focus**: a timer that goes on by itself, 4 x 25 minutes with 5 minute breaks or 2 x 50 with 10. Focus is
  `#7d7aff` and a break `#30d158`; the buttons and the key line follow. The card adds "2 of 4" above the word
  "Focus". Between rounds "Break Time" and "Focus Time" pulse for 6 s, and "Focus Done" ends it. There is no
  break after the last round.

## Face unlock

On the lock screen the island belongs to the face unlock alone. Blue is `#3299fd`.

Minimal is the default, and Small in the menu.

| State | Full | Minimal |
| --- | --- | --- |
| Waiting | A closed, empty pill. Pointing at it scans again | The same |
| Scanning | The pill opens into a rounded square, and the face in its four corners swings in and breathes | A padlock on the left, a small face on the right |
| Unlocked | The corners join and spin as rings, come to rest as a circle, and a check mark draws itself. Then it closes | The padlock opens |
| Not recognized | The face shakes, like a head that says no | The padlock shakes |
| Not a trusted place | A crossed out location mark for three seconds | The same |

Hidden shows none of it and unlocks all the same.

Adding a face opens a card with a round picture from the camera, mirrored, inside a ring of ticks. It asks to look
straight ahead first. Then every direction the head turns to fills its part of the ring, white ticks growing as it does.
When the ring is full it turns blue, melts into one circle, and the check mark draws itself. One line below says what to
do, and only one thing at a time. The cross at the top right ends it.

### Sudo

On a Mac a command in Terminal can ask for the face. The card is 309 wide with radius 33, outranks everything but the
lock screen and a face being added, and shows even while the island is off or behind a full-screen app. Beside a housing
the content starts below it. On the left is a 52 px picture; beside it the title, 14.5 / 700, and the command in up to
two lines, 13 / 500 in `#98989d`, ending in an ellipsis.

| State | Height | Picture | Text | Buttons |
| --- | --- | --- | --- | --- |
| Asking | 132 | Padlock | "Allow sudo?" and the command | Use Password, Allow (blue) |
| Scanning | 132 | The face, breathing | "Look at the camera" and the command | Use Password |
| Allowed | 88 | Rings, then a check mark, for 1.7 s | "Allowed" and the command | |
| Not recognized | 88 | The face shakes its head, for 4 s | "Not Recognized", "Type your password in the terminal" | |

Buttons are capsules 36 high, 15 from the edge and 8 apart. They ignore a press in the first 500 ms of a state, so that a
click on its way elsewhere allows nothing. Nothing happens on hover.

In a dark room the edges of the screen light up in a warm white, on macOS, while a scan looks for a face.

With reduced motion nothing swings, spins, or shakes: the states cross-fade.

## Other activities

- **Charging**: when power is connected, idle or compact widens to 190 x 30 for 2.6 s. "Charging" in
  12.5 px / 600 white on the left, percentage and a battery glyph in `#30d158` on the right.
- **Low battery**: at 20% and 10%, unplugged: the same shape, "Low Battery", `#ff453a`.
- **New version**: "Version 1.3.0" and "Update" in `#0a84ff` for 6 s, when the version is first found and then
  once a day until it is installed. The daily one comes at a random moment between 10:00 and 20:00, at least 4 h
  after the last, or 3 to 6 min after waking or starting if that moment was missed. It waits while the island
  cannot be seen, a card is open, or another alert is up. There is none while automatic updates will install
  the version. A click installs it,
  which then shows like a download. The new version starts with "Updated" in `#30d158` for 2.6 s. "Update
  Failed" offers "Get It", which opens the release's page. Beside a housing there is only room for the number.

## Home card

A click on the idle pill opens it, 309 x 130, radius 33, and it closes when the pointer leaves.

- **Time**: 34 px / 600 white, tabular, on the 12 or 24-hour clock that the system is set to, with "AM" or "PM" at
  14.5 px / 600 beside it. The date is below, 13 px / 500, both in `#989898`.
- **Battery**: the percentage and a battery at the top right, `#dcdcdc`, `#30d158` while charging and `#ff453a` at 20% and
  below. A computer without a battery shows nothing there.
- **Buttons**: a row 15 from the edge, 36 high and 8 apart, so that its round ends follow the card's corners. Focus starts
  4 x 25 minutes and "5 min" a timer, both in their own color on a dark tint of it, and the card shrinks into the
  running pill. The tray opens the shelf, which waits 20 s for the pointer. The microphone mutes, and is red and crossed
  out while muted. Where it cannot be muted the button is left out, and the first two share the room.

## Motion

One spring drives width, height, and radius together, so the shape always reads as one object.

| Transition | Response | Damping ratio |
| --- | --- | --- |
| Expand | 0.42 s | 0.76 |
| Collapse | 0.38 s | 0.90 |
| Idle to compact, alerts | 0.45 s | 0.72 |
| Hover grow (4 px wider, 2 px taller) | 0.30 s | 0.80 |

- Springs keep velocity when interrupted. Every transition can be reversed midway.
- The artwork and the waveform are shared elements: they travel between their compact and expanded frames.
  They never cross-fade with a copy.
- Other content fades and unblurs (6 px to 0) with a scale from .92, starting 60 ms after the shape on
  expand, and leaves within 120 ms on collapse.
- Waveform bars move only while playing and settle into the resting diamond when paused.
- Leaving the expanded island collapses it after 450 ms. Returning cancels that. Scrubbing holds it open.
- With Open on Hover, a pointer that stays on the pill for 300 ms opens its card. It never does what else a click can do:
  with an alert up, a download, or the microphone's end of the pill, nothing opens. For 400 ms after, the card
  ignores presses, because they were meant for the pill.
- With reduced motion: no overshoot, no travel, no blur, 150 ms cross-fades, and a static waveform.

## Type

System font on macOS (`-apple-system`). Bundled Inter Variable on Windows and Linux: Apple's
license does not allow shipping SF Pro with other systems. Never below 11 px. Small gray text is weight 500, because
Apple asks for medium or heavier on the island.

## Accessibility

- Text on black: `#8e8e93` 6.5:1, `#98989d` 7.4:1, both above 4.5:1.
- The island never takes keyboard focus from the active app, so every command is also in the tray menu, which screen readers and the keyboard can reach.
