//! Events as a calendar's text holds them (VEVENT), kept whole as records, and told as the occurrences that fall in a
//! range of days: every time a recurring one comes (its rules and dates, less those taken out), each as its exception
//! says where it has one (moved, changed, cancelled, one that changes it from then on, too), each told in its own zone.
//!
//! An occurrence is known by its record's UID and its *slot*: when it was to come by its rules (never when it was moved
//! to), so a moved or changed one is the same occurrence as before.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::ics::Component;
use super::meeting::{self, Meeting};
use super::rule::{Judged, Rule};
use super::values::{self, Duration, Moment, Utc, Wall, DAY};
use super::zone::{self, Changes, Zone};
use crate::todo::Day;

/// The zones a calendar's file defines (its VTIMEZONEs), for its own times only, a zone it names and does not define is
/// Windows' of that name.
#[derive(Default)]
pub struct Zones {
    defined: HashMap<String, Arc<Changes>>,
    written: Vec<Component>,
}

impl Zones {
    pub fn of(calendar: &Component) -> Zones {
        let mut found = Vec::new();
        calendar.each("VTIMEZONE", &mut found);
        let written = found.iter().map(|zone| (*zone).clone()).collect();
        Zones { defined: found.into_iter().filter_map(zone::defined).map(|(name, changes)| (name, Arc::new(changes))).collect(), written }
    }

    /// The zones defined, as the calendar's file has them written.
    pub fn written(&self) -> &[Component] {
        &self.written
    }

    /// The zone `name`. None where neither the file nor Windows knows it.
    pub fn zone(&self, name: &str) -> Option<Arc<Changes>> {
        if let Some(defined) = self.defined.get(name) {
            return Some(defined.clone());
        }
        #[cfg(windows)]
        return zone::windows_zones::named(name);
        #[cfg(not(windows))]
        None
    }
}

/// An event as its calendar holds it: its UID, the event itself (none, where the file holds only exceptions of one it
/// does not), and its exceptions (RECURRENCE-ID).
#[derive(Clone, PartialEq, Debug)]
pub struct Record {
    pub uid: String,
    pub master: Option<Component>,
    pub exceptions: Vec<Component>,
}

/// The records of a calendar's events, in the order they are written.
pub fn records(calendar: &Component) -> Vec<Record> {
    let mut found = Vec::new();
    calendar.each("VEVENT", &mut found);
    let mut records: Vec<Record> = Vec::new();
    let mut by_uid: HashMap<String, usize> = HashMap::new();
    for (n, event) in found.into_iter().enumerate() {
        // An event with no UID is one of its own.
        let uid = event.property("UID").map(|p| p.value.trim().to_string()).unwrap_or_else(|| format!("glance-no-uid-{n}"));
        let at = *by_uid.entry(uid.clone()).or_insert_with(|| {
            records.push(Record { uid, master: None, exceptions: Vec::new() });
            records.len() - 1
        });
        if event.property("RECURRENCE-ID").is_some() {
            records[at].exceptions.push(event.clone());
        } else if records[at].master.is_none() {
            records[at].master = Some(event.clone());
        }
    }
    records
}

/// When an occurrence was to come by its event's rules: a day, an instant, or a floating wall time.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Slot {
    Day(Day),
    Instant(Utc),
    Floating(Wall),
}

/// When an occurrence is: whole days (`end` the day after its last), from an instant to another, or between two wall
/// times of whatever clock reads them (floating: this PC's).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum When {
    Days { first: Day, end: Day },
    Timed { start: Utc, end: Utc },
    Floating { start: Wall, end: Wall },
}

#[derive(Clone, PartialEq, Debug)]
pub struct Occurrence {
    pub uid: String,
    pub slot: Slot,
    pub when: When,
    pub title: String,
    pub place: String,
    pub note: String,
    pub tentative: bool,
    pub meeting: Option<Meeting>,
    /// The colour chosen for it (an index into the event colours), where one is.
    pub colour: Option<u8>,
    /// Whether it is another's (a meeting the user was invited to, or one the provider made): shown, not changed here.
    pub others: bool,
}

/// Why an event is not told as it is written.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Problem {
    /// Its times are in a zone neither its file nor Windows knows: not placed at a guessed time.
    Zone(String),
    /// Its rule holds what Glance does not tell times by: told once, at its start.
    Rule,
    /// It has no start.
    Start,
}

