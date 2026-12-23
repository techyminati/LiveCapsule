// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

// Mirrors crates/capsule-core/src/lib.rs and src-tauri's commands.
// Change both sides together.

export interface NowPlaying {
  trackId: string;
  title: string;
  artist: string;
  album: string;
  source: string;
  /** `data:` or `https:` URL. */
  artwork: string | null;
  durationMs: number | null;
  positionMs: number;
  /** Unix epoch ms at which `positionMs` was true. */
  positionAtMs: number;
  playing: boolean;
  rate: number;
  canNext: boolean;
  canPrevious: boolean;
  canSeek: boolean;
}

export interface PowerState {
  percent: number;
  pluggedIn: boolean;
  charging: boolean;
}

export interface Settings {
  /** Draw the faint camera lens seen in the reference photos. */
  showLens: boolean;
}

export interface Snapshot {
  media: NowPlaying | null;
  power: PowerState | null;
  settings: Settings;
}

export type MediaCommand =
  | { type: "toggle" }
  | { type: "next" }
  | { type: "previous" }
  | { type: "seek"; positionMs: number };

/** Logical pixels, relative to the top-left of the island window. */
export interface HitRegion {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** The island window never resizes. The pill is drawn centered inside it. */
export const WINDOW = { width: 420, height: 240 } as const;

// Events, shell -> UI:
//   "media"    NowPlaying | null
//   "power"    PowerState | null
//   "settings" Settings
//   "pointer"  { inside: boolean }   the OS pointer entered or left the hit region.
//              DOM mouseleave is unreliable once the window ignores the cursor,
//              so inside Tauri treat this as authoritative when it arrives.
//
// Commands, UI -> shell:
//   get_snapshot()            -> Snapshot   call once after subscribing
//   media_command({ command: MediaCommand })
//   set_hit_region({ region: HitRegion })   clicks outside this pass through
