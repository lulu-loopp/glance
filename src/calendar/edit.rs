//! A change made to an event in Glance (its title, its place, its colour, when it is, or the event taken away), made to
//! a calendar as iCalendar holds it: the local calendar's file (see `store::change`). A repeating event's change is
//! made to the one time it was made from (an exception of the series, a RECURRENCE-ID: its other times as they were,
//! one taken away, an EXDATE) or to every time (the series and its exceptions).
//!
//! Every event changed is marked so (LAST-MODIFIED and DTSTAMP now, SEQUENCE one on), as a calendar app that reads it
//! after asks. Times are written in this PC's zone (defined in the calendar where it is not), days as days, a floating
//! time (no zone) as one still.

use super::events::{self, Slot, When, Zones};
use super::ics::{self, Component, Property};
use super::local;
use super::values::{self, Moment, Wall};
use super::zone;

/// What is set on an event.
#[derive(Clone, PartialEq, Debug)]
pub enum Field {
    Title(String),
    Place(String),
    /// One of the event colours (see `store::COLOURS`), or none: its calendar's.
    Colour(Option<u8>),
    When(When),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Change {
    Set(Field),
    Delete,
}

/// Which of a repeating event's times a change is made to: the one it was made from, or all of them. (An event that
/// does not repeat has one.)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    One,
    All,
}

/// The event `uid`'s time at `slot`, shown `shown` (its exception's, where it has one), changed in `calendar` by
/// `change`, made to `scope`. Whether it was found.
pub fn apply(calendar: &mut Component, uid: &str, slot: Slot, shown: When, scope: Scope, change: &Change) -> bool {
    let zones = Zones::of(calendar);
    let Some(master) = calendar.components.iter().position(|c| is(c, uid, None, &zones)) else { return apply_alone(calendar, uid, slot, &zones, change) };
    let repeats = calendar.components[master].properties.iter().any(|p| p.name == "RRULE" || p.name == "RDATE");
    match (change, repeats && scope == Scope::One) {
        (Change::Delete, false) => local::remove(calendar, uid),
        (Change::Delete, true) => {
            let Some(at) = slot_moment(&calendar.components[master], slot, &zones) else { return false };
            local::exclude(calendar, uid, &at);
        }
        (Change::Set(field), true) => {
            let Some(at) = slot_moment(&calendar.components[master], slot, &zones) else { return false };
            let mut exception = match calendar.components.iter().position(|c| is(c, uid, Some(slot), &zones)) {
                Some(found) => calendar.components.remove(found),
                None => exception_of(&calendar.components[master], at, shown),
            };
            set(&mut exception, field);
            marked(&mut exception);
            local::put(calendar, exception);
        }
        (Change::Set(field), false) => {
            if let (Field::When(to), true) = (field, repeats) {
                move_series(calendar, uid, shown, *to, &zones);
            } else {
                for event in calendar.components.iter_mut().filter(|c| of_uid(c, uid)) {
                    set(event, field);
                    marked(event);
                }
            }
        }
    }
    zone_defined(calendar);
    true
}

/// `apply` where the event has no series written (only exceptions of one, as an invitation to one time of it comes):
/// the one of `slot` changed, or taken away.
fn apply_alone(calendar: &mut Component, uid: &str, slot: Slot, zones: &Zones, change: &Change) -> bool {
    let Some(found) = calendar.components.iter().position(|c| is(c, uid, Some(slot), zones)) else { return false };
    match change {
        Change::Delete => {
            calendar.components.remove(found);
        }
        Change::Set(field) => {
            set(&mut calendar.components[found], field);
            marked(&mut calendar.components[found]);
        }
    }
    zone_defined(calendar);
    true
}

/// Whether `event` is an event of `uid`.
fn of_uid(event: &Component, uid: &str) -> bool {
    event.name == "VEVENT" && event.property("UID").is_some_and(|p| p.value.trim() == uid)
}

/// Whether `event` is the one of `uid` at `recurrence` (none: the series itself).
fn is(event: &Component, uid: &str, recurrence: Option<Slot>, zones: &Zones) -> bool {
    of_uid(event, uid) && event.property("RECURRENCE-ID").and_then(values::moment).and_then(|m| events::slot_of(&m, zones)) == recurrence
}

