// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Wakes the app at a moment on the wall clock, also when the computer slept
//! past it. Windows and macOS look from the battery watch, which wakes every
//! two seconds anyway. Linux, whose watch sleeps until something changes, has
//! a kernel timer.

#[cfg(target_os = "linux")]
pub use linux::set;
#[cfg(target_os = "linux")]
pub(crate) use linux::spawn;
#[cfg(not(target_os = "linux"))]
pub(crate) use polled::rang;
#[cfg(not(target_os = "linux"))]
pub use polled::set;

#[cfg(not(target_os = "linux"))]
mod polled {
    use capsule_core::now_ms;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Unix epoch milliseconds, or 0 for no alarm.
    static AT: AtomicU64 = AtomicU64::new(0);

    /// Replaces the alarm before it. `None` for none.
    pub fn set(at_ms: Option<u64>) {
        AT.store(at_ms.unwrap_or(0), Ordering::Relaxed);
    }

    /// True once for each alarm, when its moment has come.
    pub(crate) fn rang() -> bool {
        let at = AT.load(Ordering::Relaxed);
        at != 0
            && now_ms() >= at
            && AT
                .compare_exchange(at, 0, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn rings_once_and_only_when_due() {
            assert!(!rang());
            set(Some(now_ms() + 3_600_000));
            assert!(!rang());
            set(Some(1));
            assert!(rang());
            assert!(!rang());
            set(Some(1));
            set(None);
            assert!(!rang());
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use capsule_core::PlatformEvent;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::sync::mpsc::Sender;
    use std::sync::OnceLock;

    static TIMER: OnceLock<OwnedFd> = OnceLock::new();

    pub(crate) fn spawn(events: Sender<PlatformEvent>) {
        // SAFETY: no pointers are passed.
        let fd = unsafe { libc::timerfd_create(libc::CLOCK_REALTIME, libc::TFD_CLOEXEC) };
        if fd < 0 {
            log::warn!("no timer: {}", io::Error::last_os_error());
            return;
        }
        // SAFETY: `fd` was just opened and nothing else owns it.
        let timer = TIMER.get_or_init(|| unsafe { OwnedFd::from_raw_fd(fd) });
        std::thread::spawn(move || loop {
            let mut times = 0_u64;
            // SAFETY: `times` is writable and as long as the length says.
            let read =
                unsafe { libc::read(timer.as_raw_fd(), (&raw mut times).cast(), size_of::<u64>()) };
            if read < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    log::warn!("the timer failed: {error}");
                    return;
                }
            } else if events.send(PlatformEvent::Alarm).is_err() {
                return;
            }
        });
    }

    /// Replaces the alarm before it. `None` for none.
    pub fn set(at_ms: Option<u64>) {
        let Some(timer) = TIMER.get() else { return };
        // SAFETY: all zeroes is a valid itimerspec, and one that disarms.
        let mut spec: libc::itimerspec = unsafe { std::mem::zeroed() };
        if let Some(at) = at_ms {
            spec.it_value.tv_sec = (at / 1000).try_into().unwrap_or(libc::time_t::MAX);
            // Never both zero, which would disarm.
            spec.it_value.tv_nsec = ((at % 1000) * 1_000_000 + 1) as _;
        }
        // SAFETY: `spec` lives through the call, and no old value is asked for.
        let result = unsafe {
            libc::timerfd_settime(
                timer.as_raw_fd(),
                libc::TFD_TIMER_ABSTIME,
                &spec,
                std::ptr::null_mut(),
            )
        };
        if result != 0 {
            log::warn!("could not set the timer: {}", io::Error::last_os_error());
        }
    }
}
