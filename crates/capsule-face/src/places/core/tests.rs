// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

use super::*;
use std::{
    fs,
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Default)]
struct World {
    permission: Permission,
    network: Option<String>,
    fix: Option<Fix>,
    refused: bool,
    watching: (bool, bool),
    fixes_asked: u32,
    permission_asked: u32,
    /// Every call that reads or asks something.
    touched: u32,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<World>>);

impl Fake {
    fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }
}

impl Source for Fake {
    fn watch(&mut self, places: bool, location: bool) {
        self.world().watching = (places, location);
    }

    fn permission(&mut self) -> Permission {
        let mut world = self.world();
        world.touched += 1;
        world.permission
    }

    fn ask_permission(&mut self) {
        self.world().permission_asked += 1;
    }

    fn network(&mut self) -> Option<String> {
        let mut world = self.world();
        world.touched += 1;
        world.network.clone()
    }

    fn request_fix(&mut self) {
        self.world().fixes_asked += 1;
    }

    fn fix(&mut self, _now: Instant) -> Option<Fix> {
        self.world().fix
    }

    fn location_refused(&self) -> bool {
        self.world().refused
    }
}

/// A private folder that goes away with the test.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("places-{}-{next}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const HOME: (f64, f64) = (52.0, 13.0);

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn fix(at: Instant, accuracy: f64) -> Fix {
    Fix {
        latitude: HOME.0,
        longitude: HOME.1,
        accuracy,
        at,
    }
}

fn home(radius: u32) -> Location {
    Location {
        name: "Home".into(),
        latitude: HOME.0,
        longitude: HOME.1,
        radius,
    }
}

fn granted(network: Option<&str>) -> Fake {
    let fake = Fake::default();
    fake.world().permission = Permission::Granted;
    fake.world().network = network.map(String::from);
    fake
}

/// Places on, trusting the network "home" and a 100 m circle.
fn on(folder: &Folder, fake: &Fake, now: Instant) -> Core {
    let choices = Choices {
        on: true,
        networks: vec!["home".into()],
        locations: vec![home(100)],
        ..Choices::default()
    };
    choices::save(&folder.0, &choices).unwrap();
    Core::load(folder.0.clone(), Box::new(fake.clone()), now)
}

fn network_trust() -> Gate {
    Gate::Trusted(Reason::Network("home".into()))
}

fn location_trust() -> Gate {
    Gate::Trusted(Reason::Location("Home".into()))
}

#[test]
fn only_off_and_trusted_allow() {
    assert!(Gate::NotRequired.allows_unlock());
    assert!(network_trust().allows_unlock());
    for gate in [Gate::Pending, Gate::Untrusted, Gate::NoPermission] {
        assert!(!gate.allows_unlock(), "{gate:?}");
    }
}

#[test]
fn nothing_is_read_or_watched_while_off() {
    let (folder, fake, now) = (Folder::new(), granted(Some("home")), Instant::now());
    let mut core = Core::load(folder.0.clone(), Box::new(fake.clone()), now);
    core.sleep(now);
    core.wake(now);
    core.refresh(now);
    assert_eq!(core.gate(now), Gate::NotRequired);
    assert_eq!(core.wait(now), None);
    let world = fake.world();
    assert_eq!((world.touched, world.fixes_asked), (0, 0));
    assert_eq!(world.watching, (false, false));
}

#[test]
fn the_first_answer_is_the_real_one() {
    let now = Instant::now();
    for (network, gate) in [
        (Some("home"), network_trust()),
        (Some("cafe"), Gate::Untrusted),
        (None, Gate::Untrusted),
    ] {
        let (folder, fake) = (Folder::new(), granted(network));
        assert_eq!(on(&folder, &fake, now).gate(now), gate);
    }
}

#[test]
fn a_missing_permission_blocks_a_trusted_network() {
    let now = Instant::now();
    for permission in [Permission::Denied, Permission::Undetermined] {
        let (folder, fake) = (Folder::new(), granted(Some("home")));
        fake.world().permission = permission;
        fake.world().fix = Some(fix(now, 10.0));
        let mut core = on(&folder, &fake, now);
        assert_eq!(core.gate(now), Gate::NoPermission);
    }
}

#[test]
fn a_fix_counts_only_when_as_precise_as_the_circle() {
    let now = Instant::now();
    for (accuracy, gate) in [
        (100.0, location_trust()),
        (101.0, Gate::Untrusted),
        (-1.0, Gate::Untrusted),
        (f64::NAN, Gate::Untrusted),
    ] {
        let (folder, fake) = (Folder::new(), granted(None));
        fake.world().fix = Some(fix(now, accuracy));
        assert_eq!(on(&folder, &fake, now).gate(now), gate, "{accuracy}");
    }
}