/// `slot` written as `master`'s DTSTART is (a day, a floating time, a UTC time, a zone's): as its RECURRENCE-ID or
/// EXDATE names it.
fn slot_moment(master: &Component, slot: Slot, zones: &Zones) -> Option<Moment> {
    let start = master.property("DTSTART").and_then(values::moment)?;
    Some(match (slot, start) {
        (Slot::Day(day), _) => Moment::Date(day),
        (Slot::Floating(wall), _) => Moment::Floating(wall),
        (Slot::Instant(utc), Moment::Zoned(_, name)) => Moment::Zoned(zone::wall_of(zones.zone(&name)?.as_ref(), utc), name),
        (Slot::Instant(utc), _) => Moment::Utc(utc),
    })
}

/// The exception of `master` for its time `at` (as its DTSTART is written), `shown` as that time was: the series' own
/// but its rules, at that time.
fn exception_of(master: &Component, at: Moment, shown: When) -> Component {
    let mut exception = master.clone();
    exception.properties.retain(|p| !matches!(p.name.as_str(), "RRULE" | "RDATE" | "EXDATE" | "EXRULE" | "RECURRENCE-ID"));
    exception.components.clear();
    exception.properties.push(values::written("RECURRENCE-ID", &at));
    set_when(&mut exception, shown);
    exception
}

/// `field` set on `event`.
fn set(event: &mut Component, field: &Field) {
    let text = |name: &str, value: &str| (!value.trim().is_empty()).then(|| Property { name: name.into(), parameters: Vec::new(), value: ics::text_written(value.trim()) });
    match field {
        Field::Title(title) => local::set(event, "SUMMARY", text("SUMMARY", title)),
        Field::Place(place) => local::set(event, "LOCATION", text("LOCATION", place)),
        Field::Colour(colour) => local::set(event, "X-GLANCE-COLOR", colour.map(|colour| Property { name: "X-GLANCE-COLOR".into(), parameters: Vec::new(), value: colour.to_string() })),
        Field::When(when) => set_when(event, *when),
    }
}

/// `event` made to be `when`: whole days as days, a time this PC's zone's, a floating one floating still.
fn set_when(event: &mut Component, when: When) {
    let (start, end) = written_when(when);
    local::set(event, "DURATION", None);
    local::set(event, "DTSTART", Some(values::written("DTSTART", &start)));
    local::set(event, "DTEND", Some(values::written("DTEND", &end)));
}

/// `when` as its start and end are written.
fn written_when(when: When) -> (Moment, Moment) {
    match when {
        When::Days { first, end } => (Moment::Date(first), Moment::Date(end)),
        When::Floating { start, end } => (Moment::Floating(start), Moment::Floating(end)),
        When::Timed { start, end } => {
            let here = zone::windows_zones::this_pc();
    let here = here.as_ref();
            let name = zone::windows_zones::this_pc_name();
            (Moment::Zoned(zone::wall_of(here, start), name.clone()), Moment::Zoned(zone::wall_of(here, end), name))
        }
    }
}