/// The occurrences of a record in a range, whether its rule was cut short (see `Rule::times`), and what kept it from
/// being told as written.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Expanded {
    pub occurrences: Vec<Occurrence>,
    pub cut: bool,
    pub problem: Option<Problem>,
}

/// Days from `from` up to (not with) `to`, as this PC's zone `here` tells them.
pub struct Range<'a> {
    pub from: Day,
    pub to: Day,
    pub here: &'a dyn Zone,
}

/// How many times a record's rules may make before it is told as far as that went (`Expanded::cut`).
const BUDGET: usize = 500_000;

/// What an event's start is told by.
#[derive(Clone)]
enum Clock {
    Date,
    Utc,
    Floating,
    Zoned(Arc<Changes>),
}

/// How long an event lasts: days (of an event of days), wall time on its own clock (DTEND in its start's zone), time
/// as it passes (DTEND in another), or a DURATION (days on the clock, then time as it passes).
#[derive(Clone, Copy)]
enum Span {
    Days(i64),
    Wall(i64),
    Exact(i64),
    Duration(Duration),
}

/// An event's start, its clock, and how long it lasts.
struct Timing {
    start: Wall,
    clock: Clock,
    span: Span,
}

fn clock_of(moment: &Moment, zones: &Zones) -> Result<Clock, Problem> {
    Ok(match moment {
        Moment::Date(_) => Clock::Date,
        Moment::Utc(_) => Clock::Utc,
        Moment::Floating(_) => Clock::Floating,
        Moment::Zoned(_, name) => Clock::Zoned(zones.zone(name).ok_or_else(|| Problem::Zone(name.clone()))?),
    })
}

/// The instant (or wall time, floating) `wall` of `clock` is.
fn instant_on(clock: &Clock, wall: Wall) -> i64 {
    match clock {
        Clock::Zoned(zone) => zone::instant(zone.as_ref(), wall),
        _ => wall,
    }
}

fn timing(event: &Component, zones: &Zones) -> Result<Timing, Problem> {
    let start = event.property("DTSTART").and_then(values::moment).ok_or(Problem::Start)?;
    let clock = clock_of(&start, zones)?;
    let end = event.property("DTEND").and_then(values::moment);
    let duration = event.property("DURATION").and_then(|p| values::duration(&p.value));
    let span = match (&start, end, duration) {
        (Moment::Date(first), Some(Moment::Date(last)), _) => Span::Days((last.number() - first.number()).max(1)),
        (Moment::Date(_), _, Some(duration)) => Span::Days((duration.days + duration.seconds.div_euclid(DAY)).max(1)),
        (Moment::Date(_), _, None) => Span::Days(1),
        (_, Some(end), _) => {
            let same_clock = match (&start, &end) {
                (Moment::Zoned(_, a), Moment::Zoned(_, b)) => a == b,
                (Moment::Utc(_), Moment::Utc(_)) | (Moment::Floating(_), Moment::Floating(_)) => true,
                _ => false,
            };
            if same_clock {
                Span::Wall((end.wall() - start.wall()).max(0))
            } else {
                let end_at = match &end {
                    Moment::Zoned(wall, name) => zone::instant(zones.zone(name).ok_or_else(|| Problem::Zone(name.clone()))?.as_ref(), *wall),
                    other => instant_on(&clock, other.wall()),
                };
                Span::Exact((end_at - instant_on(&clock, start.wall())).max(0))
            }
        }
        (_, None, Some(duration)) => Span::Duration(duration),
        (_, None, None) => Span::Exact(0),
    };
    Ok(Timing { start: start.wall(), clock, span })
}

/// When an occurrence begun at `wall` (of `timing`'s clock) is.
fn when_at(timing: &Timing, wall: Wall) -> When {
    match (&timing.clock, timing.span) {
        (Clock::Date, Span::Days(days)) => {
            let first = values::day_of(wall);
            When::Days { first, end: first.plus(days) }
        }
        (Clock::Date, _) => {
            let first = values::day_of(wall);
            When::Days { first, end: first.plus(1) }
        }
        (Clock::Floating, span) => {
            let end = match span {
                Span::Wall(n) | Span::Exact(n) => wall + n,
                Span::Duration(d) => wall + d.days * DAY + d.seconds,
                Span::Days(n) => wall + n * DAY,
            };
            When::Floating { start: wall, end }
        }
        (clock, span) => {
            let start = instant_on(clock, wall);
            let end = match span {
                Span::Wall(n) => instant_on(clock, wall + n),
                Span::Exact(n) => start + n,
                Span::Duration(d) => instant_on(clock, wall + d.days * DAY) + d.seconds,
                Span::Days(n) => instant_on(clock, wall + n * DAY),
            };
            When::Timed { start, end: end.max(start) }
        }
    }
}

