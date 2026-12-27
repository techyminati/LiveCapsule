// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The calendars of the Mac's own accounts, through EventKit.

use super::link::first_link;
use super::{choose, Message, Source, DAY_MS};
use block2::RcBlock;
use capsule_core::{Meeting, MEETING_LATE_MS};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject};
use objc2::{sel, AnyThread};
use objc2_event_kit::{
    EKAuthorizationStatus, EKEntityType, EKEvent, EKEventStatus, EKEventStore,
    EKEventStoreChangedNotification, EKParticipantStatus,
};
use objc2_foundation::{
    NSBundle, NSCalendar, NSCalendarUnit, NSDate, NSError, NSNotification, NSNotificationCenter,
    NSString,
};
use std::ptr::NonNull;
use std::sync::mpsc::Sender;

type Observer = Retained<ProtocolObject<dyn NSObjectProtocol>>;

pub(super) struct Calendar {
    messages: Sender<Message>,
    /// Kept while the person has not answered the permission prompt.
    asking: Option<Retained<EKEventStore>>,
    /// Made only once access is granted: an older store would not see it.
    store: Option<(Retained<EKEventStore>, Observer)>,
    complained: bool,
}

impl Calendar {
    pub(super) fn new(messages: Sender<Message>) -> Self {
        Self {
            messages,
            asking: None,
            store: None,
            complained: false,
        }
    }

    fn complain(&mut self, why: &str) {
        if !self.complained {
            self.complained = true;
            log::warn!("the next meeting is not shown: {why}");
        }
    }

    fn ask(&mut self) {
        if self.asking.is_some() {
            return;
        }
        // macOS ends a process that asks without saying why, as a bare binary
        // outside the app bundle would.
        let full = can_ask_for_full_access();
        let key = if full {
            "NSCalendarsFullAccessUsageDescription"
        } else {
            "NSCalendarsUsageDescription"
        };
        let key = NSString::from_str(key);
        if NSBundle::mainBundle()
            .objectForInfoDictionaryKey(&key)
            .is_none()
        {
            self.complain("calendar access can only be asked for from the app bundle");
            return;
        }
        let messages = self.messages.clone();
        let done = RcBlock::new(move |_granted: Bool, _error: *mut NSError| {
            let _ = messages.send(Message::Changed);
        });
        // SAFETY: plain initializer of a new store.
        let store = unsafe { EKEventStore::init(EKEventStore::alloc()) };
        let done = RcBlock::as_ptr(&done);
        if full {
            // SAFETY: the store responds to this, and it copies the block.
            unsafe { store.requestFullAccessToEventsWithCompletion(done) };
        } else {
            // SAFETY: as above, for macOS before 14.
            #[allow(deprecated)]
            unsafe {
                store.requestAccessToEntityType_completion(EKEntityType::Event, done)
            };
        }
        self.asking = Some(store);
    }

    fn open(&self) -> (Retained<EKEventStore>, Observer) {
        // SAFETY: plain initializer of a new store.
        let store = unsafe { EKEventStore::init(EKEventStore::alloc()) };
        let messages = self.messages.clone();
        let changed = RcBlock::new(move |_: NonNull<NSNotification>| {
            let _ = messages.send(Message::Changed);
        });
        let sender: &AnyObject = &store;
        // SAFETY: the block only sends on a channel, which any thread may do,
        // and the center keeps its own copy until the observer is removed.
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(EKEventStoreChangedNotification),
                Some(sender),
                None,
                &changed,
            )
        };
        (store, observer)
    }
}

/// macOS 14 added a new way to ask and retired the old one.
fn can_ask_for_full_access() -> bool {
    // SAFETY: asks the class about a selector, which is always allowed.
    unsafe {
        objc2::msg_send![
            objc2::class!(EKEventStore),
            instancesRespondToSelector: sel!(requestFullAccessToEventsWithCompletion:)
        ]
    }
}

impl Source for Calendar {
    fn next(&mut self, now: u64) -> Option<Meeting> {
        autoreleasepool(|_| {
            // SAFETY: reads the permission without asking for it.
            let status =
                unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
            // Before macOS 14 the same value was called "authorized".
            if status == EKAuthorizationStatus::FullAccess {
                self.asking = None;
                if self.store.is_none() {
                    self.store = Some(self.open());
                }
                let (store, _) = self.store.as_ref()?;
                return choose(&meetings(store, now), now);
            }
            if status == EKAuthorizationStatus::NotDetermined {
                self.ask();
            } else {
                self.complain("no access to calendars, see System Settings, Privacy & Security");
            }
            None
        })
    }

    fn off(&mut self) {
        if let Some((_, observer)) = self.store.take() {
            let observer: &ProtocolObject<dyn NSObjectProtocol> = &observer;
            let observer: &AnyObject = observer.as_ref();
            // SAFETY: the token this center returned, removed once.
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(observer) };
        }
    }
}

fn date(ms: u64) -> Retained<NSDate> {
    NSDate::dateWithTimeIntervalSince1970(ms as f64 / 1000.0)
}

fn ms(date: &NSDate) -> u64 {
    // A float to integer cast saturates, so a date before 1970 reads as zero.
    (date.timeIntervalSince1970() * 1000.0) as u64
}

fn meetings(store: &EKEventStore, now: u64) -> Vec<Meeting> {
    let from = date(now.saturating_sub(MEETING_LATE_MS));
    let to = date(now.saturating_add(DAY_MS));
    // SAFETY: two valid dates; no calendars means all of them.
    let predicate =
        unsafe { store.predicateForEventsWithStartDate_endDate_calendars(&from, &to, None) };
    // SAFETY: the predicate came from the same store.
    let events = unsafe { store.eventsMatchingPredicate(&predicate) };
    events.iter().filter_map(|event| meeting(&event)).collect()
}

fn meeting(event: &EKEvent) -> Option<Meeting> {
    // SAFETY: property reads on an event this thread's store just returned.
    unsafe {
        if event.isAllDay() || event.status() == EKEventStatus::Canceled || declined(event) {
            return None;
        }
        let starts_at_ms = ms(&event.startDate());
        // Occurrences of a series share the identifier.
        let occurrence = event.occurrenceDate().map_or(starts_at_ms, |d| ms(&d));
        let url = event
            .URL()
            .and_then(|url| url.absoluteString())
            .map(|s| s.to_string());
        let location = event.location().map(|s| s.to_string());
        let notes = event.notes().map(|s| s.to_string());
        Some(Meeting {
            id: format!("{}/{occurrence}", event.calendarItemIdentifier()),
            title: event.title().to_string(),
            starts_at_ms,
            ends_at_ms: ms(&event.endDate()),
            day: NSCalendar::currentCalendar()
                .component_fromDate(NSCalendarUnit::Day, &event.startDate()) as u8,
            link: first_link(
                [&url, &location, &notes]
                    .into_iter()
                    .flatten()
                    .map(|s| &**s),
            ),
        })
    }
}

fn declined(event: &EKEvent) -> bool {
    // SAFETY: property reads, as in `meeting`.
    unsafe {
        event.attendees().is_some_and(|people| {
            people.iter().any(|person| {
                person.isCurrentUser()
                    && person.participantStatus() == EKParticipantStatus::Declined
            })
        })
    }
}