/// The series `uid` made to come at the time of day, and as long, as its time shown `from` is changed to `to` (on its
/// own days moved as many days as that one is): its start, its end, the times its rules end and the times taken out of
/// it moved so, as its exceptions are (each by the time it had in the series).
fn move_series(calendar: &mut Component, uid: &str, from: When, to: When, zones: &Zones) {
    let Some(master) = calendar.components.iter().position(|c| is(c, uid, None, zones)) else { return };
    let Some(start) = calendar.components[master].property("DTSTART").and_then(values::moment) else { return };
    let here = zone::windows_zones::this_pc();
    let here = here.as_ref();
    let wall_of = |moment: &Moment| -> Option<Wall> {
        Some(match moment {
            Moment::Date(day) => values::wall(*day, 0),
            Moment::Floating(wall) => *wall,
            Moment::Utc(utc) => zone::wall_of(here, *utc),
            Moment::Zoned(wall, name) => zone::wall_of(here, zone::instant(zones.zone(name)?.as_ref(), *wall)),
        })
    };
    let (from_start, _) = written_when(from);
    let (to_start, to_end) = written_when(to);
    let (Some(from_wall), Some(to_wall), Some(to_end_wall)) = (wall_of(&from_start), wall_of(&to_start), wall_of(&to_end)) else { return };
    let days = to_day(to_wall) - to_day(from_wall);
    let length = to_end_wall - to_wall;
    let time_of_day = values::seconds_of(to_wall);
    // A time of the series, as its day (moved), at the time `to` comes, written as `to` is.
    let moved = |moment: &Moment| -> Option<Moment> {
        let day = values::day_of(wall_of(moment)?).plus(days);
        Some(match to {
            When::Days { .. } => Moment::Date(day),
            When::Floating { .. } => Moment::Floating(values::wall(day, time_of_day)),
            When::Timed { .. } => Moment::Zoned(values::wall(day, time_of_day), zone::windows_zones::this_pc_name()),
        })
    };
    let end_of = |start: &Moment| -> Option<Moment> {
        Some(match (start, to) {
            (Moment::Date(day), When::Days { first, end }) => Moment::Date(day.plus(end.number() - first.number())),
            (Moment::Floating(wall), _) => Moment::Floating(wall + length),
            (Moment::Zoned(wall, name), _) => Moment::Zoned(zone::wall_of(here, zone::instant(here, *wall) + length), name.clone()),
            _ => return None,
        })
    };
    let Some(new_start) = moved(&start) else { return };
    let Some(new_end) = end_of(&new_start) else { return };
    let series = &mut calendar.components[master];
    local::set(series, "DURATION", None);
    local::set(series, "DTSTART", Some(values::written("DTSTART", &new_start)));
    local::set(series, "DTEND", Some(values::written("DTEND", &new_end)));
    for rule in series.properties.iter_mut().filter(|p| p.name == "RRULE") {
        rule.value = rule
            .value
            .split(';')
            .map(|part| match part.split_once('=') {
                Some((name, until)) if name.eq_ignore_ascii_case("UNTIL") => {
                    let until = values::date_time(until).map(|(wall, utc)| if utc { Moment::Utc(wall) } else { Moment::Floating(wall) }).or_else(|| values::date(until).map(Moment::Date));
                    // (UNTIL of the kind DTSTART is: a day, a floating time, else UTC.)
                    match until.and_then(|until| moved(&until)) {
                        Some(Moment::Zoned(wall, _)) => format!("UNTIL={}", values::written("UNTIL", &Moment::Utc(zone::instant(here, wall))).value),
                        Some(moment) => format!("UNTIL={}", values::written("UNTIL", &moment).value),
                        None => part.to_string(),
                    }
                }
                _ => part.to_string(),
            })
            .collect::<Vec<_>>()
            .join(";");
    }
    for property in series.properties.iter_mut().filter(|p| p.name == "EXDATE" || p.name == "RDATE") {
        let moments: Vec<Moment> = values::moments(property).iter().filter_map(|m| moved(m)).collect();
        if let Some(first) = moments.first() {
            let mut written = values::written(&property.name, first);
            written.value = moments.iter().map(|m| values::written(&property.name, m).value).collect::<Vec<_>>().join(",");
            *property = written;
        }
    }
    marked(series);
    for exception in calendar.components.iter_mut().filter(|c| of_uid(c, uid) && c.property("RECURRENCE-ID").is_some()) {
        if let Some(moved) = exception.property("RECURRENCE-ID").and_then(values::moment).and_then(|m| moved(&m)) {
            local::set(exception, "RECURRENCE-ID", Some(values::written("RECURRENCE-ID", &moved)));
            marked(exception);
        }
    }
}

fn to_day(wall: Wall) -> i64 {
    values::day_of(wall).number()
}

/// A new event, `uid`, titled `title`, `when`: written as a change to one is (its times this PC's zone's, or days),
/// made now (DTSTAMP, CREATED and LAST-MODIFIED), its SEQUENCE the first.
pub fn new_event(uid: &str, title: &str, when: When) -> Component {
    let now = local::now_text();
    let plain = |name: &str, value: String| Property { name: name.into(), parameters: Vec::new(), value };
    let mut event = Component { name: "VEVENT".into(), properties: vec![plain("UID", uid.into()), plain("DTSTAMP", now.clone()), plain("CREATED", now.clone()), plain("LAST-MODIFIED", now), plain("SEQUENCE", "0".into())], components: Vec::new() };
    set(&mut event, &Field::Title(title.into()));
    set_when(&mut event, when);
    event
}

/// `event` added to `calendar` (where one of its UID is, in its place), this PC's zone defined in it where its times
/// are in that zone.
pub fn add(calendar: &mut Component, event: Component) {
    local::put(calendar, event);
    zone_defined(calendar);
}