/// The slot of an occurrence begun by its rules at `wall` of `clock`.
fn slot_at(clock: &Clock, wall: Wall) -> Slot {
    match clock {
        Clock::Date => Slot::Day(values::day_of(wall)),
        Clock::Floating => Slot::Floating(wall),
        clock => Slot::Instant(instant_on(clock, wall)),
    }
}

/// The wall time of `clock` a slot is (a day's: its midnight).
fn wall_of_slot(slot: Slot, clock: &Clock) -> Wall {
    match (slot, clock) {
        (Slot::Day(day), _) => values::wall(day, 0),
        (Slot::Instant(utc), Clock::Zoned(zone)) => zone::wall_of(zone.as_ref(), utc),
        (Slot::Instant(utc), Clock::Date) => values::wall(values::day_of(utc), 0),
        (Slot::Instant(utc), _) => utc,
        (Slot::Floating(wall), _) => wall,
    }
}

/// The slot `moment` (a RECURRENCE-ID, an EXDATE) names, told by its own clock.
pub fn slot_of(moment: &Moment, zones: &Zones) -> Option<Slot> {
    Some(match moment {
        Moment::Date(day) => Slot::Day(*day),
        Moment::Floating(wall) => Slot::Floating(*wall),
        Moment::Utc(wall) => Slot::Instant(*wall),
        Moment::Zoned(wall, name) => Slot::Instant(zone::instant(zones.zone(name)?.as_ref(), *wall)),
    })
}

/// `moment` (an RDATE) as a wall time of the event's `clock`: a day at the event's own time of day.
fn wall_on(moment: &Moment, clock: &Clock, zones: &Zones, time_of_day: i64) -> Option<Wall> {
    Some(match (moment, clock) {
        (Moment::Date(day), Clock::Date) => values::wall(*day, 0),
        (Moment::Date(day), _) => values::wall(*day, time_of_day),
        (other, Clock::Date) => values::wall(values::day_of(other.wall()), 0),
        (Moment::Utc(utc), Clock::Zoned(zone)) => zone::wall_of(zone.as_ref(), *utc),
        (Moment::Zoned(wall, name), Clock::Zoned(zone)) => zone::wall_of(zone.as_ref(), zone::instant(zones.zone(name)?.as_ref(), *wall)),
        (Moment::Zoned(wall, name), Clock::Utc) => zone::instant(zones.zone(name)?.as_ref(), *wall),
        (other, _) => other.wall(),
    })
}

/// What an occurrence says of itself, from the event or exception it is told by.
fn told(event: &Component, uid: &str, slot: Slot, when: When) -> Occurrence {
    let text = |name: &str| event.text(name).unwrap_or_default();
    let raw: Vec<String> = ["X-GOOGLE-CONFERENCE", "X-MICROSOFT-SKYPETEAMSMEETINGURL", "X-MICROSOFT-ONLINEMEETINGEXTERNALLINK", "URL", "LOCATION", "DESCRIPTION", "X-ALT-DESC"]
        .iter()
        .filter_map(|name| event.text(name))
        .collect();
    let texts: Vec<&str> = raw.iter().map(String::as_str).collect();
    Occurrence {
        uid: uid.to_string(),
        slot,
        when,
        title: text("SUMMARY").trim().to_string(),
        place: text("LOCATION").trim().to_string(),
        note: text("DESCRIPTION"),
        tentative: event.property("STATUS").is_some_and(|p| p.value.trim().eq_ignore_ascii_case("TENTATIVE")),
        meeting: meeting::find(&texts),
        colour: event.property("X-GLANCE-COLOR").and_then(|p| p.value.trim().parse().ok()),
        others: event.property("X-GLANCE-OTHERS").is_some(),
    }
}

