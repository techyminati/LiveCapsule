// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! CoreWLAN for the network's name and CoreLocation for the position. macOS
//! gives neither without the location permission.
//!
//! Core Location calls back on the thread its manager was made on, so both
//! live on the main thread. Everything is sent there without waiting, and what
//! comes back is kept here.

use crate::places::{Changed, Fix, Permission, Source};
use dispatch2::DispatchQueue;
use objc2::{
    define_class, msg_send,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
    AnyThread, DefinedClass,
};
use objc2_core_location::{
    kCLLocationAccuracyHundredMeters, CLAuthorizationStatus, CLLocation, CLLocationManager,
    CLLocationManagerDelegate,
};
use objc2_core_wlan::{CWEventDelegate, CWEventType, CWWiFiClient};
use objc2_foundation::{NSArray, NSError, NSObject, NSString};
use std::{
    cell::RefCell,
    process::Command,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices";

/// A position as Core Location gave it.
#[derive(Clone, Copy)]
struct Reading {
    latitude: f64,
    longitude: f64,
    accuracy: f64,
    taken: SystemTime,
}

struct Shared {
    changed: Changed,
    permission: Mutex<Permission>,
    reading: Mutex<Option<Reading>>,
}

fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn permission(status: CLAuthorizationStatus) -> Permission {
    match status {
        CLAuthorizationStatus::AuthorizedAlways | CLAuthorizationStatus::AuthorizedWhenInUse => {
            Permission::Granted
        }
        CLAuthorizationStatus::NotDetermined => Permission::Undetermined,
        _ => Permission::Denied,
    }
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Arc<Shared>]
    struct Delegate;

    // SAFETY: NSObjectProtocol asks for nothing.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the signatures are those of the protocol.
    unsafe impl CLLocationManagerDelegate for Delegate {
        #[unsafe(method(locationManagerDidChangeAuthorization:))]
        fn authorization(&self, manager: &CLLocationManager) {
            let shared = self.ivars();
            // SAFETY: called by the manager, on its own thread.
            let status = unsafe { manager.authorizationStatus() };
            *hold(&shared.permission) = permission(status);
            (shared.changed)();
        }

        #[unsafe(method(locationManager:didUpdateLocations:))]
        fn locations(&self, _manager: &CLLocationManager, locations: &NSArray<CLLocation>) {
            // The newest is last.
            let Some(location) = locations.lastObject() else {
                return;
            };
            // SAFETY: plain reads of a location that cannot change.
            let (at, accuracy, seconds) = unsafe {
                (
                    location.coordinate(),
                    location.horizontalAccuracy(),
                    location.timestamp().timeIntervalSince1970(),
                )
            };
            let Ok(since) = Duration::try_from_secs_f64(seconds) else {
                return;
            };
            let shared = self.ivars();
            *hold(&shared.reading) = Some(Reading {
                latitude: at.latitude,
                longitude: at.longitude,
                accuracy,
                taken: UNIX_EPOCH + since,
            });
            (shared.changed)();
        }

        // Required by `requestLocation`. A fix that fails is waited for until
        // the caller gives up: an unknown location is often only for a moment.
        #[unsafe(method(locationManager:didFailWithError:))]
        fn failed(&self, _manager: &CLLocationManager, error: &NSError) {
            log::debug!("no location: error {}", error.code());
        }
    }

    // SAFETY: the signatures are those of the protocol. These arrive on a
    // queue of CoreWLAN's, and only pass on that something changed.
    unsafe impl CWEventDelegate for Delegate {
        #[unsafe(method(ssidDidChangeForWiFiInterfaceWithName:))]
        fn ssid(&self, _name: &NSString) {
            (self.ivars().changed)();
        }

        #[unsafe(method(linkDidChangeForWiFiInterfaceWithName:))]
        fn link(&self, _name: &NSString) {
            (self.ivars().changed)();
        }
    }
);

/// What lives on the main thread.
struct Main {
    manager: Retained<CLLocationManager>,
    delegate: Retained<Delegate>,
    wifi: bool,
    location: bool,
}

