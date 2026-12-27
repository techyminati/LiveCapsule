// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The provider's decisions, free of Windows types.

use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// A password that Windows has not asked for by now is forgotten.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// Lets one password through to Windows, and no second one until Windows has
/// accepted the first. A wrong one therefore costs a single failed attempt, and
/// cannot lock the account. One that was wiped before Windows had it does not
/// count.
#[derive(Default)]
pub struct Gate {
    pending: Option<(Zeroizing<Vec<u16>>, Instant)>,
    spent: bool,
}

impl Gate {
    pub const fn new() -> Self {
        Self {
            pending: None,
            spent: false,
        }
    }

    /// Whether the password was taken in.
    pub fn offer(&mut self, password: Zeroizing<Vec<u16>>, now: Instant) -> bool {
        if self.spent {
            return false;
        }
        self.spent = true;
        self.pending = Some((password, now));
        true
    }

    pub fn has_password(&self, now: Instant) -> bool {
        matches!(&self.pending, Some((_, at)) if now.duration_since(*at) < PATIENCE)
    }

    /// Hands the password out, once.
    pub fn take(&mut self, now: Instant) -> Option<Zeroizing<Vec<u16>>> {
        if !self.has_password(now) {
            self.forget();
            return None;
        }
        self.pending.take().map(|(password, _)| password)
    }

    /// Wipes whatever is still waiting.
    pub fn forget(&mut self) {
        if self.pending.take().is_some() {
            self.spent = false;
        }
    }

    /// What Windows said about the password that was taken.
    pub fn report(&mut self, signed_in: bool) {
        self.pending = None;
        self.spent = !signed_in;
    }
}

/// Splits `DOMAIN\user`. Anything else is a user name by itself.
pub fn split_qualified(name: &[u16]) -> (&[u16], &[u16]) {
    match name.iter().position(|&c| c == u16::from(b'\\')) {
        Some(at) => (&name[..at], &name[at + 1..]),
        None => (&name[..0], name),
    }
}

/// Which user's tile this is: the one the locked session belongs to. When
/// Windows does not say who that is, only a list of one is unambiguous.
pub fn pick_user(users: &[Vec<u16>], session_user: Option<&[u16]>) -> Option<usize> {
    match session_user {
        Some(sid) => users.iter().position(|user| user == sid),
        None => (users.len() == 1).then_some(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn password() -> Zeroizing<Vec<u16>> {
        Zeroizing::new(wide("secret"))
    }

    #[test]
    fn a_password_is_handed_out_once() {
        let now = Instant::now();
        let mut gate = Gate::new();
        assert!(!gate.has_password(now));
        assert!(gate.offer(password(), now));
        assert!(gate.has_password(now));
        assert!(gate.take(now).is_some());
        assert!(gate.take(now).is_none());
    }

    #[test]
    fn no_second_try_after_a_failure() {
        let now = Instant::now();
        let mut gate = Gate::new();
        assert!(gate.offer(password(), now));
        assert!(!gate.offer(password(), now));
        gate.take(now);
        assert!(!gate.offer(password(), now));
        gate.report(false);
        assert!(!gate.offer(password(), now));
    }

    #[test]
    fn a_success_opens_the_gate_again() {
        let now = Instant::now();
        let mut gate = Gate::new();
        gate.offer(password(), now);
        gate.take(now);
        gate.report(true);
        assert!(gate.offer(password(), now));
    }

    #[test]
    fn a_password_nobody_asked_for_goes_stale() {
        let now = Instant::now();
        let mut gate = Gate::new();
        gate.offer(password(), now);
        assert!(!gate.has_password(now + PATIENCE));
        assert!(gate.take(now + PATIENCE).is_none());
        // Windows never saw it, so it was no try.
        assert!(gate.offer(password(), now + PATIENCE));
    }

    #[test]
    fn forgetting_after_the_hand_over_opens_nothing() {
        let now = Instant::now();
        let mut gate = Gate::new();
        gate.offer(password(), now);
        gate.take(now);
        gate.forget();
        assert!(!gate.offer(password(), now));
    }

    #[test]
    fn names_split_at_the_first_backslash() {
        let name = wide(r"DOMAIN\user");
        assert_eq!(
            split_qualified(&name),
            (&wide("DOMAIN")[..], &wide("user")[..])
        );
        let name = wide("someone@example.com");
        assert_eq!(split_qualified(&name), (&[][..], &name[..]));
    }

    #[test]
    fn only_the_locked_sessions_user_gets_a_tile() {
        let users = [wide("S-1"), wide("S-2")];
        assert_eq!(pick_user(&users, Some(&wide("S-2"))), Some(1));
        assert_eq!(pick_user(&users, Some(&wide("S-3"))), None);
        assert_eq!(pick_user(&users, None), None);
        assert_eq!(pick_user(&users[..1], None), Some(0));
    }
}