fn cancelled(event: &Component) -> bool {
    event.property("STATUS").is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED"))
}

/// The occurrences of `record` that fall in `range`, in order.
pub fn expand(record: &Record, zones: &Zones, range: &Range) -> Expanded {
    let mut expanded = Expanded::default();
    let Some(master) = &record.master else {
        // Exceptions of an event this file does not hold: each an event of its own.
        for exception in &record.exceptions {
            let single = Record { uid: record.uid.clone(), master: Some(exception.clone()), exceptions: Vec::new() };
            let mut one = expand(&single, zones, range);
            expanded.occurrences.append(&mut one.occurrences);
            expanded.problem = expanded.problem.take().or(one.problem);
        }
        return expanded;
    };
    if cancelled(master) {
        return expanded;
    }
    let timing = match timing(master, zones) {
        Ok(timing) => timing,
        Err(problem) => {
            expanded.problem = Some(problem);
            return expanded;
        }
    };
    let date_only = matches!(timing.clock, Clock::Date);
    let time_of_day = values::seconds_of(timing.start);
    let last = values::wall(range.to, 0) + 2 * DAY;

    // The times it comes by its rules and dates.
    let rules: Vec<Option<Rule>> = master.all("RRULE").map(|p| Rule::read(&p.value)).collect();
    let mut walls: Vec<Wall> = vec![timing.start];
    if rules.iter().any(|rule| rule.as_ref().is_none_or(|rule| rule.unknown)) {
        expanded.problem = Some(Problem::Rule);
    } else {
        for rule in rules.iter().flatten() {
            let clock = timing.clock.clone();
            let until = rule.until.clone();
            let judge = move |wall: Wall| {
                let past = match &until {
                    Some(Moment::Utc(utc)) => instant_on(&clock, wall) > *utc,
                    Some(Moment::Date(day)) => values::day_of(wall) > *day,
                    Some(other) => wall > other.wall(),
                    None => false,
                };
                if past {
                    return Judged::Stop;
                }
                match &clock {
                    Clock::Zoned(zone) if !zone::shows(zone.as_ref(), wall) => Judged::Skip,
                    _ => Judged::Keep,
                }
            };
            let times = rule.times(timing.start, date_only, last, &judge, BUDGET);
            expanded.cut |= times.cut;
            walls.extend(times.walls);
        }
        walls.extend(master.all("RDATE").flat_map(values::moments).filter_map(|m| wall_on(&m, &timing.clock, zones, time_of_day)));
    }
    walls.sort_unstable();
    walls.dedup();

    // Those taken out.
    let mut out_slots: HashSet<Slot> = HashSet::new();
    let mut out_days: HashSet<Day> = HashSet::new();
    for moment in master.all("EXDATE").flat_map(values::moments) {
        match (&moment, date_only) {
            // A day taken out of an event with a time of day: every time of it that day.
            (Moment::Date(day), false) => {
                out_days.insert(*day);
            }
            _ => {
                if let Some(slot) = slot_of(&moment, zones) {
                    out_slots.insert(slot);
                }
            }
        }
    }

    // The exceptions: each of one occurrence, by its slot, those from then on, in order of their slots.
    let mut one: HashMap<Slot, &Component> = HashMap::new();
    let mut onward: Vec<(Slot, &Component)> = Vec::new();
    for exception in &record.exceptions {
        let Some(id) = exception.property("RECURRENCE-ID") else { continue };
        let Some(moment) = values::moment(id) else { continue };
        let Some(slot) = slot_of(&moment, zones) else { continue };
        if id.parameter("RANGE").is_some_and(|r| r.eq_ignore_ascii_case("THISANDFUTURE")) {
            onward.push((slot, exception));
        } else {
            one.insert(slot, exception);
        }
    }
    onward.sort_by_key(|(slot, _)| *slot);

    let from_wall = values::wall(range.from, 0);
    let to_wall = values::wall(range.to, 0);
    let (from_utc, to_utc) = (zone::instant(range.here, from_wall), zone::instant(range.here, to_wall));
    let falls = |when: &When| match *when {
        When::Days { first, end } => first < range.to && end > range.from,
        When::Timed { start, end } if start == end => from_utc <= start && start < to_utc,
        When::Timed { start, end } => start < to_utc && end > from_utc,
        When::Floating { start, end } if start == end => from_wall <= start && start < to_wall,
        When::Floating { start, end } => start < to_wall && end > from_wall,
    };

    let mut seen: HashSet<Slot> = HashSet::new();
    for wall in walls {
        let slot = slot_at(&timing.clock, wall);
        seen.insert(slot);
        if out_slots.contains(&slot) || out_days.contains(&values::day_of(wall)) {
            continue;
        }
        let occurrence = if let Some(exception) = one.get(&slot) {
            if cancelled(exception) {
                continue;
            }
            match timing_of_exception(exception, zones) {
                Some(own) => told(exception, &record.uid, slot, when_at(&own, own.start)),
                None => continue,
            }
        } else if let Some((from, exception)) = onward.iter().rev().find(|(at, _)| *at <= slot) {
            if cancelled(exception) {
                continue;
            }
            // From then on as the exception has it: moved by as much as it moved its own, lasting as it lasts.
            match timing_of_exception(exception, zones) {
                Some(own) => {
                    let moved = wall_of_slot(slot, &own.clock) + (own.start - wall_of_slot(*from, &own.clock));
                    told(exception, &record.uid, slot, when_at(&own, moved))
                }
                None => continue,
            }
        } else {
            told(master, &record.uid, slot, when_at(&timing, wall))
        };
        if falls(&occurrence.when) {
            expanded.occurrences.push(occurrence);
        }
    }
    // An exception for a time the rules do not make: an occurrence all the same, where it is not cancelled.
    for (slot, exception) in one {
        if seen.contains(&slot) || cancelled(exception) {
            continue;
        }
        if let Some(own) = timing_of_exception(exception, zones) {
            let occurrence = told(exception, &record.uid, slot, when_at(&own, own.start));
            if falls(&occurrence.when) {
                expanded.occurrences.push(occurrence);
            }
        }
    }
    expanded.occurrences.sort_by_key(|o| sort_key(&o.when, range.here));
    expanded
}