#[test]
fn distance_decides() {
    // A thousandth of a degree of latitude is about 111 m.
    let north = meters(HOME, (HOME.0 + 0.001, HOME.1));
    assert!((110.0..113.0).contains(&north), "{north}");
    let mut away = fix(Instant::now(), 10.0);
    away.latitude += 0.001;
    assert!(!inside(&away, &home(100)));
    assert!(inside(&away, &home(250)));
}

#[test]
fn a_fix_from_before_the_start_is_ignored() {
    let (folder, fake, now) = (Folder::new(), granted(None), Instant::now());
    fake.world().fix = Some(fix(now, 10.0));
    let mut core = on(&folder, &fake, now + seconds(1));
    assert_eq!(core.gate(now + seconds(1)), Gate::Untrusted);
}

#[test]
fn nothing_from_before_a_sleep_counts() {
    let (folder, fake, start) = (Folder::new(), granted(Some("home")), Instant::now());
    fake.world().fix = Some(fix(start, 10.0));
    let mut core = on(&folder, &fake, start);
    assert_eq!(core.gate(start), network_trust());

    core.sleep(start + seconds(1));
    assert_eq!(core.gate(start + seconds(1)), Gate::Pending);
    // The lock on the way into sleep asks again.
    core.refresh(start + seconds(2));
    assert_eq!(core.gate(start + seconds(2)), Gate::Pending);

    let wake = start + seconds(100);
    fake.world().network = None;
    core.wake(wake);
    assert_eq!(core.gate(wake), Gate::Pending);
    assert_eq!(core.gate(wake + seconds(14)), Gate::Pending);
    assert_eq!(core.gate(wake + seconds(15)), Gate::Untrusted);

    fake.world().fix = Some(fix(wake + seconds(20), 10.0));
    core.update(wake + seconds(20));
    assert_eq!(core.gate(wake + seconds(20)), location_trust());
}

#[test]
fn once_confirmed_after_waking_a_loss_is_not_pending() {
    let (folder, fake, start) = (Folder::new(), granted(Some("home")), Instant::now());
    let mut core = on(&folder, &fake, start);
    core.sleep(start);
    core.wake(start);
    assert_eq!(core.gate(start), network_trust());
    fake.world().network = None;
    core.update(start + seconds(1));
    assert_eq!(core.gate(start + seconds(1)), Gate::Untrusted);
}

#[test]
fn a_second_wake_does_not_start_over() {
    let (folder, fake, start) = (Folder::new(), granted(None), Instant::now());
    let mut core = on(&folder, &fake, start);
    core.sleep(start);
    core.wake(start);
    // The display wakes right after the system.
    core.wake(start + seconds(10));
    assert_eq!(core.gate(start + seconds(15)), Gate::Untrusted);
}

#[test]
fn a_sleep_nobody_reported_forgets_too() {
    let (folder, fake, start) = (Folder::new(), granted(None), Instant::now());
    fake.world().fix = Some(fix(start, 10.0));
    let mut core = on(&folder, &fake, start);
    assert_eq!(core.gate(start), location_trust());
    core.slept(start + seconds(60));
    assert_eq!(core.gate(start + seconds(60)), Gate::Pending);
}

#[test]
fn a_fix_is_asked_for_when_it_can_matter() {
    let (folder, fake, start) = (Folder::new(), granted(Some("home")), Instant::now());
    let mut core = on(&folder, &fake, start);
    let asked = || fake.world().fixes_asked;
    assert_eq!(asked(), 1);
    core.update(start);
    assert_eq!(asked(), 1);
    fake.world().network = Some("cafe".into());
    core.update(start);
    assert_eq!(asked(), 2);
    core.refresh(start);
    assert_eq!(asked(), 3);
    core.change(start, |c| c.locations.clear()).unwrap();
    core.refresh(start);
    assert_eq!(asked(), 3);
    assert_eq!(fake.world().watching, (true, false));
}

#[test]
fn turning_on_waits_for_the_permission_and_trusts_this_network() {
    let (folder, fake, now) = (Folder::new(), granted(Some("home")), Instant::now());
    fake.world().permission = Permission::Undetermined;
    let mut core = Core::load(folder.0.clone(), Box::new(fake.clone()), now);
    core.turn_on(now);
    assert_eq!(fake.world().permission_asked, 1);
    assert!(core.state(now).turning_on);
    assert_eq!(core.gate(now), Gate::NotRequired);

    fake.world().permission = Permission::Granted;
    core.update(now);
    assert_eq!(core.gate(now), network_trust());
    assert_eq!(choices::load(&folder.0).0.networks, ["home"]);
}

