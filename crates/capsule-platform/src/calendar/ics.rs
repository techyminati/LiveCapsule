// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! iCalendar files, which come from the network. `calcard` reads the text and
//! steps through recurrence rules. Which occurrences were moved or removed, and
//! what a wall-clock time means in its zone, is decided here: calcard matches a
//! moved occurrence to its series only when both have the same SEQUENCE, which
//! the common calendar services do not keep.

use super::link::first_link;
use calcard::common::{timezone::Tz, PartialDateTime};
use calcard::icalendar::{
    ICalendar, ICalendarComponent, ICalendarComponentType as Kind, ICalendarEntry,
    ICalendarFrequency, ICalendarParameterName, ICalendarParameterValue,
    ICalendarParticipationStatus, ICalendarPeriod, ICalendarProperty as Property,
    ICalendarRecurrenceRule as Rule, ICalendarStatus, ICalendarValue as Value, Uri,
};
use calcard::{Entry, Parser};
use capsule_core::Meeting;
use chrono::{DateTime, Datelike, FixedOffset, NaiveDateTime, TimeZone, Timelike};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::str::FromStr;
use std::time::{Duration, Instant};

const MAX_EVENTS: usize = 20_000;
/// Per series, counted from its first occurrence: 130 years of a daily one.
const MAX_OCCURRENCES: usize = 50_000;
/// For a file made to be slow. Real calendars take milliseconds.
const MAX_EXPANDING: Duration = Duration::from_secs(5);
const MAX_TITLE: usize = 200;
const MAX_LENGTH_S: i64 = 366 * 86_400;
/// Further than any zone is from UTC, to compare wall-clock times roughly.
const ANY_OFFSET_S: i64 = 2 * 86_400;

pub struct Calendar {
    events: Vec<Event>,
}

#[derive(Clone)]
enum Zone {
    Fixed(FixedOffset),
    Named(chrono_tz::Tz),
    /// From a VTIMEZONE with a name nobody else knows: when each offset began.
    Custom(Rc<[(NaiveDateTime, FixedOffset)]>),
    /// Wherever the machine is.
    Floating,
}

#[derive(Clone)]
struct Stamp {
    at: NaiveDateTime,
    zone: Zone,
    whole_day: bool,
}

struct Event {
    uid: String,
    title: String,
    link: Option<String>,
    start: Stamp,
    end: Option<Stamp>,
    duration_s: Option<i64>,
    rule: Option<Rule>,
    added: Vec<Stamp>,
    removed: Vec<Stamp>,
    /// The occurrence of a series that this event stands in for.
    replaces: Option<Stamp>,
    and_later: bool,
    /// Cancelled, declined, or all day.
    skipped: bool,
}

/// `None` when this is not a calendar at all, such as a sign-in page.
pub fn parse(text: &str) -> Option<Calendar> {
    catch_unwind(AssertUnwindSafe(|| read(text))).unwrap_or_else(|_| {
        log::warn!("a calendar file could not be read");
        None
    })
}

fn read(text: &str) -> Option<Calendar> {
    let mut parser = Parser::new(text.trim_start_matches('\u{feff}'));
    let mut events = Vec::new();
    let mut found = false;
    // The bound is for a parser that stops moving.
    for _ in 0..MAX_EVENTS {
        match parser.entry() {
            Entry::ICalendar(calendar) => {
                found |= calendar
                    .components
                    .first()
                    .is_some_and(|c| c.component_type == Kind::VCalendar);
                read_events(&calendar, &mut events);
            }
            Entry::Eof => break,
            _ => {}
        }
    }
    found.then_some(Calendar { events })
}

fn read_events(calendar: &ICalendar, events: &mut Vec<Event>) {
    let zones = zones(calendar);
    // Google names a person's own calendar after their address, the only hint
    // in a link's file of which attendee they are.
    let owner = calendar
        .components
        .first()
        .and_then(|root| named(root, "X-WR-CALNAME"))
        .filter(|name| name.contains('@'));
    for component in &calendar.components {
        if events.len() >= MAX_EVENTS {
            return;
        }
        if component.component_type == Kind::VEvent {
            events.extend(event(component, &zones, owner.as_deref(), events.len()));
        }
    }
}

