// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Which session is the person's desktop, what locks its screen, and what its
//! signals mean.

use crate::lock::LockEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Something about the lock may have changed.
    Changed,
    /// Going to sleep, or back from it.
    Sleep(bool),
    /// The screen saver started or stopped.
    Saver(bool),
    /// The lock screen lit up again.
    WakeUp,
}

/// What to report for a signal, given whether the screen was locked before it
/// and is now. Locked and unlocked come from the state, never from the signal's
/// own word.
pub fn events(signal: Signal, was: bool, locked: bool) -> Vec<LockEvent> {
    let changed = (was != locked).then_some(if locked {
        LockEvent::Locked
    } else {
        LockEvent::Unlocked
    });
    let other = match signal {
        Signal::Sleep(true) => Some(LockEvent::Sleeping),
        Signal::Sleep(false) | Signal::Saver(false) | Signal::WakeUp => Some(LockEvent::Woke),
        Signal::Changed | Signal::Saver(true) => None,
    };
    changed.into_iter().chain(other).collect()
}

#[derive(Debug, Clone, Default)]
pub struct Session {
    pub id: String,
    pub uid: u32,
    /// `x11`, `wayland`, `tty`, ...
    pub kind: String,
    /// `user`, `greeter`, `manager`, ...
    pub class: String,
    /// `online`, `active`, `closing`.
    pub state: String,
    pub active: bool,
    pub remote: bool,
}

/// Picks the desktop session of `uid`. A service of the user's systemd has no
/// session of its own, so `named` (`XDG_SESSION_ID`) may be missing or stale,
/// and `display` is the one logind calls the user's graphical session.
pub fn choose<'a>(
    uid: u32,
    named: Option<&str>,
    display: Option<&str>,
    sessions: &'a [Session],
) -> Option<&'a Session> {
    let ours: Vec<&Session> = sessions
        .iter()
        .filter(|s| {
            s.uid == uid && s.class.starts_with("user") && s.state != "closing" && !s.remote
        })
        .collect();
    let graphical = |s: &&Session| matches!(s.kind.as_str(), "x11" | "wayland" | "mir");
    let find = |id: Option<&str>| ours.iter().find(|s| Some(s.id.as_str()) == id);
    find(named)
        .filter(|s| graphical(s))
        .or_else(|| find(display).filter(|s| graphical(s)))
        .or_else(|| {
            ours.iter()
                .filter(|s| graphical(s))
                .max_by_key(|s| s.active)
        })
        // A desktop started by hand from a console stays a `tty` session.
        .or_else(|| find(named))
        .or_else(|| find(display))
        .copied()
}

/// What draws the lock screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locker {
    Gnome,
    Kde,
    Cinnamon,
    Xfce,
    Mate,
    /// Hands over to the login screen, which logind's unlock does not dismiss.
    LightDm,
    /// swaylock, hyprlock, i3lock, xscreensaver, or nothing we know. None of
    /// them listens to logind's unlock.
    Other,
}

impl Locker {
    /// Whether it lets the screen go when logind tells the session to unlock.
    pub fn unlocks(self) -> bool {
        !matches!(self, Locker::LightDm | Locker::Other)
    }
}

/// From the names on the session bus and the commands the person is running.
/// `comm` is cut to 15 characters by the kernel.
pub fn locker(names: &[String], processes: &[String]) -> Locker {
    let name = |wanted: &str| names.iter().any(|n| n == wanted);
    let runs = |wanted: &str| processes.iter().any(|p| p == wanted);
    if runs("light-locker") {
        Locker::LightDm
    } else if name("org.gnome.Shell") {
        Locker::Gnome
    } else if name("org.kde.screensaver") || name("org.kde.KWin") || name("org.kde.plasmashell") {
        Locker::Kde
    } else if name("org.Cinnamon") || name("org.cinnamon.ScreenSaver") {
        Locker::Cinnamon
    } else if runs("xfce4-screensav") {
        Locker::Xfce
    } else if runs("mate-screensave") {
        Locker::Mate
    } else {
        Locker::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, kind: &str, active: bool) -> Session {
        Session {
            id: id.into(),
            uid: 1000,
            kind: kind.into(),
            class: "user".into(),
            state: "online".into(),
            active,
            remote: false,
        }
    }

    fn chosen(named: Option<&str>, display: Option<&str>, sessions: &[Session]) -> Option<String> {
        choose(1000, named, display, sessions).map(|s| s.id.clone())
    }

    #[test]
    fn a_service_finds_the_graphical_session() {
        let mut manager = session("2", "unspecified", true);
        manager.class = "manager".into();
        let sessions = [
            manager,
            session("3", "tty", true),
            session("4", "wayland", false),
        ];
        assert_eq!(chosen(None, None, &sessions).as_deref(), Some("4"));
        assert_eq!(
            chosen(Some("3"), Some("4"), &sessions).as_deref(),
            Some("4")
        );
        assert_eq!(chosen(Some("2"), None, &sessions[..1]), None);
    }

    #[test]
    fn the_named_session_wins_and_others_are_ignored() {
        let mut other = session("9", "x11", true);
        other.uid = 1001;
        let sessions = [other, session("4", "x11", false), session("5", "x11", true)];
        assert_eq!(
            chosen(Some("4"), Some("5"), &sessions).as_deref(),
            Some("4")
        );
        assert_eq!(chosen(Some("9"), None, &sessions).as_deref(), Some("5"));
        assert_eq!(chosen(None, Some("4"), &sessions).as_deref(), Some("4"));
    }

    #[test]
    fn a_console_session_will_do_when_there_is_no_other() {
        let sessions = [session("1", "tty", true)];
        assert_eq!(chosen(Some("1"), None, &sessions).as_deref(), Some("1"));
        assert_eq!(chosen(None, None, &sessions), None);
    }

    #[test]
    fn reports_changes_of_state_once() {
        use LockEvent::*;
        assert_eq!(events(Signal::Changed, false, true), [Locked]);
        assert_eq!(events(Signal::Changed, true, true), []);
        assert_eq!(events(Signal::Changed, true, false), [Unlocked]);
        assert_eq!(events(Signal::Sleep(true), false, false), [Sleeping]);
        assert_eq!(events(Signal::Sleep(false), false, true), [Locked, Woke]);
        assert_eq!(events(Signal::Saver(false), true, true), [Woke]);
    }

    #[test]
    fn knows_the_lockers() {
        let strings = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let found = |n: &[&str], p: &[&str]| locker(&strings(n), &strings(p));
        assert_eq!(found(&["org.gnome.Shell"], &[]), Locker::Gnome);
        assert_eq!(found(&["org.kde.KWin"], &[]), Locker::Kde);
        assert_eq!(found(&["org.Cinnamon"], &[]), Locker::Cinnamon);
        assert_eq!(found(&[], &["xfce4-screensav"]), Locker::Xfce);
        assert_eq!(found(&[], &["mate-screensave"]), Locker::Mate);
        assert_eq!(
            found(&["org.gnome.Shell"], &["light-locker"]),
            Locker::LightDm
        );
        assert_eq!(found(&[], &["swaylock"]), Locker::Other);
        assert!(!Locker::Other.unlocks() && !Locker::LightDm.unlocks());
    }
}