#[test]
fn a_cancelled_turn_on_switches_nothing_on_later() {
    let (folder, fake, now) = (Folder::new(), Fake::default(), Instant::now());
    let mut core = Core::load(folder.0.clone(), Box::new(fake.clone()), now);
    core.turn_on(now);
    core.cancel_turn_on(now);
    fake.world().permission = Permission::Granted;
    core.update(now);
    assert_eq!(core.gate(now), Gate::NotRequired);
    assert_eq!(fake.world().watching, (false, false));
}

#[test]
fn a_location_is_added_from_a_fresh_precise_fix() {
    let (folder, fake, now) = (Folder::new(), granted(None), Instant::now());
    let mut core = Core::load(folder.0.clone(), Box::new(fake.clone()), now);
    core.begin_locate(now).unwrap();
    assert!(fake.world().fixes_asked > 0);
    assert!(core.poll_locate(now).is_none());

    fake.world().fix = Some(fix(now, 180.0));
    let found = core.poll_locate(now).unwrap().unwrap();
    assert_eq!(
        core.add_location(now, " ", 100, found),
        Err(PlaceError::Inaccurate(180))
    );
    core.add_location(now, " ", 250, found).unwrap();
    core.end_locate(now);
    let saved = choices::load(&folder.0).0;
    assert_eq!(saved.locations[0].name, "Location 1");
    assert_eq!(saved.locations[0].radius, 250);
    assert_eq!(fake.world().watching, (false, false));
}

#[test]
fn an_old_fix_adds_no_location() {
    let (folder, fake, start) = (Folder::new(), granted(None), Instant::now());
    fake.world().fix = Some(fix(start, 10.0));
    let mut core = on(&folder, &fake, start);
    let later = start + seconds(31);
    core.begin_locate(later).unwrap();
    assert!(core.poll_locate(later).is_none());
    assert_eq!(core.no_fix(), PlaceError::NoFix);
}

#[test]
fn adding_without_permission_says_so() {
    let (folder, fake, now) = (Folder::new(), granted(Some("home")), Instant::now());
    fake.world().permission = Permission::Denied;
    let mut core = on(&folder, &fake, now);
    assert_eq!(core.begin_locate(now), Err(PlaceError::NoPermission));
    assert_eq!(core.add_network(now), Err(PlaceError::NoPermission));

    fake.world().permission = Permission::Granted;
    fake.world().refused = true;
    core.begin_locate(now).unwrap();
    assert!(matches!(
        core.poll_locate(now),
        Some(Err(PlaceError::NoPermission))
    ));
}

#[test]
fn networks_are_added_once() {
    let (folder, fake, now) = (Folder::new(), granted(Some("cafe")), Instant::now());
    let mut core = on(&folder, &fake, now);
    core.add_network(now).unwrap();
    core.add_network(now).unwrap();
    assert_eq!(core.choices().networks, ["home", "cafe"]);
    assert_eq!(
        core.gate(now),
        Gate::Trusted(Reason::Network("cafe".into()))
    );
    fake.world().network = None;
    assert_eq!(core.add_network(now), Err(PlaceError::NoNetwork));
}

#[test]
fn an_unreadable_file_trusts_nothing() {
    let (folder, fake, now) = (Folder::new(), granted(Some("home")), Instant::now());
    fs::create_dir_all(&folder.0).unwrap();
    fs::write(folder.0.join("places.json"), "{\"on\":fal").unwrap();
    let mut core = Core::load(folder.0.clone(), Box::new(fake.clone()), now);
    let state = core.state(now);
    assert_eq!((state.gate, state.unreadable), (Gate::Untrusted, true));
    core.change(now, |c| c.on = false).unwrap();
    assert!(!core.state(now).unreadable);
    assert_eq!(choices::load(&folder.0), (Choices::default(), false));
}

#[test]
fn a_change_that_cannot_be_saved_does_not_count() {
    let (folder, fake, now) = (Folder::new(), granted(None), Instant::now());
    let mut core = on(&folder, &fake, now);
    // A file where the folder should be.
    fs::remove_dir_all(&folder.0).unwrap();
    fs::write(&folder.0, "").unwrap();
    assert!(matches!(
        core.change(now, |c| c.on = false),
        Err(PlaceError::Save(_))
    ));
    assert_eq!(core.gate(now), Gate::Untrusted);
    fs::remove_file(&folder.0).unwrap();
}

#[cfg(unix)]
#[test]
fn the_file_is_private_and_reads_back() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new();
    let choices = Choices {
        camera: Some("id".into()),
        show_notice: true,
        locations: vec![home(50)],
        ..Choices::default()
    };
    choices::save(&folder.0, &choices).unwrap();
    choices::save(&folder.0, &choices).unwrap();
    let mode = fs::metadata(folder.0.join("places.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(choices::load(&folder.0), (choices, false));
}