/// `event` marked as changed now: LAST-MODIFIED and DTSTAMP now, SEQUENCE one on.
fn marked(event: &mut Component) {
    let now = local::now_text();
    let sequence = event.property("SEQUENCE").and_then(|p| p.value.trim().parse::<u32>().ok()).map_or(1, |n| n + 1);
    local::set(event, "SEQUENCE", Some(Property { name: "SEQUENCE".into(), parameters: Vec::new(), value: sequence.to_string() }));
    local::set(event, "LAST-MODIFIED", Some(Property { name: "LAST-MODIFIED".into(), parameters: Vec::new(), value: now.clone() }));
    local::set(event, "DTSTAMP", Some(Property { name: "DTSTAMP".into(), parameters: Vec::new(), value: now }));
}

/// This PC's zone defined in `calendar`, where a time written in it now is in it.
fn zone_defined(calendar: &mut Component) {
    let name = zone::windows_zones::this_pc_name();
    let used = calendar.components.iter().filter(|c| c.name == "VEVENT").flat_map(|c| c.properties.iter()).any(|p| p.parameter("TZID") == Some(name.as_str()));
    if used {
        local::define(calendar, &name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::events::{expand, records, Range};
    use crate::calendar::values::Utc;
    use crate::todo::Day;

    fn calendar(events: &str) -> Component {
        let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n");
        ics::read(text.as_bytes()).unwrap().remove(0)
    }

    fn day(y: i32, m: u32, d: u32) -> Day {
        Day::of(y, m, d).unwrap()
    }

    fn utc(y: i32, m: u32, d: u32, h: i64, min: i64) -> Utc {
        values::wall(day(y, m, d), h * 3600 + min * 60)
    }

    /// Each time of the calendar's events in December 2026: its title and when it is.
    fn times(calendar: &Component) -> Vec<(String, When)> {
        // (Written as text and read again, as the file is.)
        let calendar = ics::read(ics::written(std::slice::from_ref(calendar)).as_bytes()).unwrap().remove(0);
        let zones = Zones::of(&calendar);
        let here = zone::windows_zones::this_pc();
        let range = Range { from: day(2026, 12, 1), to: day(2027, 1, 1), here: here.as_ref() };
        let mut all: Vec<(String, When)> = records(&calendar).iter().flat_map(|record| expand(record, &zones, &range).occurrences).map(|o| (o.title, o.when)).collect();
        all.sort_by_key(|(_, when)| events::sort_key(when, here.as_ref()));
        all
    }

    fn timed(start: Utc, end: Utc) -> When {
        When::Timed { start, end }
    }

    const WEEKLY: &str = "BEGIN:VEVENT\r\nUID:w\r\nSUMMARY:Seminar\r\nDTSTART:20261201T140000Z\r\nDTEND:20261201T150000Z\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\nEND:VEVENT\r\n";

    #[test]
    fn an_event_that_does_not_repeat_is_changed_and_taken_away() {
        let mut calendar = calendar("BEGIN:VEVENT\r\nUID:a\r\nSUMMARY:Lunch\r\nDTSTART:20261203T040000Z\r\nDTEND:20261203T050000Z\r\nEND:VEVENT\r\n");
        let shown = timed(utc(2026, 12, 3, 4, 0), utc(2026, 12, 3, 5, 0));
        let slot = Slot::Instant(utc(2026, 12, 3, 4, 0));
        assert!(apply(&mut calendar, "a", slot, shown, Scope::One, &Change::Set(Field::Title("Lunch, with notes; and more".into()))));
        assert!(apply(&mut calendar, "a", slot, shown, Scope::One, &Change::Set(Field::Place("Room 2".into()))));
        assert!(apply(&mut calendar, "a", slot, shown, Scope::One, &Change::Set(Field::Colour(Some(6)))));
        let event = calendar.components.iter().find(|c| c.name == "VEVENT").unwrap();
        assert_eq!(event.text("SUMMARY").as_deref(), Some("Lunch, with notes; and more"));
        assert_eq!(event.text("LOCATION").as_deref(), Some("Room 2"));
        assert_eq!(event.property("X-GLANCE-COLOR").map(|p| p.value.as_str()), Some("6"));
        assert_eq!(event.property("SEQUENCE").map(|p| p.value.as_str()), Some("3"));
        // Moved to the next day, a half hour longer: one time still, then.
        let later = timed(utc(2026, 12, 4, 6, 0), utc(2026, 12, 4, 7, 30));
        assert!(apply(&mut calendar, "a", slot, shown, Scope::All, &Change::Set(Field::When(later))));
        assert_eq!(times(&calendar), vec![("Lunch, with notes; and more".to_string(), later)]);
        // A place written empty is taken away.
        let moved = Slot::Instant(utc(2026, 12, 4, 6, 0));
        assert!(apply(&mut calendar, "a", moved, later, Scope::One, &Change::Set(Field::Place("  ".into()))));
        assert!(calendar.components.iter().find(|c| c.name == "VEVENT").unwrap().property("LOCATION").is_none());
        assert!(apply(&mut calendar, "a", moved, later, Scope::One, &Change::Delete));
        assert!(times(&calendar).is_empty());
        // One no longer there is not found.
        assert!(!apply(&mut calendar, "a", slot, shown, Scope::One, &Change::Delete));
    }

    #[test]
    fn one_time_of_a_series_is_changed_alone() {
        let mut calendar = calendar(WEEKLY);
        let second = timed(utc(2026, 12, 8, 14, 0), utc(2026, 12, 8, 15, 0));
        let slot = Slot::Instant(utc(2026, 12, 8, 14, 0));
        assert!(apply(&mut calendar, "w", slot, second, Scope::One, &Change::Set(Field::Title("Seminar (moved)".into()))));
        let moved = timed(utc(2026, 12, 9, 6, 0), utc(2026, 12, 9, 7, 0));
        // (Changed again: its exception changed, none more made.)
        assert!(apply(&mut calendar, "w", slot, second, Scope::One, &Change::Set(Field::When(moved))));
        assert_eq!(calendar.components.iter().filter(|c| c.name == "VEVENT").count(), 2);
        let found = times(&calendar);
        assert_eq!(found.len(), 4);
        assert_eq!(found[1], ("Seminar (moved)".to_string(), moved));
        assert_eq!(found[2], ("Seminar".to_string(), timed(utc(2026, 12, 15, 14, 0), utc(2026, 12, 15, 15, 0))));
        // Its third time taken away alone.
        assert!(apply(&mut calendar, "w", Slot::Instant(utc(2026, 12, 15, 14, 0)), found[2].1, Scope::One, &Change::Delete));
        let whens: Vec<When> = times(&calendar).into_iter().map(|(_, when)| when).collect();
        assert_eq!(whens, vec![timed(utc(2026, 12, 1, 14, 0), utc(2026, 12, 1, 15, 0)), moved, timed(utc(2026, 12, 22, 14, 0), utc(2026, 12, 22, 15, 0))]);
        // The moved one taken away: its exception goes, and its time is taken out of the series.
        assert!(apply(&mut calendar, "w", slot, moved, Scope::One, &Change::Delete));
        assert_eq!(times(&calendar).len(), 2);
        assert_eq!(calendar.components.iter().filter(|c| c.name == "VEVENT").count(), 1);
    }

    #[test]
    fn every_time_of_a_series_is_changed_together() {
        let mut calendar = calendar(&format!("{WEEKLY}BEGIN:VEVENT\r\nUID:w\r\nRECURRENCE-ID:20261208T140000Z\r\nSUMMARY:Seminar (room B)\r\nDTSTART:20261208T160000Z\r\nDTEND:20261208T170000Z\r\nEND:VEVENT\r\n"));
        let first = timed(utc(2026, 12, 1, 14, 0), utc(2026, 12, 1, 15, 0));
        let slot = Slot::Instant(utc(2026, 12, 1, 14, 0));
        assert!(apply(&mut calendar, "w", slot, first, Scope::All, &Change::Set(Field::Colour(Some(2)))));
        assert!(calendar.components.iter().filter(|c| c.name == "VEVENT").all(|c| c.property("X-GLANCE-COLOR").is_some_and(|p| p.value == "2")));
        // A day later, at 06:00, half an hour long: every time so, the one its exception moved still its own.
        let to = timed(utc(2026, 12, 2, 6, 0), utc(2026, 12, 2, 6, 30));
        assert!(apply(&mut calendar, "w", slot, first, Scope::All, &Change::Set(Field::When(to))));
        let found = times(&calendar);
        assert_eq!(found.len(), 4);
        assert_eq!(found[0].1, to);
        assert_eq!(found[1].0, "Seminar (room B)");
        assert_eq!(found[3].1, timed(utc(2026, 12, 23, 6, 0), utc(2026, 12, 23, 6, 30)));
        // The series taken away, its exception with it.
        assert!(apply(&mut calendar, "w", slot, to, Scope::All, &Change::Delete));
        assert!(times(&calendar).is_empty());
    }

    #[test]
    fn a_series_until_a_time_keeps_its_last_time_as_it_moves() {
        let mut calendar = calendar("BEGIN:VEVENT\r\nUID:d\r\nSUMMARY:Run\r\nDTSTART:20261201T000000Z\r\nDTEND:20261201T010000Z\r\nRRULE:FREQ=DAILY;UNTIL=20261205T000000Z\r\nEXDATE:20261203T000000Z\r\nEND:VEVENT\r\n");
        let first = timed(utc(2026, 12, 1, 0, 0), utc(2026, 12, 1, 1, 0));
        let to = timed(utc(2026, 12, 1, 9, 0), utc(2026, 12, 1, 10, 0));
        assert!(apply(&mut calendar, "d", Slot::Instant(utc(2026, 12, 1, 0, 0)), first, Scope::All, &Change::Set(Field::When(to))));
        let starts: Vec<When> = times(&calendar).into_iter().map(|(_, when)| when).collect();
        // The 1st, 2nd, 4th and 5th (the 3rd taken out still), at 09:00 now.
        let at = |d: u32| timed(utc(2026, 12, d, 9, 0), utc(2026, 12, d, 10, 0));
        assert_eq!(starts, vec![at(1), at(2), at(4), at(5)]);
    }

    #[test]
    fn a_series_of_whole_days_is_made_one_of_times() {
        let mut calendar = calendar("BEGIN:VEVENT\r\nUID:h\r\nSUMMARY:Gym\r\nDTSTART;VALUE=DATE:20261207\r\nDTEND;VALUE=DATE:20261208\r\nRRULE:FREQ=WEEKLY;UNTIL=20261221\r\nEND:VEVENT\r\n");
        let first = When::Days { first: day(2026, 12, 7), end: day(2026, 12, 8) };
        let here = zone::windows_zones::this_pc();
        let at = |d: u32, h: i64| zone::instant(here.as_ref(), values::wall(day(2026, 12, d), h * 3600));
        let to = timed(at(7, 18), at(7, 19));
        assert!(apply(&mut calendar, "h", Slot::Day(day(2026, 12, 7)), first, Scope::All, &Change::Set(Field::When(to))));
        let whens: Vec<When> = times(&calendar).into_iter().map(|(_, when)| when).collect();
        assert_eq!(whens, vec![to, timed(at(14, 18), at(14, 19)), timed(at(21, 18), at(21, 19))]);
    }

    /// A new event comes once, as it was made: an hour in this PC's zone (the zone defined in the calendar, once for
    /// two such), whole days as days. Its title written as text is (a comma kept). Made now, its SEQUENCE the first.
    #[test]
    fn a_new_event_comes_once_as_it_was_made() {
        let mut calendar = calendar("");
        let here = zone::windows_zones::this_pc();
        let at = |d: u32, h: i64| zone::instant(here.as_ref(), values::wall(day(2026, 12, d), h * 3600));
        let hour = timed(at(3, 15), at(3, 16));
        add(&mut calendar, new_event("a@glance", "组会, 讨论选题", hour));
        add(&mut calendar, new_event("b@glance", "Dentist", timed(at(4, 9), at(4, 10))));
        let fair = When::Days { first: day(2026, 12, 9), end: day(2026, 12, 12) };
        add(&mut calendar, new_event("c@glance", "学术会议", fair));
        assert_eq!(times(&calendar), vec![("组会, 讨论选题".to_string(), hour), ("Dentist".to_string(), timed(at(4, 9), at(4, 10))), ("学术会议".to_string(), fair)]);
        let name = zone::windows_zones::this_pc_name();
        assert_eq!(calendar.components.iter().filter(|c| c.name == "VTIMEZONE" && c.property("TZID").is_some_and(|p| p.value.trim() == name)).count(), 1, "its zone defined once");
        let made = calendar.components.iter().find(|c| c.property("UID").is_some_and(|p| p.value == "a@glance")).unwrap();
        assert_eq!(made.property("DTSTART").and_then(|p| p.parameter("TZID")), Some(name.as_str()));
        assert_eq!(made.property("SEQUENCE").map(|p| p.value.as_str()), Some("0"));
        for name in ["DTSTAMP", "CREATED", "LAST-MODIFIED"] {
            assert!(made.property(name).is_some_and(|p| p.value.ends_with('Z')), "{name}");
        }
        // Added again (the same UID): in its place, not twice.
        add(&mut calendar, new_event("a@glance", "组会", hour));
        assert_eq!(times(&calendar)[0].0, "组会");
        assert_eq!(times(&calendar).len(), 3);
    }
}