fn event(
    component: &ICalendarComponent,
    zones: &HashMap<String, Zone>,
    owner: Option<&str>,
    number: usize,
) -> Option<Event> {
    let mut start = None;
    let mut event = Event {
        uid: format!("event-{number}"),
        title: String::new(),
        link: None,
        start: Stamp {
            at: NaiveDateTime::default(),
            zone: Zone::Floating,
            whole_day: false,
        },
        end: None,
        duration_s: None,
        rule: None,
        added: Vec::new(),
        removed: Vec::new(),
        replaces: None,
        and_later: false,
        skipped: false,
    };
    for entry in &component.entries {
        let first = entry.values.first();
        match (&entry.name, first) {
            (Property::Uid, _) => event.uid = text_of(entry).unwrap_or(event.uid),
            (Property::Summary, _) => {
                let title = text_of(entry).unwrap_or_default();
                event.title = title.trim().chars().take(MAX_TITLE).collect();
            }
            (Property::Dtstart, _) => start = stamps(entry, zones).into_iter().next(),
            (Property::Dtend, _) => event.end = stamps(entry, zones).into_iter().next(),
            (Property::Duration, Some(Value::Duration(duration))) => {
                event.duration_s = Some(duration.as_seconds());
            }
            (Property::Rrule, Some(Value::RecurrenceRule(rule))) => {
                event.rule = Some(rule.as_ref().clone());
            }
            (Property::Rdate, _) => event.added.extend(stamps(entry, zones)),
            (Property::Exdate, _) => event.removed.extend(stamps(entry, zones)),
            (Property::RecurrenceId, _) => {
                event.replaces = stamps(entry, zones).into_iter().next();
                event.and_later = entry
                    .params
                    .iter()
                    .any(|p| p.name == ICalendarParameterName::Range);
            }
            (Property::Status, Some(Value::Status(ICalendarStatus::Cancelled))) => {
                event.skipped = true;
            }
            (Property::Attendee, _) => event.skipped |= declined(entry, owner),
            _ => {}
        }
    }
    event.start = start?;
    event.skipped |= event.start.whole_day
        || named(component, "X-MICROSOFT-CDO-ALLDAYEVENT")
            .is_some_and(|v| v.eq_ignore_ascii_case("TRUE"));
    event.link = link_of(component);
    Some(event)
}

fn declined(attendee: &ICalendarEntry, owner: Option<&str>) -> bool {
    let is_owner = owner
        .zip(text_of(attendee))
        .is_some_and(|(owner, address)| {
            address
                .get(..7)
                .is_some_and(|s| s.eq_ignore_ascii_case("mailto:"))
                && address
                    .get(7..)
                    .is_some_and(|a| a.eq_ignore_ascii_case(owner))
        });
    is_owner
        && attendee.params.iter().any(|p| {
            p.value == ICalendarParameterValue::Partstat(ICalendarParticipationStatus::Declined)
        })
}

