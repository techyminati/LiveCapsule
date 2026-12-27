// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A short sound for a successful unlock.
//!
//! The WAV is compiled in, so nothing is read from disk at run time. `play`
//! returns at once; each system plays the sound on a thread of its own.

/// 16-bit mono PCM at 44.1 kHz, trimmed to start at the attack.
const SOUND: &[u8] = include_bytes!("../assets/unlock.wav");

/// Plays the unlock sound without blocking. A failure is logged, never raised.
pub fn play() {
    os::play(SOUND);
}

#[cfg(target_os = "macos")]
mod os {
    use objc2::AnyThread;
    use objc2_app_kit::NSSound;
    use objc2_foundation::NSData;
    use std::thread;
    use std::time::Duration;

    pub(super) fn play(sound: &'static [u8]) {
        let spawned = thread::Builder::new()
            .name("capsule-chime".into())
            .spawn(move || {
                let data = NSData::with_bytes(sound);
                let Some(player) = NSSound::initWithData(NSSound::alloc(), &data) else {
                    log::warn!("cannot load the unlock sound");
                    return;
                };
                if !player.play() {
                    log::warn!("cannot play the unlock sound");
                    return;
                }
                // The player must outlive the sound, so this thread keeps it until then.
                let length = player.duration();
                thread::sleep(Duration::from_secs_f64(length.clamp(0.0, 10.0)));
            });
        if let Err(error) = spawned {
            log::warn!("cannot play the unlock sound: {error}");
        }
    }
}

#[cfg(windows)]
mod os {
    use std::thread;
    use windows::core::PCWSTR;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT};

    pub(super) fn play(sound: &'static [u8]) {
        let spawned = thread::Builder::new()
            .name("capsule-chime".into())
            .spawn(move || {
                // SAFETY: with SND_MEMORY the first argument points at the sound
                // bytes, which are static and so outlive the call. Without SND_ASYNC
                // the call returns when the sound ends, which is why it has a thread.
                let played = unsafe {
                    PlaySoundW(
                        PCWSTR(sound.as_ptr().cast()),
                        None,
                        SND_MEMORY | SND_NODEFAULT,
                    )
                };
                if !played.as_bool() {
                    log::warn!("cannot play the unlock sound");
                }
            });
        if let Err(error) = spawned {
            log::warn!("cannot play the unlock sound: {error}");
        }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use crate::curl::system;
    use std::io::{Error, Write};
    use std::process::Stdio;
    use std::thread;

    /// The first one that works plays. Both read a WAV from standard input.
    const PLAYERS: [(&str, &[&str]); 2] = [("pw-play", &["-"]), ("paplay", &["--file-format=wav"])];

    pub(super) fn play(sound: &'static [u8]) {
        let spawned = thread::Builder::new()
            .name("capsule-chime".into())
            .spawn(move || {
                for (program, args) in PLAYERS {
                    match pipe(program, args, sound) {
                        Ok(()) => return,
                        Err(error) => log::debug!("{program} did not play: {error}"),
                    }
                }
                log::warn!("cannot play the unlock sound: neither pw-play nor paplay did");
            });
        if let Err(error) = spawned {
            log::warn!("cannot play the unlock sound: {error}");
        }
    }

    /// Writes the sound into the player and waits for it to finish.
    fn pipe(program: &str, args: &[&str], sound: &[u8]) -> std::io::Result<()> {
        let mut command = system(program);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = command.spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            // A player that exits early closes the pipe, which is not an error here.
            let _ = stdin.write_all(sound);
        }
        let status = child.wait()?;
        if !status.success() {
            return Err(Error::other(status.to_string()));
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod os {
    pub(super) fn play(_sound: &'static [u8]) {
        log::warn!("no unlock sound on this platform");
    }
}

#[cfg(test)]
mod tests {
    use super::SOUND;

    fn u16_at(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([bytes[at], bytes[at + 1]])
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    }

    /// The bytes are a RIFF/WAVE file whose chunks add up, with 16-bit mono PCM.
    #[test]
    fn embedded_sound_is_a_pcm_wav() {
        assert_eq!(&SOUND[0..4], b"RIFF");
        assert_eq!(u32_at(SOUND, 4) as usize + 8, SOUND.len());
        assert_eq!(&SOUND[8..12], b"WAVE");
        assert_eq!(&SOUND[12..16], b"fmt ");
        assert_eq!(u32_at(SOUND, 16), 16);
        assert_eq!(u16_at(SOUND, 20), 1, "PCM");
        assert_eq!(u16_at(SOUND, 22), 1, "mono");
        assert_eq!(u32_at(SOUND, 24), 44_100);
        assert_eq!(u16_at(SOUND, 34), 16, "bits per sample");
        assert_eq!(&SOUND[36..40], b"data");
        let data = u32_at(SOUND, 40) as usize;
        assert_eq!(44 + data, SOUND.len());
        assert_eq!(data % 2, 0, "whole 16-bit samples");
    }

    /// A chime is short: long enough to hear, short enough not to linger.
    #[test]
    fn embedded_sound_has_a_sensible_length() {
        let samples = u32_at(SOUND, 40) as f64 / 2.0;
        let seconds = samples / 44_100.0;
        assert!((0.05..=1.0).contains(&seconds), "{seconds} s");
    }
}
