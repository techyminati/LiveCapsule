// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The WLAN API for the network's name and `Windows.Devices.Geolocation` for
//! the position. Newer Windows wants the location permission for both.

use crate::places::{Changed, Fix, Permission, Source};
use std::{
    ffi::c_void,
    panic::{catch_unwind, AssertUnwindSafe},
    process::Command,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    core::{h, GUID},
    Devices::Geolocation::{
        GeolocationAccessStatus, Geolocator, Geoposition, PositionAccuracy,
        PositionChangedEventArgs,
    },
    Foundation::TypedEventHandler,
    Security::Authorization::AppCapabilityAccess::{
        AppCapability, AppCapabilityAccessChangedEventArgs, AppCapabilityAccessStatus,
    },
    Win32::{
        Foundation::HANDLE,
        NetworkManagement::WiFi::{
            wlan_interface_state_connected, wlan_intf_opcode_current_connection, WlanCloseHandle,
            WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface,
            WlanRegisterNotification, L2_NOTIFICATION_DATA, WLAN_CONNECTION_ATTRIBUTES,
            WLAN_INTERFACE_INFO, WLAN_INTERFACE_INFO_LIST, WLAN_NOTIFICATION_SOURCE_ACM,
            WLAN_NOTIFICATION_SOURCE_NONE,
        },
    },
};

/// Windows counts 100 ns steps from 1601; this is 1970 in them.
const UNIX_TICKS: i64 = 116_444_736_000_000_000;

/// A position as Windows gave it.
#[derive(Clone, Copy)]
struct Reading {
    latitude: f64,
    longitude: f64,
    accuracy: f64,
    taken: SystemTime,
}

struct Shared {
    changed: Changed,
    reading: Mutex<Option<Reading>>,
    /// A position is being asked for.
    asking: AtomicBool,
}

fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn keep(&self, position: &Geoposition) -> windows::core::Result<()> {
        let at = position.Coordinate()?;
        let point = at.Point()?.Position()?;
        let ticks = at.Timestamp()?.UniversalTime.saturating_sub(UNIX_TICKS);
        let Ok(ticks) = u64::try_from(ticks) else {
            return Ok(());
        };
        let since = Duration::from_micros(ticks / 10);
        *hold(&self.reading) = Some(Reading {
            latitude: point.Latitude,
            longitude: point.Longitude,
            accuracy: at.Accuracy()?,
            taken: UNIX_EPOCH + since,
        });
        (self.changed)();
        Ok(())
    }
}

/// An open handle to the WLAN service, and what it calls back with.
struct Wlan {
    handle: HANDLE,
    /// Freed only after the handle is closed.
    context: *mut Changed,
}

unsafe extern "system" fn notified(_data: *mut L2_NOTIFICATION_DATA, context: *mut c_void) {
    // SAFETY: the context is the box made in `Wlan::open`, which lives until
    // the handle is closed, and closing waits for calls like this one.
    let Some(changed) = (unsafe { context.cast::<Changed>().as_ref() }) else {
        return;
    };
    // No panic may unwind into the service's thread.
    let _ = catch_unwind(AssertUnwindSafe(|| changed()));
}

impl Wlan {
    fn open() -> Option<Self> {
        let mut version = 0;
        let mut handle = HANDLE::default();
        // SAFETY: both point to locals.
        let error = unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) };
        (error == 0).then_some(Self {
            handle,
            context: ptr::null_mut(),
        })
    }

    fn listen(&mut self, changed: Changed) {
        self.context = Box::into_raw(Box::new(changed));
        // SAFETY: the handle is open, and the context outlives it.
        let error = unsafe {
            WlanRegisterNotification(
                self.handle,
                WLAN_NOTIFICATION_SOURCE_ACM,
                true,
                Some(notified),
                Some(self.context.cast_const().cast()),
                None,
                None,
            )
        };
        if error != 0 {
            log::warn!("cannot watch Wi-Fi: error {error}");
        }
    }

    /// The name of the network of the first connected interface.
    fn ssid(&self) -> Option<String> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = ptr::null_mut();
        // SAFETY: the handle is open, and the list is freed below.
        if unsafe { WlanEnumInterfaces(self.handle, None, &mut list) } != 0 || list.is_null() {
            return None;
        }
        // SAFETY: the service filled the list with as many entries as it says,
        // past the one that the type declares.
        let interfaces = unsafe {
            std::slice::from_raw_parts(
                ptr::addr_of!((*list).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>(),
                (*list).dwNumberOfItems as usize,
            )
        };
        let name = interfaces
            .iter()
            .filter(|i| i.isState == wlan_interface_state_connected)
            .find_map(|i| self.connected(&i.InterfaceGuid));
        // SAFETY: from `WlanEnumInterfaces`, and no longer borrowed.
        unsafe { WlanFreeMemory(list.cast()) };
        name
    }

    fn connected(&self, interface: &GUID) -> Option<String> {
        let mut size = 0;
        let mut data: *mut c_void = ptr::null_mut();
        // SAFETY: the handle is open, and the data is freed below.
        let error = unsafe {
            WlanQueryInterface(
                self.handle,
                interface,
                wlan_intf_opcode_current_connection,
                None,
                &mut size,
                &mut data,
                None,
            )
        };
        if error != 0 || data.is_null() {
            return None;
        }
        let name = (size as usize >= size_of::<WLAN_CONNECTION_ATTRIBUTES>())
            .then(|| {
                // SAFETY: the service returned at least one of these.
                let connection = unsafe { &*data.cast::<WLAN_CONNECTION_ATTRIBUTES>() };
                let ssid = &connection.wlanAssociationAttributes.dot11Ssid;
                let bytes = ssid.ucSSID.get(..ssid.uSSIDLength as usize)?;
                // One that is not text cannot be told apart safely.
                String::from_utf8(bytes.to_vec()).ok()
            })
            .flatten();
        // SAFETY: from `WlanQueryInterface`, and no longer borrowed.
        unsafe { WlanFreeMemory(data) };
        name
    }
}