/// How many times `rule` has an event begun at `start` come before `at` (one of its times, on the same clock).
pub fn came_before(rule: &Rule, start: &Moment, at: &Moment, zones: &Zones) -> usize {
    let Ok(clock) = clock_of(start, zones) else { return 0 };
    let judge = |wall: Wall| match &clock {
        Clock::Zoned(zone) if !zone::shows(zone.as_ref(), wall) => Judged::Skip,
        _ => Judged::Keep,
    };
    rule.times(start.wall(), start.is_date(), at.wall() - 1, &judge, BUDGET).walls.len()
}

fn timing_of_exception(exception: &Component, zones: &Zones) -> Option<Timing> {
    timing(exception, zones).ok()
}

/// Where an occurrence sorts among others: its beginning as an instant (a day's: its midnight here).
pub fn sort_key(when: &When, here: &dyn Zone) -> i64 {
    match *when {
        When::Days { first, .. } => zone::instant(here, values::wall(first, 0)),
        When::Timed { start, .. } => start,
        When::Floating { start, .. } => zone::instant(here, start),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::ics;

    const NEW_YORK: &str = "BEGIN:VTIMEZONE\r\nTZID:America/New_York\r\nBEGIN:DAYLIGHT\r\nTZOFFSETFROM:-0500\r\nTZOFFSETTO:-0400\r\nDTSTART:20070311T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\r\nEND:DAYLIGHT\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:-0400\r\nTZOFFSETTO:-0500\r\nDTSTART:20071104T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";

    fn calendar(events: &str) -> Component {
        let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{NEW_YORK}{events}END:VCALENDAR\r\n");
        ics::read(text.as_bytes()).unwrap().remove(0)
    }

    fn day(y: i32, m: u32, d: u32) -> Day {
        Day::of(y, m, d).unwrap()
    }

    fn utc(y: i32, m: u32, d: u32, h: i64, min: i64) -> Utc {
        values::wall(day(y, m, d), h * 3600 + min * 60)
    }

    fn all(text: &str, from: Day, to: Day) -> Vec<Expanded> {
        let calendar = calendar(text);
        let zones = Zones::of(&calendar);
        let here = Changes::fixed(8 * 3600);
        let range = Range { from, to, here: &here };
        records(&calendar).iter().map(|record| expand(record, &zones, &range)).collect()
    }

    #[test]
    fn a_weekly_meeting_keeps_its_hour_across_a_change_of_summer_time() {
        let found = all("BEGIN:VEVENT\r\nUID:w\r\nSUMMARY:Standup\r\nDTSTART;TZID=America/New_York:20261026T090000\r\nDTEND;TZID=America/New_York:20261026T093000\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\n", day(2026, 10, 26), day(2026, 11, 10));
        let whens: Vec<When> = found[0].occurrences.iter().map(|o| o.when).collect();
        // 09:00 New York: 13:00 UTC in summer time, 14:00 after November 1.
        assert_eq!(whens[0], When::Timed { start: utc(2026, 10, 26, 13, 0), end: utc(2026, 10, 26, 13, 30) });
        assert_eq!(whens[1], When::Timed { start: utc(2026, 11, 2, 14, 0), end: utc(2026, 11, 2, 14, 30) });
        assert_eq!(whens.len(), 3);
    }

    #[test]
    fn exceptions_move_change_and_cancel_their_occurrences() {
        let text = "BEGIN:VEVENT\r\nUID:c\r\nSUMMARY:Class\r\nDTSTART:20261201T010000Z\r\nDTEND:20261201T020000Z\r\nRRULE:FREQ=DAILY;COUNT=6\r\nEXDATE:20261202T010000Z\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:c\r\nRECURRENCE-ID:20261203T010000Z\r\nSUMMARY:Class (room B)\r\nDTSTART:20261203T050000Z\r\nDTEND:20261203T060000Z\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:c\r\nRECURRENCE-ID:20261204T010000Z\r\nSTATUS:CANCELLED\r\nDTSTART:20261204T010000Z\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:c\r\nRECURRENCE-ID;RANGE=THISANDFUTURE:20261205T010000Z\r\nSUMMARY:Class (later)\r\nDTSTART:20261205T020000Z\r\nDTEND:20261205T040000Z\r\nEND:VEVENT\r\n";
        let found = &all(text, day(2026, 11, 30), day(2026, 12, 10))[0];
        let told: Vec<(String, When, Slot)> = found.occurrences.iter().map(|o| (o.title.clone(), o.when, o.slot)).collect();
        assert_eq!(told.len(), 4);
        assert_eq!(told[0].0, "Class");
        // Moved and renamed, the same occurrence (its slot) as before.
        assert_eq!(told[1], ("Class (room B)".into(), When::Timed { start: utc(2026, 12, 3, 5, 0), end: utc(2026, 12, 3, 6, 0) }, Slot::Instant(utc(2026, 12, 3, 1, 0))));
        // From the fifth on: an hour later, two hours long, renamed.
        assert_eq!(told[2], ("Class (later)".into(), When::Timed { start: utc(2026, 12, 5, 2, 0), end: utc(2026, 12, 5, 4, 0) }, Slot::Instant(utc(2026, 12, 5, 1, 0))));
        assert_eq!(told[3].1, When::Timed { start: utc(2026, 12, 6, 2, 0), end: utc(2026, 12, 6, 4, 0) });
    }

    #[test]
    fn from_then_on_moves_by_the_time_of_the_exception_clock() {
        // The series in UTC, the exception from December 3 on told in New York: 20:00 UTC was 15:00 there, moved to
        // 16:00 there, so an hour later from then on.
        let text = "BEGIN:VEVENT
UID:s
DTSTART:20261201T200000Z
DTEND:20261201T210000Z
RRULE:FREQ=DAILY;COUNT=4
END:VEVENT
BEGIN:VEVENT
UID:s
RECURRENCE-ID;RANGE=THISANDFUTURE:20261203T200000Z
DTSTART;TZID=America/New_York:20261203T160000
DTEND;TZID=America/New_York:20261203T170000
END:VEVENT
";
        let found = &all(text, day(2026, 11, 30), day(2026, 12, 10))[0];
        let whens: Vec<When> = found.occurrences.iter().map(|o| o.when).collect();
        assert_eq!(whens[1], When::Timed { start: utc(2026, 12, 2, 20, 0), end: utc(2026, 12, 2, 21, 0) });
        assert_eq!(whens[2], When::Timed { start: utc(2026, 12, 3, 21, 0), end: utc(2026, 12, 3, 22, 0) });
        assert_eq!(whens[3], When::Timed { start: utc(2026, 12, 4, 21, 0), end: utc(2026, 12, 4, 22, 0) });
    }

    #[test]
    fn days_are_days_and_end_before_the_day_after() {
        let text = "BEGIN:VEVENT\r\nUID:trip\r\nSUMMARY:Conference\r\nDTSTART;VALUE=DATE:20261217\r\nDTEND;VALUE=DATE:20261220\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:one\r\nDTSTART;VALUE=DATE:20261220\r\nEND:VEVENT\r\n";
        let found = all(text, day(2026, 12, 19), day(2026, 12, 20));
        assert_eq!(found[0].occurrences[0].when, When::Days { first: day(2026, 12, 17), end: day(2026, 12, 20) });
        // A day's event of the 20th is not on the 19th.
        assert!(found[1].occurrences.is_empty());
    }

    #[test]
    fn an_event_ending_at_midnight_is_not_on_the_day_after() {
        // 22:00 to 24:00 here (+8): 14:00 to 16:00 UTC.
        let text = "BEGIN:VEVENT\r\nUID:late\r\nDTSTART:20261201T140000Z\r\nDTEND:20261201T160000Z\r\nEND:VEVENT\r\n";
        assert_eq!(all(text, day(2026, 12, 1), day(2026, 12, 2))[0].occurrences.len(), 1);
        assert!(all(text, day(2026, 12, 2), day(2026, 12, 3))[0].occurrences.is_empty());
    }

    #[test]
    fn floating_times_are_read_by_the_clock_that_reads_them() {
        let text = "BEGIN:VEVENT\r\nUID:f\r\nDTSTART:20261201T090000\r\nDURATION:PT45M\r\nEND:VEVENT\r\n";
        let o = &all(text, day(2026, 12, 1), day(2026, 12, 2))[0].occurrences[0];
        assert_eq!(o.when, When::Floating { start: utc(2026, 12, 1, 9, 0), end: utc(2026, 12, 1, 9, 45) });
        assert_eq!(o.slot, Slot::Floating(utc(2026, 12, 1, 9, 0)));
    }

    #[test]
    fn what_cannot_be_told_as_written_says_why() {
        let text = "BEGIN:VEVENT\r\nUID:z\r\nDTSTART;TZID=Nowhere/Never:20261201T090000\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:r\r\nDTSTART:20261201T090000Z\r\nRRULE:FREQ=YEARLY;RSCALE=CHINESE;BYMONTH=1\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:x\r\nSUMMARY:no start\r\nEND:VEVENT\r\n";
        let found = all(text, day(2026, 12, 1), day(2026, 12, 2));
        assert_eq!(found[0].problem, Some(Problem::Zone("Nowhere/Never".into())));
        assert!(found[0].occurrences.is_empty());
        // Told once, at its start, and said to be so.
        assert_eq!(found[1].problem, Some(Problem::Rule));
        assert_eq!(found[1].occurrences.len(), 1);
        assert_eq!(found[2].problem, Some(Problem::Start));
    }

    #[test]
    fn a_meeting_link_and_a_colour_are_found() {
        let text = "BEGIN:VEVENT\r\nUID:m\r\nSUMMARY:Review\r\nDTSTART:20261201T020000Z\r\nDTEND:20261201T030000Z\r\nLOCATION:Room 3\r\nDESCRIPTION:Join https://meeting.tencent.com/dm/xyz\\nThanks\r\nX-GLANCE-COLOR:6\r\nEND:VEVENT\r\n";
        let o = &all(text, day(2026, 12, 1), day(2026, 12, 2))[0].occurrences[0];
        assert_eq!(o.meeting.as_ref().unwrap().url, "https://meeting.tencent.com/dm/xyz");
        assert_eq!(o.colour, Some(6));
        assert_eq!(o.place, "Room 3");
    }

    #[test]
    fn an_event_begun_before_the_range_is_in_it_while_it_lasts() {
        let text = "BEGIN:VEVENT\r\nUID:long\r\nDTSTART:20261130T000000Z\r\nDTEND:20261203T000000Z\r\nEND:VEVENT\r\n";
        assert_eq!(all(text, day(2026, 12, 2), day(2026, 12, 3))[0].occurrences.len(), 1);
    }
}