impl Main {
    fn new(shared: Arc<Shared>) -> Self {
        let delegate = Delegate::alloc().set_ivars(shared);
        // SAFETY: NSObject's plain initializer.
        let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
        // SAFETY: made and used on the main thread only, and the delegate is
        // kept as long as the manager, which does not retain it.
        let manager = unsafe {
            let manager = CLLocationManager::new();
            manager.setDesiredAccuracy(kCLLocationAccuracyHundredMeters);
            manager.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            manager
        };
        Self {
            manager,
            delegate,
            wifi: false,
            location: false,
        }
    }

    fn watch(&mut self, places: bool, location: bool) {
        if places != self.wifi {
            // SAFETY: the shared client, with a delegate that outlives the
            // monitoring: it is stopped and unset below before this goes.
            unsafe {
                let client = CWWiFiClient::sharedWiFiClient();
                if places {
                    client.setDelegate(Some(self.delegate.as_ref()));
                    for event in [CWEventType::SSIDDidChange, CWEventType::LinkDidChange] {
                        if let Err(error) = client.startMonitoringEventWithType_error(event) {
                            log::warn!("cannot watch Wi-Fi: error {}", error.code());
                        }
                    }
                } else {
                    let _ = client.stopMonitoringAllEventsAndReturnError();
                    client.setDelegate(None);
                }
            }
            self.wifi = places;
        }
        if location != self.location {
            // SAFETY: on the manager's thread.
            unsafe {
                if location {
                    self.manager.startMonitoringSignificantLocationChanges();
                } else {
                    self.manager.stopMonitoringSignificantLocationChanges();
                }
            }
            self.location = location;
        }
    }

    fn ask(&self) {
        // SAFETY: on the manager's thread.
        let status = unsafe { self.manager.authorizationStatus() };
        match permission(status) {
            // SAFETY: as above. The system shows its own question.
            Permission::Undetermined => unsafe { self.manager.requestWhenInUseAuthorization() },
            Permission::Denied => {
                if let Err(error) = Command::new("/usr/bin/open").arg(SETTINGS).spawn() {
                    log::warn!("cannot open the settings: {error}");
                }
            }
            Permission::Granted => {}
        }
    }
}

thread_local! {
    static MAIN: RefCell<Option<Main>> = const { RefCell::new(None) };
}

struct System {
    shared: Arc<Shared>,
    /// Whether anything was made on the main thread.
    used: bool,
    watching: (bool, bool),
}

pub fn system(changed: Changed) -> Box<dyn Source> {
    Box::new(System {
        shared: Arc::new(Shared {
            changed,
            permission: Mutex::default(),
            reading: Mutex::default(),
        }),
        used: false,
        watching: (false, false),
    })
}

impl System {
    fn on_main(&mut self, run: impl FnOnce(&mut Main) + Send + 'static) {
        self.used = true;
        let shared = self.shared.clone();
        DispatchQueue::main().exec_async(move || {
            MAIN.with_borrow_mut(|main| run(main.get_or_insert_with(|| Main::new(shared))));
        });
    }
}

impl Source for System {
    fn watch(&mut self, places: bool, location: bool) {
        if (places, location) == self.watching {
            return;
        }
        self.watching = (places, location);
        self.on_main(move |main| main.watch(places, location));
    }

    fn permission(&mut self) -> Permission {
        // Making the manager is what brings the first answer.
        if !self.used {
            self.on_main(|_| {});
        }
        *hold(&self.shared.permission)
    }

    fn ask_permission(&mut self) {
        self.on_main(|main| main.ask());
    }

    fn network(&mut self) -> Option<String> {
        // SAFETY: CoreWLAN's shared client may be read from any thread.
        unsafe {
            let interface = CWWiFiClient::sharedWiFiClient().interface()?;
            interface.ssid().map(|name| name.to_string())
        }
    }

    fn request_fix(&mut self) {
        // SAFETY: on the manager's thread.
        self.on_main(|main| unsafe { main.manager.requestLocation() });
    }

    fn fix(&mut self, now: Instant) -> Option<Fix> {
        let r = (*hold(&self.shared.reading))?;
        Fix::stamped(now, r.latitude, r.longitude, r.accuracy, r.taken)
    }
}
