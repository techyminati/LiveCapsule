// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The decision, apart from any system and from the clock.

use super::{
    choices, Choices, Fix, Gate, Location, Permission, PlaceError, Reason, Source, State, BEAT,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// How long after waking a place that is not confirmed yet shows as pending.
const SETTLE: Duration = Duration::from_secs(15);
/// How old a fix may be to add a location from it.
const FRESH: Duration = Duration::from_secs(30);

pub(super) struct Core {
    source: Box<dyn Source>,
    dir: PathBuf,
    choices: Choices,
    unreadable: bool,
    turning_on: bool,
    asleep: bool,
    /// Fixes taken before this, the last wake or the start, do not count.
    since: Instant,
    settle: Option<Instant>,
    permission: Permission,
    network: Option<String>,
    fix: Option<Fix>,
    /// Whether movement is being watched.
    locating: bool,
    /// Locations are being added.
    seeking: u32,
}

impl Core {
    pub fn load(dir: PathBuf, source: Box<dyn Source>, now: Instant) -> Self {
        let (choices, unreadable) = choices::load(&dir);
        let mut core = Self {
            source,
            dir,
            choices,
            unreadable,
            turning_on: false,
            asleep: false,
            since: now,
            settle: None,
            permission: Permission::Undetermined,
            network: None,
            fix: None,
            locating: false,
            seeking: 0,
        };
        core.update(now);
        core
    }

    pub fn choices(&self) -> &Choices {
        &self.choices
    }

    fn wanted(&self) -> bool {
        self.choices.on || self.turning_on || self.seeking > 0
    }

    /// Reads what the system knows now.
    pub fn update(&mut self, now: Instant) {
        // With places off the system is not touched at all.
        self.permission = if self.wanted() {
            self.source.permission()
        } else {
            Permission::Undetermined
        };
        let granted = self.permission == Permission::Granted;
        let turned_on = self.turning_on && granted && !self.asleep;
        if turned_on {
            self.turning_on = false;
            self.choices.on = true;
        }
        let ruled = self.choices.on && !self.choices.locations.is_empty();
        let locating = granted && (ruled || self.seeking > 0);
        self.source.watch(self.wanted(), locating);

        // Never while asleep: the screen locks on the way into sleep, and that
        // must not bring back the network from before it.
        let network = (self.wanted() && granted && !self.asleep)
            .then(|| self.source.network())
            .flatten()
            .filter(|name| !name.is_empty());
        let moved = network != self.network;
        self.network = network;
        if locating && !self.asleep && (moved || !self.locating) {
            self.source.request_fix();
        }
        self.locating = locating;
        if !locating {
            self.fix = None;
        } else if !self.asleep {
            let since = self.since;
            if let Some(fix) = self.source.fix(now).filter(|fix| fix.at >= since) {
                if self.fix.is_none_or(|old| fix.at >= old.at) {
                    self.fix = Some(fix);
                }
            }
        }

        if turned_on {
            if let Some(name) = self.network.clone() {
                if !self.choices.networks.contains(&name) {
                    self.choices.networks.push(name);
                }
            }
            // Kept in memory even if it cannot be saved: it only narrows.
            match choices::save(&self.dir, &self.choices) {
                Ok(()) => self.unreadable = false,
                Err(error) => log::warn!("cannot save the trusted places: {error}"),
            }
        }
    }

    pub fn gate(&mut self, now: Instant) -> Gate {
        if !self.choices.on {
            return Gate::NotRequired;
        }
        let gate = if self.permission != Permission::Granted {
            Gate::NoPermission
        } else if self.asleep {
            return Gate::Pending;
        } else if let Some(reason) = self.trusted() {
            Gate::Trusted(reason)
        } else if self.settle.is_some_and(|until| now < until) {
            return Gate::Pending;
        } else {
            return Gate::Untrusted;
        };
        // Once there is a real answer, losing it is no longer "just woke".
        self.settle = None;
        gate
    }

    fn trusted(&self) -> Option<Reason> {
        if let Some(name) = &self.network {
            if self.choices.networks.contains(name) {
                return Some(Reason::Network(name.clone()));
            }
        }
        let fix = self.fix?;
        self.choices
            .locations
            .iter()
            .find(|place| inside(&fix, place))
            .map(|place| Reason::Location(place.name.clone()))
    }

    pub fn state(&mut self, now: Instant) -> State {
        State {
            gate: self.gate(now),
            permission: self.permission,
            network: self.network.clone(),
            turning_on: self.turning_on,
            unreadable: self.unreadable,
        }
    }

    /// How long the thread may wait for news. None: nothing changes by itself.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let settling = self
            .settle
            .map(|until| until.saturating_duration_since(now))
            .filter(|left| !left.is_zero());
        self.wanted()
            .then(|| settling.map_or(BEAT, |left| left.min(BEAT)))
    }

    pub fn sleep(&mut self, now: Instant) {
        self.asleep = true;
        self.network = None;
        self.fix = None;
        self.update(now);
    }

    pub fn wake(&mut self, now: Instant) {
        if self.asleep {
            self.asleep = false;
            self.since = now;
            self.settle = Some(now + SETTLE);
        }
        self.refresh(now);
    }

    /// The clock jumped: it slept without anyone saying so. A sleep that was
    /// reported still waits for its wake.
    pub fn slept(&mut self, now: Instant) {
        if !self.asleep {
            self.sleep(now);
            self.wake(now);
        }
    }

    pub fn refresh(&mut self, now: Instant) {
        self.update(now);
        if self.locating && !self.asleep {
            self.source.request_fix();
        }
    }

    pub fn change(
        &mut self,
        now: Instant,
        change: impl FnOnce(&mut Choices),
    ) -> Result<(), PlaceError> {
        let mut choices = self.choices.clone();
        change(&mut choices);
        choices::save(&self.dir, &choices).map_err(|e| PlaceError::Save(e.to_string()))?;
        self.choices = choices;
        self.unreadable = false;
        self.update(now);
        Ok(())
    }

    pub fn turn_on(&mut self, now: Instant) {
        if self.choices.on {
            return;
        }
        self.turning_on = true;
        self.update(now);
        if self.turning_on {
            self.source.ask_permission();
        }
    }

    pub fn cancel_turn_on(&mut self, now: Instant) {
        self.turning_on = false;
        self.update(now);
    }

    pub fn ask_permission(&mut self) {
        self.source.ask_permission();
    }

    pub fn add_network(&mut self, now: Instant) -> Result<(), PlaceError> {
        self.update(now);
        let Some(name) = self.network.clone() else {
            return Err(if self.permission == Permission::Denied {
                PlaceError::NoPermission
            } else {
                PlaceError::NoNetwork
            });
        };
        if self.choices.networks.contains(&name) {
            return Ok(());
        }
        self.change(now, |choices| choices.networks.push(name))
    }

    pub fn begin_locate(&mut self, now: Instant) -> Result<(), PlaceError> {
        self.seeking += 1;
        self.update(now);
        if self.permission == Permission::Denied {
            self.end_locate(now);
            return Err(PlaceError::NoPermission);
        }
        if self.fresh(now).is_none() {
            self.source.request_fix();
        }
        Ok(())
    }

    /// None while there is still something to wait for.
    pub fn poll_locate(&mut self, now: Instant) -> Option<Result<Fix, PlaceError>> {
        self.update(now);
        if self.permission == Permission::Denied || self.source.location_refused() {
            return Some(Err(PlaceError::NoPermission));
        }
        self.fresh(now).map(Ok)
    }

    /// Why the wait ran out.
    pub fn no_fix(&self) -> PlaceError {
        if self.permission == Permission::Granted {
            PlaceError::NoFix
        } else {
            PlaceError::NoPermission
        }
    }

    pub fn end_locate(&mut self, now: Instant) {
        self.seeking = self.seeking.saturating_sub(1);
        self.update(now);
    }

    fn fresh(&self, now: Instant) -> Option<Fix> {
        self.fix
            .filter(|fix| fix.accuracy >= 0.0 && now.saturating_duration_since(fix.at) <= FRESH)
    }

    pub fn add_location(
        &mut self,
        now: Instant,
        name: &str,
        radius: u32,
        fix: Fix,
    ) -> Result<(), PlaceError> {
        if fix.accuracy > f64::from(radius) {
            return Err(PlaceError::Inaccurate(fix.accuracy.round() as u32));
        }
        let name = match name.trim() {
            "" => format!("Location {}", self.choices.locations.len() + 1),
            name => name.to_owned(),
        };
        self.change(now, |choices| {
            choices.locations.push(Location {
                name,
                latitude: fix.latitude,
                longitude: fix.longitude,
                radius,
            });
        })
    }

    pub fn stop(&mut self) {
        self.source.watch(false, false);
    }
}

/// A fix only counts when it is at least as precise as the circle.
fn inside(fix: &Fix, place: &Location) -> bool {
    let radius = f64::from(place.radius);
    (0.0..=radius).contains(&fix.accuracy)
        && meters(
            (fix.latitude, fix.longitude),
            (place.latitude, place.longitude),
        ) <= radius
}

/// Along the earth's surface, between two points in degrees.
fn meters(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (lat_a, lat_b) = (a.0.to_radians(), b.0.to_radians());
    let half_lat = (lat_b - lat_a) / 2.0;
    let half_lon = (b.1 - a.1).to_radians() / 2.0;
    let h = half_lat.sin().powi(2) + lat_a.cos() * lat_b.cos() * half_lon.sin().powi(2);
    2.0 * 6_371_000.0 * h.sqrt().min(1.0).asin()
}

#[cfg(test)]
mod tests;