impl Drop for Wlan {
    fn drop(&mut self) {
        // SAFETY: the handle is open. Unregistering waits for callbacks that
        // are running, so the context is unused once these return.
        unsafe {
            if !self.context.is_null() {
                WlanRegisterNotification(
                    self.handle,
                    WLAN_NOTIFICATION_SOURCE_NONE,
                    true,
                    None,
                    None,
                    None,
                    None,
                );
            }
            WlanCloseHandle(self.handle, None);
            if !self.context.is_null() {
                drop(Box::from_raw(self.context));
            }
        }
    }
}

fn capability() -> windows::core::Result<AppCapability> {
    AppCapability::Create(h!("location"))
}

/// Watches for the permission being given or taken away.
struct Access {
    capability: AppCapability,
    token: i64,
}

impl Access {
    fn watch(changed: Changed) -> windows::core::Result<Self> {
        let capability = capability()?;
        let token = capability.AccessChanged(&TypedEventHandler::<
            AppCapability,
            AppCapabilityAccessChangedEventArgs,
        >::new(move |_, _| {
            changed();
            Ok(())
        }))?;
        Ok(Self { capability, token })
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        let _ = self.capability.RemoveAccessChanged(self.token);
    }
}

/// Reports movement while it lives.
struct Movement {
    locator: Geolocator,
    token: i64,
}

impl Movement {
    fn watch(shared: Arc<Shared>) -> windows::core::Result<Self> {
        let locator = Geolocator::new()?;
        locator.SetDesiredAccuracy(PositionAccuracy::High)?;
        locator.SetMovementThreshold(100.0)?;
        let token = locator.PositionChanged(&TypedEventHandler::<
            Geolocator,
            PositionChangedEventArgs,
        >::new(move |_, args| {
            if let Some(args) = args.as_ref() {
                shared.keep(&args.Position()?)?;
            }
            Ok(())
        }))?;
        Ok(Self { locator, token })
    }
}

impl Drop for Movement {
    fn drop(&mut self) {
        let _ = self.locator.RemovePositionChanged(self.token);
    }
}

fn locate() -> windows::core::Result<Geoposition> {
    let locator = Geolocator::new()?;
    locator.SetDesiredAccuracy(PositionAccuracy::High)?;
    locator.GetGeopositionAsync()?.get()
}

fn request_access() -> windows::core::Result<GeolocationAccessStatus> {
    Geolocator::RequestAccessAsync()?.get()
}

struct System {
    shared: Arc<Shared>,
    wlan: Option<Wlan>,
    access: Option<Access>,
    movement: Option<Movement>,
}

pub fn system(changed: Changed) -> Box<dyn Source> {
    Box::new(System {
        shared: Arc::new(Shared {
            changed,
            reading: Mutex::default(),
            asking: AtomicBool::new(false),
        }),
        wlan: None,
        access: None,
        movement: None,
    })
}

impl Source for System {
    fn watch(&mut self, places: bool, location: bool) {
        if !places {
            self.wlan = None;
            self.access = None;
        } else {
            if !self.wlan.as_ref().is_some_and(|w| !w.context.is_null()) {
                self.wlan = Wlan::open();
                if let Some(wlan) = &mut self.wlan {
                    wlan.listen(self.shared.changed.clone());
                }
            }
            if self.access.is_none() {
                self.access = Access::watch(self.shared.changed.clone()).ok();
            }
        }
        if !location {
            self.movement = None;
        } else if self.movement.is_none() {
            self.movement = Movement::watch(self.shared.clone()).ok();
        }
    }

    fn permission(&mut self) -> Permission {
        match capability().and_then(|c| c.CheckAccess()) {
            Ok(AppCapabilityAccessStatus::Allowed) => Permission::Granted,
            Ok(AppCapabilityAccessStatus::UserPromptRequired) => Permission::Undetermined,
            Ok(
                AppCapabilityAccessStatus::DeniedByUser | AppCapabilityAccessStatus::DeniedBySystem,
            ) => Permission::Denied,
            // Where that cannot tell, the older question can.
            _ => match request_access() {
                Ok(GeolocationAccessStatus::Allowed) => Permission::Granted,
                Ok(GeolocationAccessStatus::Denied) => Permission::Denied,
                _ => Permission::Undetermined,
            },
        }
    }

    fn ask_permission(&mut self) {
        let changed = self.shared.changed.clone();
        // It waits for the person, so not on the monitor's thread.
        thread::spawn(move || {
            if matches!(request_access(), Ok(GeolocationAccessStatus::Denied)) {
                let opened = Command::new("explorer.exe")
                    .arg("ms-settings:privacy-location")
                    .spawn();
                if let Err(error) = opened {
                    log::warn!("cannot open the settings: {error}");
                }
            }
            changed();
        });
    }

    fn network(&mut self) -> Option<String> {
        self.wlan.as_ref()?.ssid()
    }

    fn request_fix(&mut self) {
        if self.shared.asking.swap(true, Ordering::SeqCst) {
            return;
        }
        let shared = self.shared.clone();
        thread::spawn(move || {
            if let Err(error) = locate().and_then(|p| shared.keep(&p)) {
                log::debug!("no location: {}", error.code());
            }
            shared.asking.store(false, Ordering::SeqCst);
        });
    }

    fn fix(&mut self, now: Instant) -> Option<Fix> {
        let r = (*hold(&self.shared.reading))?;
        Fix::stamped(now, r.latitude, r.longitude, r.accuracy, r.taken)
    }
}