/// The text of a property, whatever type the parser gave it.
fn text_of(entry: &ICalendarEntry) -> Option<String> {
    let parts: Vec<&str> = entry
        .values
        .iter()
        .filter_map(|value| match value {
            Value::Text(text) | Value::Uri(Uri::Location(text)) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(","))
}

/// A property the standard does not define, such as `X-WR-CALNAME`.
fn named(component: &ICalendarComponent, name: &str) -> Option<String> {
    component
        .entries
        .iter()
        .find(|e| matches!(&e.name, Property::Other(n) if n.eq_ignore_ascii_case(name)))
        .and_then(text_of)
}

fn link_of(component: &ICalendarComponent) -> Option<String> {
    let extensions = [
        "X-GOOGLE-CONFERENCE",
        "X-MICROSOFT-SKYPETEAMSMEETINGURL",
        "CONFERENCE",
    ];
    let standard = [
        Property::Conference,
        Property::Url,
        Property::Location,
        Property::Description,
    ];
    let fields: Vec<String> = extensions
        .iter()
        .filter_map(|name| named(component, name))
        .chain(standard.iter().flat_map(|wanted| {
            component
                .entries
                .iter()
                .filter(move |e| &e.name == wanted)
                .filter_map(text_of)
        }))
        .collect();
    first_link(fields.iter().map(String::as_str))
}

/// The times of a DTSTART, EXDATE, and the like.
fn stamps(entry: &ICalendarEntry, zones: &HashMap<String, Zone>) -> Vec<Stamp> {
    let zone = entry.tz_id().map_or(Zone::Floating, |name| {
        known_zone(name)
            .or_else(|| zones.get(name).cloned())
            .unwrap_or(Zone::Floating)
    });
    entry
        .values
        .iter()
        .filter_map(|value| {
            let time = match value {
                Value::PartialDateTime(time) => time.as_ref(),
                Value::Period(
                    ICalendarPeriod::Range { start, .. } | ICalendarPeriod::Duration { start, .. },
                ) => start,
                _ => return None,
            };
            let parsed = time.to_date_time()?;
            Some(Stamp {
                at: parsed.date_time,
                zone: parsed.offset.map_or_else(|| zone.clone(), Zone::Fixed),
                whole_day: !time.has_time(),
            })
        })
        .collect()
}

/// IANA names, Outlook's Windows names, and the usual decorations of both.
fn known_zone(name: &str) -> Option<Zone> {
    match Tz::from_str(name).ok()? {
        Tz::Tz(zone) => Some(Zone::Named(zone)),
        Tz::Fixed(offset) => Some(Zone::Fixed(offset)),
        Tz::Floating => None,
    }
}

/// What the file's own VTIMEZONE blocks define.
fn zones(calendar: &ICalendar) -> HashMap<String, Zone> {
    calendar
        .timezones()
        .filter_map(|component| {
            let name = component
                .entries
                .iter()
                .find(|e| e.name == Property::Tzid)
                .and_then(text_of)?;
            if known_zone(&name).is_some() {
                return None;
            }
            // calcard also follows the hints that name the real zone.
            let zone = match component.timezone() {
                Some((_, Tz::Tz(zone))) => Zone::Named(zone),
                _ => custom_zone(calendar, component)?,
            };
            Some((name, zone))
        })
        .take(50)
        .collect()
}

fn custom_zone(calendar: &ICalendar, zone: &ICalendarComponent) -> Option<Zone> {
    let mut changes = Vec::new();
    for id in zone.component_ids.iter().take(16) {
        let observance = calendar.components.get(*id as usize)?;
        let value = |name: &Property| {
            let entry = observance.entries.iter().find(|e| &e.name == name)?;
            match entry.values.first()? {
                Value::PartialDateTime(time) => Some(time.as_ref()),
                _ => None,
            }
        };
        let offset = value(&Property::Tzoffsetto)?;
        let seconds =
            i32::from(offset.tz_hour?) * 3600 + i32::from(offset.tz_minute.unwrap_or(0)) * 60;
        let seconds = if offset.tz_minus { -seconds } else { seconds };
        let offset = FixedOffset::east_opt(seconds)?;
        let start = value(&Property::Dtstart)?.to_date_time()?.date_time;
        let rule = observance
            .entries
            .iter()
            .find_map(|e| match e.values.first() {
                Some(Value::RecurrenceRule(rule)) => Some(rule.as_ref().clone()),
                _ => None,
            });
        match rule {
            Some(rule) => changes.extend(expand(start, rule).into_iter().map(|at| (at, offset))),
            None => changes.push((start, offset)),
        }
    }
    changes.sort_by_key(|(at, _)| *at);
    (!changes.is_empty()).then(|| Zone::Custom(changes.into()))
}

/// Unix seconds. A time skipped by a clock change means one hour later, and a
/// repeated one means its first pass, as the standard says.
fn instant_in<T: TimeZone>(zone: &T, at: NaiveDateTime) -> Option<i64> {
    let found = zone.from_local_datetime(&at).earliest().or_else(|| {
        let later = at.checked_add_signed(chrono::TimeDelta::hours(1))?;
        zone.from_local_datetime(&later).earliest()
    })?;
    Some(found.timestamp())
}

fn instant<L: TimeZone>(zone: &Zone, at: NaiveDateTime, local: &L) -> Option<i64> {
    match zone {
        Zone::Fixed(offset) => instant_in(offset, at),
        Zone::Named(zone) => instant_in(zone, at),
        Zone::Custom(changes) => {
            let passed = changes.partition_point(|(start, _)| *start <= at);
            let (_, offset) = changes.get(passed.saturating_sub(1))?;
            instant_in(offset, at)
        }
        Zone::Floating => instant_in(local, at),
    }
}

impl Stamp {
    fn instant<L: TimeZone>(&self, local: &L) -> Option<i64> {
        instant(&self.zone, self.at, local)
    }

    /// Whether an EXDATE or RECURRENCE-ID names this occurrence.
    fn names<L: TimeZone>(&self, at: NaiveDateTime, when: i64, local: &L) -> bool {
        if self.whole_day {
            self.at.date() == at.date()
        } else {
            self.instant(local) == Some(when)
        }
    }
}

/// The wall-clock time of an instant in the zone a series runs in.
fn wall_clock<L: TimeZone>(zone: &Zone, when: i64, local: &L) -> Option<NaiveDateTime> {
    let utc = DateTime::from_timestamp(when, 0)?.naive_utc();
    // Reading the UTC time as if it were local is near enough to find the offset.
    let off_by = instant(zone, utc, local)? - utc.and_utc().timestamp();
    utc.checked_sub_signed(chrono::TimeDelta::try_seconds(off_by)?)
}

fn partial(at: NaiveDateTime) -> Option<PartialDateTime> {
    Some(PartialDateTime {
        year: u16::try_from(at.year()).ok(),
        month: u8::try_from(at.month()).ok(),
        day: u8::try_from(at.day()).ok(),
        hour: u8::try_from(at.hour()).ok(),
        minute: u8::try_from(at.minute()).ok(),
        second: u8::try_from(at.second()).ok(),
        ..PartialDateTime::default()
    })
}

/// Rules no meeting has, which would build enormous lists before any limit on
/// the number of occurrences applied.
fn is_sane(rule: &Rule) -> bool {
    !matches!(
        rule.freq,
        ICalendarFrequency::Secondly | ICalendarFrequency::Minutely
    ) && rule.bysecond.len() <= 1
        && rule.byhour.len() <= 24
        && rule.byminute.len() * rule.byhour.len().max(1) <= 48
        && rule.byday.len() <= 64
        && rule.bymonthday.len() <= 62
        && rule.byyearday.len() <= 400
        && rule.byweekno.len() <= 53
        && rule.bymonth.len() <= 12
        && rule.bysetpos.len() <= 64
}

/// The wall-clock times a rule gives, from `start` on. UNTIL must already be
/// wall-clock time too.
fn expand(start: NaiveDateTime, rule: Rule) -> Vec<NaiveDateTime> {
    if !is_sane(&rule) {
        return Vec::new();
    }
    let Some(start) = partial(start) else {
        return Vec::new();
    };
    let entry = |name, value| ICalendarEntry {
        name,
        params: Vec::new(),
        values: vec![value],
    };
    let series = ICalendar {
        components: vec![ICalendarComponent {
            component_type: Kind::VEvent,
            entries: vec![
                entry(Property::Dtstart, Value::PartialDateTime(Box::new(start))),
                entry(Property::Rrule, Value::RecurrenceRule(Box::new(rule))),
            ],
            component_ids: Vec::new(),
        }],
    };
    catch_unwind(AssertUnwindSafe(|| {
        series.expand_dates(Tz::Floating, MAX_OCCURRENCES)
    }))
    .map(|expanded| {
        expanded
            .events
            .iter()
            .map(|e| e.start.naive_local())
            .collect()
    })
    .unwrap_or_default()
}

impl Event {
    fn length_s<L: TimeZone>(&self, local: &L) -> i64 {
        let length = match &self.end {
            Some(end) => end
                .instant(local)
                .zip(self.start.instant(local))
                .map_or(0, |(end, start)| end - start),
            None => self.duration_s.unwrap_or(0),
        };
        length.clamp(0, MAX_LENGTH_S)
    }

    fn meeting<L: TimeZone>(&self, occurrence: i64, start: i64, local: &L) -> Option<Meeting> {
        let ms = |s: i64| u64::try_from(s).ok()?.checked_mul(1000);
        Some(Meeting {
            id: format!("{}/{occurrence}", self.uid),
            title: self.title.clone(),
            starts_at_ms: ms(start)?,
            ends_at_ms: ms(start.checked_add(self.length_s(local))?)?,
            day: local.timestamp_opt(start, 0).single()?.day() as u8,
            link: self.link.clone(),
        })
    }
}

/// Meetings that start within the window. `local` is the machine's zone.
pub fn starting_between<L: TimeZone>(
    calendar: &Calendar,
    from_ms: u64,
    to_ms: u64,
    local: &L,
) -> Vec<Meeting> {
    let window = (from_ms / 1000) as i64..=(to_ms / 1000) as i64;
    let mut replaced: HashMap<&str, Vec<(&Stamp, &Event)>> = HashMap::new();
    for event in &calendar.events {
        if let Some(id) = &event.replaces {
            replaced.entry(&event.uid).or_default().push((id, event));
        }
    }
    let began = Instant::now();
    let mut meetings = Vec::new();
    for event in &calendar.events {
        match &event.replaces {
            Some(id) => {
                let times = id.instant(local).zip(event.start.instant(local));
                if let Some((occurrence, start)) = times {
                    if !event.skipped && window.contains(&start) {
                        meetings.extend(event.meeting(occurrence, start, local));
                    }
                }
            }
            None => {
                let overrides = replaced
                    .get(event.uid.as_str())
                    .map_or(&[][..], Vec::as_slice);
                let repeat = began.elapsed() < MAX_EXPANDING;
                series(event, repeat, overrides, &window, local, &mut meetings);
            }
        }
    }
    meetings
}

/// A single event, or every occurrence of a series that was left as it was.
fn series<L: TimeZone>(
    event: &Event,
    repeat: bool,
    overrides: &[(&Stamp, &Event)],
    window: &std::ops::RangeInclusive<i64>,
    local: &L,
    meetings: &mut Vec<Meeting>,
) {
    // "This and all later ones" moves every occurrence from some point on.
    let later: Vec<(i64, i64, &Event)> = overrides
        .iter()
        .filter(|(_, change)| change.and_later)
        .filter_map(|(id, change)| {
            let from = id.instant(local)?;
            Some((from, change.start.instant(local)? - from, *change))
        })
        .collect();
    let reach = later.iter().map(|(_, by, _)| by.saturating_abs()).max();
    let reach = reach.unwrap_or(0).saturating_add(ANY_OFFSET_S);
    let near = |at: &NaiveDateTime| {
        let at = at.and_utc().timestamp();
        at >= window.start().saturating_sub(reach) && at <= window.end().saturating_add(reach)
    };

    let repeated = if repeat {
        repeats(event, *window.start(), local)
    } else {
        Vec::new()
    };
    let mut times: Vec<(NaiveDateTime, i64)> = repeated
        .into_iter()
        .chain([event.start.at])
        .filter(near)
        .filter_map(|at| Some((at, instant(&event.start.zone, at, local)?)))
        .collect();
    times.extend(
        event
            .added
            .iter()
            .filter_map(|stamp| Some((stamp.at, stamp.instant(local)?))),
    );
    times.sort_by_key(|(_, when)| *when);
    times.dedup_by_key(|(_, when)| *when);

    for (at, when) in times {
        let gone = |stamp: &Stamp| stamp.names(at, when, local);
        if event.removed.iter().any(gone) || overrides.iter().any(|(id, _)| gone(id)) {
            continue;
        }
        let change = later
            .iter()
            .filter(|(from, _, _)| *from < when)
            .max_by_key(|(from, _, _)| *from);
        let (start, shown) = change.map_or((when, event), |(_, by, change)| {
            (when.saturating_add(*by), *change)
        });
        if !shown.skipped && window.contains(&start) {
            meetings.extend(shown.meeting(when, start, local));
        }
    }
}

/// The wall-clock times of an event's rule, if it can still give any at `from`.
fn repeats<L: TimeZone>(event: &Event, from: i64, local: &L) -> Vec<NaiveDateTime> {
    let Some(mut rule) = event.rule.clone() else {
        return Vec::new();
    };
    if let Some(until) = rule.until.take() {
        let Some(parsed) = until.to_date_time() else {
            return Vec::new();
        };
        let end = match parsed.offset {
            // UTC in the file, but the series is stepped in wall-clock time.
            Some(offset) => instant_in(&offset, parsed.date_time)
                .and_then(|when| wall_clock(&event.start.zone, when, local)),
            None if until.has_time() => Some(parsed.date_time),
            None => parsed.date_time.date().and_hms_opt(23, 59, 59),
        };
        let Some(end) = end else {
            return Vec::new();
        };
        if end.and_utc().timestamp() < from.saturating_sub(ANY_OFFSET_S) {
            return Vec::new();
        }
        rule.until = partial(end);
    }
    expand(event.start.at, rule)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Tz as Iana;

    fn ms(utc: &str) -> u64 {
        let at = NaiveDateTime::parse_from_str(utc, "%Y-%m-%d %H:%M").expect("time");
        at.and_utc().timestamp_millis() as u64
    }

    fn utc(ms: u64) -> String {
        let at = DateTime::from_timestamp_millis(ms as i64).expect("time");
        at.format("%Y-%m-%d %H:%M").to_string()
    }

    fn file(events: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n")
    }

    fn event(lines: &str) -> String {
        format!(
            "BEGIN:VEVENT\r\n{}\r\nEND:VEVENT\r\n",
            lines.replace('\n', "\r\n")
        )
    }

    fn between_in(text: &str, from: &str, to: &str, local: Iana) -> Vec<Meeting> {
        let calendar = parse(text).expect("a calendar");
        let mut found = starting_between(&calendar, ms(from), ms(to), &local);
        found.sort_by_key(|m| m.starts_at_ms);
        found
    }

    fn between(text: &str, from: &str, to: &str) -> Vec<Meeting> {
        between_in(text, from, to, Iana::UTC)
    }

    fn starts(meetings: &[Meeting]) -> Vec<String> {
        meetings.iter().map(|m| utc(m.starts_at_ms)).collect()
    }

    #[test]
    fn daily_standup_with_an_exception_and_a_moved_occurrence() {
        // The moved one has a higher SEQUENCE than the series, as services send it.
        let text = file(&format!(
            "{}{}",
            event(
                "UID:standup\nSUMMARY:Standup\nSEQUENCE:0\n\
                 DTSTART:20250106T093000Z\nDTEND:20250106T094500Z\n\
                 RRULE:FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR\nEXDATE:20260107T093000Z"
            ),
            event(
                "UID:standup\nSUMMARY:Standup (late)\nSEQUENCE:3\n\
                 RECURRENCE-ID:20260108T093000Z\n\
                 DTSTART:20260108T110000Z\nDTEND:20260108T111500Z"
            ),
        ));
        let found = between(&text, "2026-01-05 00:00", "2026-01-09 23:00");
        assert_eq!(
            starts(&found),
            [
                "2026-01-05 09:30",
                "2026-01-06 09:30",
                "2026-01-08 11:00",
                "2026-01-09 09:30"
            ]
        );
        assert_eq!(found[2].title, "Standup (late)");
        assert_eq!(found[0].ends_at_ms - found[0].starts_at_ms, 15 * 60_000);
        assert_ne!(found[0].id, found[1].id);
    }

    #[test]
    fn a_cancelled_occurrence_disappears() {
        let text = file(&format!(
            "{}{}",
            event("UID:s\nDTSTART:20260105T093000Z\nRRULE:FREQ=DAILY;COUNT=3\nDURATION:PT15M"),
            event(
                "UID:s\nSTATUS:CANCELLED\nRECURRENCE-ID:20260106T093000Z\n\
                 DTSTART:20260106T093000Z"
            ),
        ));
        let found = between(&text, "2026-01-01 00:00", "2026-02-01 00:00");
        assert_eq!(starts(&found), ["2026-01-05 09:30", "2026-01-07 09:30"]);
    }

    #[test]
    fn weekly_meeting_keeps_its_wall_clock_time_across_dst() {
        for zone in [
            "America/New_York",
            "Eastern Standard Time",
            "\"(UTC-05:00) Eastern Time (US & Canada)\"",
            "/mozilla.org/20070129_1/America/New_York",
        ] {
            let text = file(&event(&format!(
                "UID:w\nDTSTART;TZID={zone}:20260223T090000\n\
                 DTEND;TZID={zone}:20260223T100000\nRRULE:FREQ=WEEKLY;BYDAY=MO\n\
                 EXDATE;TZID={zone}:20260316T090000"
            )));
            let found = between(&text, "2026-03-01 00:00", "2026-03-24 00:00");
            assert_eq!(
                starts(&found),
                ["2026-03-02 14:00", "2026-03-09 13:00", "2026-03-23 13:00"],
                "{zone}"
            );
        }
    }

    #[test]
    fn until_in_utc_ends_a_zoned_series() {
        let text = file(&event(
            "UID:u\nDTSTART;TZID=Asia/Kolkata:20260105T090000\n\
             RRULE:FREQ=DAILY;UNTIL=20260107T033000Z",
        ));
        let found = between(&text, "2026-01-01 00:00", "2026-02-01 00:00");
        assert_eq!(
            starts(&found),
            ["2026-01-05 03:30", "2026-01-06 03:30", "2026-01-07 03:30"]
        );
        assert!(between(&text, "2027-01-01 00:00", "2027-02-01 00:00").is_empty());
    }

    #[test]
    fn a_zone_only_the_file_knows() {
        let zone = "BEGIN:VTIMEZONE\r\nTZID:Customized Time Zone\r\n\
            BEGIN:STANDARD\r\nDTSTART:16010101T020000\r\nTZOFFSETFROM:-0400\r\n\
            TZOFFSETTO:-0500\r\nRRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11\r\nEND:STANDARD\r\n\
            BEGIN:DAYLIGHT\r\nDTSTART:16010101T020000\r\nTZOFFSETFROM:-0500\r\n\
            TZOFFSETTO:-0400\r\nRRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3\r\nEND:DAYLIGHT\r\n\
            END:VTIMEZONE\r\n";
        let series = event(
            "UID:c\nDTSTART;TZID=Customized Time Zone:20260302T090000\n\
             RRULE:FREQ=WEEKLY;COUNT=2",
        );
        let text = file(&format!("{zone}{series}"));
        let found = between(&text, "2026-03-01 00:00", "2026-04-01 00:00");
        assert_eq!(starts(&found), ["2026-03-02 14:00", "2026-03-09 13:00"]);
    }

    #[test]
    fn floating_times_are_local() {
        let text = file(&event("UID:f\nDTSTART:20260105T090000\nDURATION:PT1H"));
        let found = between_in(
            &text,
            "2026-01-05 00:00",
            "2026-01-06 00:00",
            Iana::Asia__Tokyo,
        );
        assert_eq!(starts(&found), ["2026-01-05 00:00"]);
    }

    #[test]
    fn this_and_all_later_occurrences_move() {
        let text = file(&format!(
            "{}{}",
            event("UID:t\nSUMMARY:Old\nDTSTART:20260105T090000Z\nRRULE:FREQ=DAILY;COUNT=4"),
            event(
                "UID:t\nSUMMARY:New\nRECURRENCE-ID;RANGE=THISANDFUTURE:20260106T090000Z\n\
                 DTSTART:20260106T100000Z"
            ),
        ));
        let found = between(&text, "2026-01-01 00:00", "2026-02-01 00:00");
        assert_eq!(
            starts(&found),
            [
                "2026-01-05 09:00",
                "2026-01-06 10:00",
                "2026-01-07 10:00",
                "2026-01-08 10:00"
            ]
        );
        assert_eq!(found[3].title, "New");
    }

    #[test]
    fn extra_dates_are_occurrences_too() {
        let text = file(&event(
            "UID:r\nDTSTART:20260105T090000Z\nRDATE:20260107T120000Z,20260109T120000Z",
        ));
        let found = between(&text, "2026-01-01 00:00", "2026-02-01 00:00");
        assert_eq!(found.len(), 3);
    }

    #[test]
    fn skips_all_day_cancelled_and_declined_events() {
        let guest = "ATTENDEE;PARTSTAT=DECLINED:mailto:Me@Example.com";
        let text = format!(
            "BEGIN:VCALENDAR\r\nX-WR-CALNAME:me@example.com\r\n{}{}{}{}{}END:VCALENDAR\r\n",
            event("UID:1\nDTSTART;VALUE=DATE:20260105\nDTEND;VALUE=DATE:20260106"),
            event("UID:2\nDTSTART;VALUE=DATE:20260105\nRRULE:FREQ=DAILY"),
            event("UID:3\nSTATUS:CANCELLED\nDTSTART:20260105T090000Z"),
            event(&format!("UID:4\nDTSTART:20260105T090000Z\n{guest}")),
            event(
                "UID:5\nDTSTART:20260105T090000Z\n\
                 ATTENDEE;PARTSTAT=DECLINED:mailto:other@example.com"
            ),
        );
        let found = between(&text, "2026-01-05 00:00", "2026-01-06 00:00");
        assert_eq!(found.len(), 1);
        assert!(found[0].id.starts_with("5/"));
    }

    #[test]
    fn unfolds_and_unescapes_text_and_finds_the_link() {
        let text = file(&event(
            "UID:l\nSUMMARY:Plans\\, budgets\\; and a very long ti\n tle\n\
             DTSTART:20260105T090000Z\nLOCATION:Room 2\n\
             DESCRIPTION:Agenda\\nhttps://us02web.zoom.us/j/12345?pwd=abc\\nSee you",
        ));
        let found = between(&text, "2026-01-05 00:00", "2026-01-06 00:00");
        assert_eq!(found[0].title, "Plans, budgets; and a very long title");
        assert_eq!(
            found[0].link.as_deref(),
            Some("https://us02web.zoom.us/j/12345?pwd=abc")
        );
    }

    #[test]
    fn conference_properties_come_first() {
        for property in [
            "X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij",
            "X-MICROSOFT-SKYPETEAMSMEETINGURL:https://teams.microsoft.com/l/meetup-join/1",
            "CONFERENCE;VALUE=URI:https://meet.jit.si/room",
        ] {
            let text = file(&event(&format!(
                "UID:p\nDTSTART:20260105T090000Z\nLOCATION:https://zoom.us/j/1\n{property}"
            )));
            let found = between(&text, "2026-01-05 00:00", "2026-01-06 00:00");
            let link = found[0].link.as_deref().expect("a link");
            assert!(property.ends_with(link), "{property} gave {link}");
        }
    }

    #[test]
    fn endless_rules_are_bounded() {
        let text = file(&format!(
            "{}{}",
            event("UID:d\nDTSTART:19700101T090000Z\nRRULE:FREQ=DAILY"),
            event("UID:h\nDTSTART:19700101T000000Z\nRRULE:FREQ=HOURLY"),
        ));
        let found = between(&text, "2026-01-05 00:00", "2026-01-05 23:59");
        // The hourly one passes the limit on occurrences long before 2026.
        assert_eq!(starts(&found), ["2026-01-05 09:00"]);
    }

    #[test]
    fn hostile_rules_neither_hang_nor_panic() {
        let every: String = (0..60).map(|n| n.to_string()).collect::<Vec<_>>().join(",");
        let rules = [
            "FREQ=SECONDLY".to_string(),
            "FREQ=MINUTELY;BYMONTH=2;BYMONTHDAY=30".to_string(),
            format!("FREQ=YEARLY;BYHOUR=1,2,3;BYMINUTE={every};BYSECOND={every}"),
            "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30".to_string(),
            "FREQ=DAILY;INTERVAL=0".to_string(),
            "FREQ=YEARLY;INTERVAL=65535".to_string(),
            "FREQ=MONTHLY;BYSETPOS=400;BYDAY=MO".to_string(),
            "FREQ=WEEKLY;COUNT=4294967295;UNTIL=99991231T235959Z".to_string(),
            "FREQ=NEVER".to_string(),
        ];
        let events: String = rules
            .iter()
            .enumerate()
            .map(|(n, rule)| event(&format!("UID:{n}\nDTSTART:20260101T000000Z\nRRULE:{rule}")))
            .collect();
        let began = Instant::now();
        between(&file(&events), "2026-01-05 00:00", "2026-01-06 00:00");
        assert!(began.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn garbage_is_not_a_calendar() {
        for text in [
            "",
            "<!DOCTYPE html><title>Sign in</title>",
            "\u{0}\u{1}\u{2}::::;;;;",
        ] {
            assert!(parse(text).is_none(), "{text:?}");
        }
        for text in [
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:99999999T999999\r\nRRULE:;;=;\r\n",
            "BEGIN:VCALENDAR\r\nEND:VEVENT\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDURATION:P999999999W",
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20260105T090000Z\r\nDURATION:P4294967295W\r\n",
        ] {
            if let Some(calendar) = parse(text) {
                starting_between(&calendar, 0, u64::MAX, &Iana::UTC);
            }
        }
        let nested = format!("BEGIN:VCALENDAR\r\n{}", "BEGIN:VEVENT\r\n".repeat(50_000));
        parse(&nested);
    }
}
