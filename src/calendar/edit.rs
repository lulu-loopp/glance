//! A change made to an event in Glance (its title, its place, its colour, when it is, how it repeats, or the event taken
//! away), made to a calendar as iCalendar holds it: the local calendar's file (see `store::change`). A repeating
//! event's change is made to the one time it was made from (an exception of the series, a RECURRENCE-ID: its other times
//! as they were, one taken away, an EXDATE), to that time and those after it (the series ended before it, and gone on
//! with from it as an event of its own), or to every time (the series and its exceptions).
//!
//! Every event changed is marked so (LAST-MODIFIED and DTSTAMP now, SEQUENCE one on), as a calendar app that reads it
//! after asks. Times are written in this PC's zone (defined in the calendar where it is not), days as days, a floating
//! time (no zone) as one still.

use super::events::{self, Range, Record, Slot, When, Zones};
use super::ics::{self, Component, Property};
use super::local;
use super::repeat::{month_at, InMonth, Repeat, Unit};
use super::rule::Rule;
use super::values::{self, Moment, Wall};
use super::zone;
use crate::todo::Day;

/// What is set on an event.
#[derive(Clone, PartialEq, Debug)]
pub enum Field {
    Title(String),
    Place(String),
    /// One of the event colours (see `store::COLOURS`), or none: its calendar's.
    Colour(Option<u8>),
    When(When),
    /// How it repeats, or that it does not: its other times gone, the one it was set from left. Of an event, never of
    /// one time of it.
    Repeat(Option<Repeat>),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Change {
    Set(Field),
    Delete,
}

/// Which of a repeating event's times a change is made to: the one it was made from, that one and those after it, or all
/// of them. (An event that does not repeat has one.)
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Scope {
    One,
    Later,
    All,
}

/// Whether `event` (a series) repeats.
pub fn repeats(event: &Component) -> bool {
    event.properties.iter().any(|p| p.name == "RRULE" || p.name == "RDATE")
}

/// Whether the event of `record` may be changed from one of its times on (see `Scope::Later`): it comes by a rule known,
/// and is bound to nothing an event made anew would not have (others invited to it, a meeting made for it).
pub fn splits(record: &Record) -> bool {
    let Some(master) = &record.master else { return false };
    // (Or a time of it is: one others were invited to alone.)
    let bound = ["X-GLANCE-OTHERS", "X-GLANCE-INVITED", "X-GLANCE-MEETING", "EXRULE"].iter().any(|name| std::iter::once(master).chain(&record.exceptions).any(|event| event.property(name).is_some()));
    // (One changed from a time on by another app, an exception of times to come, is two events in one.)
    let onward = record.exceptions.iter().any(|event| event.property("RECURRENCE-ID").is_some_and(|p| p.parameter("RANGE").is_some()));
    // (By one rule alone: a date given to it besides is on no rule that the event gone on with could go by.)
    let mut rules = master.all("RRULE");
    let known = rules.next().and_then(|p| Rule::read(&p.value)).is_some_and(|rule| !rule.unknown);
    known && rules.next().is_none() && master.property("RDATE").is_none() && !bound && !onward
}

/// How an event repeats, as it is told and set: the day it begins on, on this PC's clock, and how it repeats from there
/// (none: it does not, or by a rule that says more than Glance sets).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Series {
    pub first: Day,
    pub repeat: Option<Repeat>,
    /// How many days each of its times is on, as it may repeat goes (see `repeat::days_long`).
    pub long: i64,
}

/// How the event `master` repeats, told on this PC's clock.
fn series_of(master: &Component, zones: &Zones) -> Option<Series> {
    let start = master.property("DTSTART").and_then(values::moment)?;
    let first = here_day(&start, zones)?;
    let off = first.number() - values::day_of(start.wall()).number();
    let mut rules = master.all("RRULE");
    let one = rules.next().filter(|_| rules.next().is_none() && master.property("RDATE").is_none() && master.property("EXRULE").is_none());
    let repeat = one.and_then(|rule| Repeat::read(&rule.value, &start, zones));
    let long = ends_at(master, &start, zones).zip(instant_of(&start, zones)).map_or(1, |(end, begins)| super::repeat::days_long(end - begins));
    Some(Series { first, long, repeat: repeat.map(|repeat| if off == 0 { repeat } else { moved_by(&repeat, first, off) }) })
}

/// The day `moment` is on, on this PC's clock.
fn here_day(moment: &Moment, zones: &Zones) -> Option<Day> {
    Some(match moment {
        Moment::Date(day) => *day,
        Moment::Floating(wall) => values::day_of(*wall),
        other => values::day_of(zone::wall_of(zone::windows_zones::this_pc().as_ref(), instant_of(other, zones)?)),
    })
}

/// How the event of `record` repeats: all of it, or from its time at `slot` on (`later`: as it would, gone on with as an
/// event of its own, see `Scope::Later`).
pub fn series(record: &Record, zones: &Zones, slot: Slot, later: bool) -> Option<Series> {
    let master = record.master.as_ref()?;
    let begins = master.property("DTSTART").and_then(values::moment).and_then(|start| events::slot_of(&start, zones));
    if !later || begins == Some(slot) {
        return series_of(master, zones);
    }
    let mut calendar = alone(record, zones);
    split(&mut calendar, &record.uid, slot, "later", zones).then_some(())?;
    series_of(calendar.components.iter().find(|c| is(c, "later", None, zones))?, zones)
}

/// A calendar of the events of `record` alone, defining `zones` as its own does.
pub fn alone(record: &Record, zones: &Zones) -> Component {
    Component { name: "VCALENDAR".into(), properties: Vec::new(), components: zones.written().iter().chain(&record.master).chain(&record.exceptions).cloned().collect() }
}

/// The event `uid`'s time at `slot`, shown `shown` (its exception's, where it has one), changed in `calendar` by
/// `change`, made to `scope`: from that time on, as an event of its own known by `fresh`. Whether it was (the event was
/// found, comes at that time still, and may be changed so): where not, `calendar` is not to be kept, some of it changed.
pub fn apply(calendar: &mut Component, uid: &str, slot: Slot, shown: When, scope: Scope, change: &Change, fresh: &str) -> bool {
    let zones = Zones::of(calendar);
    let Some(master) = calendar.components.iter().position(|c| is(c, uid, None, &zones)) else { return apply_alone(calendar, uid, slot, &zones, change) };
    let repeats = repeats(&calendar.components[master]);
    let first = calendar.components[master].property("DTSTART").and_then(values::moment).and_then(|start| events::slot_of(&start, &zones));
    // (Changed elsewhere meanwhile, it may come at that time no more.)
    if repeats && (scope != Scope::All || matches!(change, Change::Set(Field::Repeat(None)))) && !stands(calendar, uid, slot, &zones) {
        return false;
    }
    if repeats && scope == Scope::Later && first != Some(slot) {
        if !splits(&record_of(calendar, uid, &zones)) {
            return false;
        }
        if let Change::Delete = change {
            let Some(at) = slot_moment(&calendar.components[master], slot, &zones) else { return false };
            local::end_before(calendar, uid, &at);
            calendar.components.iter_mut().filter(|c| of_uid(c, uid) && c.property("RECURRENCE-ID").is_none()).for_each(marked);
            if !ever(&record_of(calendar, uid, &zones), &zones) {
                local::remove(calendar, uid);
            }
            return true;
        }
        return split(calendar, uid, slot, fresh, &zones) && apply(calendar, fresh, slot, shown, Scope::All, change, fresh);
    }
    match (change, repeats && scope == Scope::One) {
        (Change::Set(Field::Repeat(repeat)), _) => return set_repeat(calendar, uid, slot, shown, *repeat, &zones),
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
                if !move_series(calendar, uid, shown, *to, &zones) {
                    return false;
                }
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

/// The series `uid` ended before its time at `slot`, and gone on with from it as an event of its own, known by `fresh`:
/// its rules (as many times as were left, where they are counted), the dates given or taken out, and the exceptions,
/// each to the one whose times they are of. Whether it was.
fn split(calendar: &mut Component, uid: &str, slot: Slot, fresh: &str, zones: &Zones) -> bool {
    let Some(master) = calendar.components.iter().find(|c| is(c, uid, None, zones)).cloned() else { return false };
    let (Some(start), Some(at)) = (master.property("DTSTART").and_then(values::moment), slot_moment(&master, slot, zones)) else { return false };
    let from_it = |moment: &Moment| match moment {
        Moment::Date(day) => *day >= values::day_of(at.wall()),
        other => events::slot_of(other, zones).is_some_and(|one| one >= slot),
    };
    let mut later = master.clone();
    local::set(&mut later, "UID", Some(local::property("UID", fresh)));
    local::set(&mut later, "DTSTART", Some(values::written("DTSTART", &at)));
    if let Some(end) = master.property("DTEND").and_then(values::moment) {
        match ended(&start, &end, &at) {
            Some(end) => local::set(&mut later, "DTEND", Some(values::written("DTEND", &end))),
            // (Its end told by another clock than its start: as long as it lasts.)
            None => {
                let (Some(from), Some(to), Some(begins)) = (instant_of(&start, zones), instant_of(&end, zones), instant_of(&at, zones)) else { return false };
                let Some(end) = on_clock_of(&at, begins + (to - from).max(0), zones) else { return false };
                local::set(&mut later, "DTEND", Some(values::written("DTEND", &end)));
            }
        }
    }
    for rule in later.properties.iter_mut().filter(|p| p.name == "RRULE") {
        let Some(count) = Rule::read(&rule.value).and_then(|rule| Some((rule.count?, events::came_before(&rule, &start, &at, zones)))) else { continue };
        let left = u64::from(count.0).saturating_sub(count.1 as u64).max(1);
        rule.value = rule.value.split(';').map(|part| if part.trim().to_ascii_uppercase().starts_with("COUNT=") { format!("COUNT={left}") } else { part.to_string() }).collect::<Vec<_>>().join(";");
    }
    dates_kept(&mut later, &from_it);
    let mut times = Vec::new();
    for exception in calendar.components.iter().filter(|c| of_uid(c, uid)) {
        let Some(moment) = exception.property("RECURRENCE-ID").and_then(values::moment).filter(|moment| from_it(moment)) else { continue };
        // (A time Google took out of the series: written as one taken out.)
        if cancelled(exception) {
            later.properties.push(values::written("EXDATE", &moment));
            continue;
        }
        let mut exception = exception.clone();
        local::set(&mut exception, "UID", Some(local::property("UID", fresh)));
        local::set(&mut exception, "X-GLANCE-ID", None);
        times.push(exception);
    }
    local::end_before(calendar, uid, &at);
    if let Some(master) = calendar.components.iter_mut().find(|c| is(c, uid, None, zones)) {
        marked(master);
    }
    marked(&mut later);
    for event in std::iter::once(later).chain(times) {
        local::put(calendar, event);
    }
    // (Every time before it was taken out: nothing of the first left.)
    if !ever(&record_of(calendar, uid, zones), zones) {
        local::remove(calendar, uid);
    }
    true
}

/// The events of `uid` in `calendar`.
fn record_of(calendar: &Component, uid: &str, zones: &Zones) -> Record {
    let own = || calendar.components.iter().filter(|c| of_uid(c, uid));
    Record { uid: uid.to_string(), master: own().find(|c| is(c, uid, None, zones)).cloned(), exceptions: own().filter(|c| !is(c, uid, None, zones)).cloned().collect() }
}

/// Whether the event `uid` of `calendar` comes at its time at `slot` (as its rules have it, or changed on its own).
fn stands(calendar: &Component, uid: &str, slot: Slot, zones: &Zones) -> bool {
    if let Some(own) = calendar.components.iter().find(|c| is(c, uid, Some(slot), zones)) {
        return !cancelled(own);
    }
    let series = Record { exceptions: Vec::new(), ..record_of(calendar, uid, zones) };
    series.master.as_ref().and_then(|master| slot_moment(master, slot, zones)).is_some_and(|at| comes(&series, &at, zones))
}

/// Whether the event of `record` comes at any time at all (each may have been taken out).
fn ever(record: &Record, zones: &Zones) -> bool {
    /// Days enough for any rule to come again in (every 99 years).
    const FAR: i64 = 40_000;
    let Some(start) = record.master.as_ref().and_then(|master| master.property("DTSTART")).and_then(values::moment) else { return false };
    let (day, here) = (values::day_of(start.wall()), zone::windows_zones::this_pc());
    [60, 800, FAR].into_iter().any(|days| !events::expand(record, zones, &Range { from: day.plus(-FAR), to: day.plus(days), here: here.as_ref() }).occurrences.is_empty())
}

/// The instant `utc` as the clock of `moment` (a time, not a day) has it.
fn on_clock_of(moment: &Moment, utc: i64, zones: &Zones) -> Option<Moment> {
    Some(match moment {
        Moment::Zoned(_, name) => Moment::Zoned(zone::wall_of(zones.zone(name)?.as_ref(), utc), name.clone()),
        other => other.at(utc),
    })
}

/// The event `uid` made to repeat as `repeat` says, from the day it begins (the first after it its rule comes on, where
/// it does not on that one), what was changed or taken out of single times kept where it still comes then. None: made
/// one event, its time at `slot` (shown `shown`), as that time was. Whether it was: found, and coming at some time still.
fn set_repeat(calendar: &mut Component, uid: &str, slot: Slot, shown: When, repeat: Option<Repeat>, zones: &Zones) -> bool {
    let Some(mut master) = calendar.components.iter().find(|c| is(c, uid, None, zones)).cloned() else { return false };
    let Some(repeat) = repeat else {
        let Some(at) = slot_moment(&master, slot, zones) else { return false };
        let own = calendar.components.iter().find(|c| is(c, uid, Some(slot), zones) && !cancelled(c)).cloned();
        let mut alone = own.unwrap_or_else(|| exception_of(&master, at, shown));
        for name in ["RECURRENCE-ID", "X-GLANCE-ID", "X-GLANCE-SERIES"] {
            local::set(&mut alone, name, None);
        }
        marked(&mut alone);
        local::remove(calendar, uid);
        local::put(calendar, alone);
        zone_defined(calendar);
        return true;
    };
    let Some(start) = master.property("DTSTART").and_then(values::moment) else { return false };
    // (Told by a clock, not by an instant: it is to come at that time of day the year round. By this PC's, where the
    // days of its own are others: those are the days its rule is told in.)
    let instant = !repeats(&master) && matches!(start, Moment::Utc(_));
    if instant || here_day(&start, zones) != Some(values::day_of(start.wall())) {
        let (Some(from), Some(to)) = (instant_of(&start, zones), ends_at(&master, &start, zones)) else { return false };
        set_when(&mut master, When::Timed { start: from, end: to });
    }
    let Some(start) = master.property("DTSTART").and_then(values::moment) else { return false };
    // (Its end told by another clock than its start, as a flight's: by the start's, the one it is to repeat by.)
    if let Some(end) = master.property("DTEND").and_then(values::moment).filter(|end| ended(&start, end, &start).is_none()) {
        let Some(end) = instant_of(&end, zones).and_then(|end| on_clock_of(&start, end, zones)) else { return false };
        local::set(&mut master, "DTEND", Some(values::written("DTEND", &end)));
    }
    let day = values::day_of(start.wall());
    let by = repeat.first_from(day).number() - day.number();
    let start = later_by(&start, by);
    if by != 0 {
        let end = master.property("DTEND").and_then(values::moment);
        local::set(&mut master, "DTSTART", Some(values::written("DTSTART", &start)));
        if let Some(end) = end {
            local::set(&mut master, "DTEND", Some(values::written("DTEND", &later_by(&end, by))));
        }
    }
    let taken_out: Vec<Property> = master.all("EXDATE").cloned().collect();
    master.properties.retain(|p| !matches!(p.name.as_str(), "RRULE" | "RDATE" | "EXRULE" | "EXDATE"));
    master.properties.push(local::property("RRULE", &repeat.written(&start, zones)));
    let series = Record { uid: uid.to_string(), master: Some(master.clone()), exceptions: Vec::new() };
    let comes = |moment: &Moment| comes(&series, moment, zones);
    master.properties.extend(taken_out);
    dates_kept(&mut master, &comes);
    marked(&mut master);
    calendar.components.retain(|c| !of_uid(c, uid) || c.property("RECURRENCE-ID").and_then(values::moment).is_none_or(|moment| comes(&moment)));
    local::put(calendar, master);
    zone_defined(calendar);
    ever(&record_of(calendar, uid, zones), zones)
}

/// Whether `series` (with no exceptions) comes by its rules at `moment` (a day alone: at any time of it).
fn comes(series: &Record, moment: &Moment, zones: &Zones) -> bool {
    let day = values::day_of(moment.wall());
    let here = zone::windows_zones::this_pc();
    // (Days enough either side for the moment's clock to be another's.)
    let found = events::expand(series, zones, &Range { from: day.plus(-2), to: day.plus(3), here: here.as_ref() });
    let start = series.master.as_ref().and_then(|master| master.property("DTSTART")).and_then(values::moment);
    match moment {
        Moment::Date(day) if start.is_some_and(|start| !start.is_date()) => found.occurrences.iter().any(|one| slot_moment(series.master.as_ref().expect("a series"), one.slot, zones).is_some_and(|at| values::day_of(at.wall()) == *day)),
        moment => events::slot_of(moment, zones).is_some_and(|slot| found.occurrences.iter().any(|one| one.slot == slot)),
    }
}

/// The dates taken out of `event` and given to it (EXDATE, RDATE), only those `keep` says.
fn dates_kept(event: &mut Component, keep: &dyn Fn(&Moment) -> bool) {
    event.properties = std::mem::take(&mut event.properties)
        .into_iter()
        .flat_map(|property| {
            if property.name != "EXDATE" && property.name != "RDATE" {
                return vec![property];
            }
            values::moments(&property).iter().filter(|moment| keep(moment)).map(|moment| values::written(&property.name, moment)).collect()
        })
        .collect();
}

/// Whether `event` is a time taken out of its series (as Google gives one).
fn cancelled(event: &Component) -> bool {
    event.property("STATUS").is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED"))
}

/// `moment`, `days` later on its own clock.
fn later_by(moment: &Moment, days: i64) -> Moment {
    match moment {
        Moment::Date(day) => Moment::Date(day.plus(days)),
        other => other.at(other.wall() + days * values::DAY),
    }
}

/// The instant `moment` is (a day: its midnight, a floating time: as it is), none in a zone not known.
fn instant_of(moment: &Moment, zones: &Zones) -> Option<i64> {
    Some(match moment {
        Moment::Zoned(wall, name) => zone::instant(zones.zone(name)?.as_ref(), *wall),
        other => other.wall(),
    })
}

/// The time of `series` at `at` (as its DTSTART is written) as the series has it: its own but its rules, at that time, as
/// long, by the RECURRENCE-ID it has there.
pub fn series_time(series: &Component, at: &Moment) -> Option<Component> {
    let start = series.property("DTSTART").and_then(values::moment)?;
    let end = series.property("DTEND").and_then(values::moment).and_then(|end| ended(&start, &end, at));
    let mut time = series.clone();
    time.properties.retain(|p| !matches!(p.name.as_str(), "RRULE" | "RDATE" | "EXDATE" | "EXRULE" | "RECURRENCE-ID" | "DTSTART" | "DTEND"));
    time.components.clear();
    time.properties.push(values::written("RECURRENCE-ID", at));
    time.properties.push(values::written("DTSTART", at));
    if let Some(end) = end {
        time.properties.push(values::written("DTEND", &end));
    }
    Some(time)
}

/// The instant the event `master`, begun at `start`, ends (its start, where it says neither its end nor how long it is).
fn ends_at(master: &Component, start: &Moment, zones: &Zones) -> Option<i64> {
    let from = instant_of(start, zones)?;
    match (master.property("DTEND").and_then(values::moment), master.property("DURATION").and_then(|p| values::duration(&p.value))) {
        (Some(end), _) => instant_of(&end, zones),
        (None, Some(long)) => Some(from + long.days * values::DAY + long.seconds),
        (None, None) => Some(from),
    }
}

/// The end of a time starting at `at`, as long as from `start` to `end` on their clock (none where they are not of one).
pub fn ended(start: &Moment, end: &Moment, at: &Moment) -> Option<Moment> {
    let one = match (start, end) {
        (Moment::Zoned(_, a), Moment::Zoned(_, b)) => a == b,
        (Moment::Date(_), Moment::Date(_)) | (Moment::Utc(_), Moment::Utc(_)) | (Moment::Floating(_), Moment::Floating(_)) => true,
        _ => false,
    };
    (one && at.is_date() == start.is_date()).then(|| match at {
        Moment::Date(day) => Moment::Date(day.plus((end.wall() - start.wall()) / values::DAY)),
        other => other.at(other.wall() + end.wall() - start.wall()),
    })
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
/// but its rules, with its alarms, at that time.
fn exception_of(master: &Component, at: Moment, shown: When) -> Component {
    let mut exception = master.clone();
    exception.properties.retain(|p| !matches!(p.name.as_str(), "RRULE" | "RDATE" | "EXDATE" | "EXRULE" | "RECURRENCE-ID"));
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
        // (Of an event whole: see `set_repeat`.)
        Field::Repeat(_) => {}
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
/// own days moved as many days as that one is): its start, its end, the days its rules come on and end, and the times
/// taken out of it and given to it moved so. A time changed on its own goes with the time it had in the series, and
/// where it still comes then (its title alone changed, say), comes when that does now. Whether it was: one whose rule
/// says more than Glance sets (see `Repeat`) does not go to other days, which its rule would not come on.
fn move_series(calendar: &mut Component, uid: &str, from: When, to: When, zones: &Zones) -> bool {
    let Some(master) = calendar.components.iter().position(|c| is(c, uid, None, zones)) else { return false };
    let was = calendar.components[master].clone();
    let Some(start) = was.property("DTSTART").and_then(values::moment) else { return false };
    let here = zone::windows_zones::this_pc();
    let here = here.as_ref();
    let (from_start, _) = written_when(from);
    let (to_start, to_end) = written_when(to);
    let days = to_day(to_start.wall()) - to_day(from_start.wall());
    let length = to_end.wall() - to_start.wall();
    let time_of_day = values::seconds_of(to_start.wall());
    // How it repeats, on the days it began on and on those it goes to (as this PC's clock has them both).
    // (How far this PC's clock has its days from its own clock's: a Monday evening of New York is Shanghai's Tuesday.)
    let Some(first_day) = here_day(&start, zones) else { return false };
    let own_day = values::day_of(start.wall());
    let by = first_day.number() - own_day.number() + days;
    let from_day = values::day_of(from_start.wall());
    let to_day_of = values::day_of(to_start.wall());
    let mut goes = own_day.plus(by);
    // (Outlook's, whose months without its date have it on their last day: said of a date every month has as well, for
    // the one it goes to.)
    let outlooks = was.property("X-GLANCE-SERIES").is_some();
    let mut repeats = Vec::new();
    let mut shifted: Option<(Repeat, Day, i32)> = None;
    for rule in was.all("RRULE") {
        match Repeat::read(&rule.value, &start, zones).map(|repeat| Repeat { clamped: repeat.clamped || outlooks, ..repeat }) {
            // (By months and years, it comes as the time moved says: the 28th of February gone to the 1st of March, on
            // the first of each month, from the month as many before as its first was.)
            Some(repeat) if days != 0 && matches!(repeat.unit, Unit::Month | Unit::Year) && repeat.days(first_day, from_day).last() == Some(&from_day) => {
                let mut now = moved_by(&repeat, to_day_of, days);
                goes = now.begun(to_day_of, month_at(from_day) - month_at(first_day));
                let months = month_at(to_day_of) - month_at(from_day);
                // (Its last time in the month that one goes to, or by that month's end where it has no such day.)
                if let super::repeat::Ends::Until(until) = repeat.ends {
                    let last = repeat.all_days(own_day).and_then(|days| days.last().copied()).unwrap_or(until);
                    let at = month_at(last.plus(first_day.number() - own_day.number())) + months;
                    let (year, month) = (at.div_euclid(12), at.rem_euclid(12) as u32 + 1);
                    now.ends = super::repeat::Ends::Until(now.in_month_of(to_day_of, at).unwrap_or(Day { year, month, day: Day::month_days(year, month) }).max(goes));
                }
                shifted = Some((now, to_day_of, months));
                repeats.push(Some((repeat, now)));
            }
            Some(repeat) => repeats.push(Some((repeat, moved_by(&repeat, goes, by)))),
            None if by == 0 => repeats.push(None),
            None => return false,
        }
    }
    // The day the series' day `own` (on its own clock) goes to: as many days on, but by months and years, whose days are
    // not as far from each other as they were: the time it is in the month that one goes to (moved from a time its rule
    // does not make: the time it is of all of them). One its rule does not make (a date given
    // to it) as many days on. None where it comes no more by then.
    let day_moved = |own: Day| -> Option<Day> {
        match repeats.first() {
            Some(Some((was, _))) if shifted.is_some() && was.days(own_day, own).last() == Some(&own) => {
                let (now, on, months) = shifted.as_ref()?;
                let day = now.in_month_of(*on, month_at(own.plus(first_day.number() - own_day.number())) + months)?;
                (!matches!(now.ends, super::repeat::Ends::Until(last) if day > last)).then_some(day)
            }
            Some(Some((was, now))) if matches!(was.unit, Unit::Month | Unit::Year) && by != 0 => match was.days(own_day, own).iter().position(|one| *one == own) {
                Some(n) => now.day_at(goes, n),
                None => Some(own.plus(by)),
            },
            _ => Some(own.plus(by)),
        }
    };
    // A time of the series, as its day (moved), at the time `to` comes, written as `to` is.
    let moved = |moment: &Moment| -> Option<Moment> {
        let own = match moment {
            Moment::Date(day) => *day,
            other => values::day_of(slot_moment(&was, events::slot_of(other, zones)?, zones)?.wall()),
        };
        let day = day_moved(own)?;
        Some(match to {
            When::Days { .. } => Moment::Date(day),
            When::Floating { .. } => Moment::Floating(values::wall(day, time_of_day)),
            When::Timed { .. } => Moment::Zoned(values::wall(day, time_of_day), zone::windows_zones::this_pc_name()),
        })
    };
    // The end of a time from `start` on, as long as `long` (days, or seconds; the clock's own, where it is as `to` is).
    let after = |start: &Moment, long: Option<i64>| match start {
        Moment::Date(day) => Moment::Date(day.plus(long.unwrap_or(length / values::DAY))),
        Moment::Zoned(wall, name) => Moment::Zoned(zone::wall_of(here, zone::instant(here, *wall) + long.unwrap_or(length)), name.clone()),
        other => other.at(other.wall() + long.unwrap_or(length)),
    };
    // How long an event lasts: whether in days, and how many (else seconds).
    let lasts = |event: &Component| -> Option<(bool, i64)> {
        let start = event.property("DTSTART").and_then(values::moment)?;
        let seconds = ends_at(event, &start, zones)? - instant_of(&start, zones)?;
        Some(if start.is_date() { (true, (seconds / values::DAY).max(1)) } else { (false, seconds) })
    };
    let Some(new_start) = moved(&start) else { return false };
    let series = &mut calendar.components[master];
    local::set(series, "DURATION", None);
    local::set(series, "DTSTART", Some(values::written("DTSTART", &new_start)));
    local::set(series, "DTEND", Some(values::written("DTEND", &after(&new_start, None))));
    for (rule, repeat) in series.properties.iter_mut().filter(|p| p.name == "RRULE").zip(&repeats) {
        if let Some((_, now)) = repeat {
            rule.value = now.written(&new_start, zones);
            continue;
        }
        // (Its days as they are: the last of them ended with as its time of day is now.)
        let last = Rule::read(&rule.value).and_then(|rule| super::repeat::last_day(&rule.until?, &start, zones));
        let until = |part: &str| part.split_once('=').is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case("UNTIL"));
        rule.value = rule.value.split(';').map(|part| last.filter(|_| until(part)).map_or_else(|| part.to_string(), |last| super::repeat::until(last, &new_start, zones))).collect::<Vec<_>>().join(";");
    }
    series.properties = std::mem::take(&mut series.properties)
        .into_iter()
        .flat_map(|property| {
            if property.name != "EXDATE" && property.name != "RDATE" {
                return vec![property];
            }
            // (Each with how long it is, where it says so: a PERIOD.)
            let long = |one: &str| -> Option<i64> {
                let (from, to) = one.split_once('/')?;
                let at = |text: &str| values::moment(&Property { value: text.trim().to_string(), ..property.clone() }).and_then(|at| instant_of(&at, zones));
                values::duration(to).map(|long| long.days * values::DAY + long.seconds).or_else(|| Some(at(to)? - at(from)?))
            };
            let each = property.value.split(',').filter_map(|one| {
                let at = moved(values::moments(&Property { value: one.to_string(), ..property.clone() }).first()?)?;
                let mut written = values::written(&property.name, &at);
                if let Some(long) = long(one).filter(|_| !at.is_date()) {
                    written.parameters.push(("VALUE".into(), vec!["PERIOD".into()]));
                    written.value += &format!("/PT{long}S");
                }
                Some(written)
            });
            each.collect()
        })
        .collect();
    let mut taken_out = Vec::new();
    calendar.components.retain_mut(|exception| {
        let Some(at) = exception.property("RECURRENCE-ID").filter(|_| of_uid(exception, uid)).and_then(values::moment) else { return true };
        let Some(now) = moved(&at) else { return false };
        if now != at && cancelled(exception) {
            // (A time Google took out of the series: written as one taken out, for the time it is now.)
            taken_out.push(values::written("EXDATE", &now));
            return false;
        }
        let before = exception.clone();
        if now != at {
            local::set(exception, "RECURRENCE-ID", Some(values::written("RECURRENCE-ID", &now)));
            local::set(exception, "X-GLANCE-ID", None);
        }
        let begins = exception.property("DTSTART").and_then(values::moment).and_then(|start| events::slot_of(&start, zones));
        if !cancelled(exception) && begins.is_some() && begins == events::slot_of(&at, zones) {
            // (As long as the series is, where it was, else as long as it is.)
            let own = lasts(exception).filter(|own| Some(*own) != lasts(&was) && own.0 == now.is_date());
            local::set(exception, "DURATION", None);
            local::set(exception, "DTSTART", Some(values::written("DTSTART", &now)));
            local::set(exception, "DTEND", Some(values::written("DTEND", &after(&now, own.map(|own| own.1)))));
        }
        if *exception != before {
            marked(exception);
        }
        true
    });
    if let Some(series) = calendar.components.iter_mut().find(|c| of_uid(c, uid) && c.property("RECURRENCE-ID").is_none()) {
        series.properties.extend(taken_out);
        marked(series);
    }
    true
}

/// `repeat` of an event moved `days` days, to begin on `to`: its weekdays moved with it (with the days its weeks begin
/// on, where weeks are passed over: which days are of one week stays), its way of coming in a month kept where that day
/// has it, the day it ends on moved as far.
pub fn moved_by(repeat: &Repeat, to: Day, days: i64) -> Repeat {
    use super::repeat::Ends;
    let by = days.rem_euclid(7) as usize;
    let mut moved = *repeat;
    if repeat.unit == Unit::Week {
        moved.weekdays = std::array::from_fn(|n| repeat.weekdays[(n + 7 - by) % 7]);
        if repeat.every > 1 && repeat.weekdays.iter().filter(|on| **on).count() > 1 {
            moved.week_start = (repeat.week_start + by as u32) % 7;
        }
    }
    if repeat.unit == Unit::Month && days != 0 && !Repeat::in_months(to).contains(&repeat.in_month) {
        moved.in_month = InMonth::Date;
    }
    if let Ends::Until(day) = repeat.ends {
        moved.ends = Ends::Until(day.plus(days));
    }
    moved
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

/// `new_event`, repeating as `repeat` says (none: not): from the first day it comes on.
pub fn new_repeating(uid: &str, title: &str, when: When, repeat: Option<Repeat>) -> Component {
    let event = new_event(uid, title, when);
    let Some(repeat) = repeat else { return event };
    let slot = match when {
        When::Days { first, .. } => Slot::Day(first),
        When::Timed { start, .. } => Slot::Instant(start),
        When::Floating { start, .. } => Slot::Floating(start),
    };
    let mut calendar = Component { name: "VCALENDAR".into(), properties: Vec::new(), components: vec![event.clone()] };
    set_repeat(&mut calendar, uid, slot, when, Some(repeat), &Zones::default());
    let mut event = calendar.components.into_iter().find(|c| c.name == "VEVENT").unwrap_or(event);
    // (Made, not changed.)
    local::set(&mut event, "SEQUENCE", Some(local::property("SEQUENCE", "0")));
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

    /// `super::apply`, the event gone on with from a time known by "fresh".
    fn apply(calendar: &mut Component, uid: &str, slot: Slot, shown: When, scope: Scope, change: &Change) -> bool {
        super::apply(calendar, uid, slot, shown, scope, change, "fresh")
    }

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

    /// A time of this PC's clock, an hour long.
    fn hour(d: Day, h: i64) -> When {
        let here = zone::windows_zones::this_pc();
        let at = |h: i64| zone::instant(here.as_ref(), values::wall(d, h * 3600));
        timed(at(h), at(h + 1))
    }

    fn slot(when: When) -> Slot {
        match when {
            When::Days { first, .. } => Slot::Day(first),
            When::Timed { start, .. } => Slot::Instant(start),
            When::Floating { start, .. } => Slot::Floating(start),
        }
    }

    /// The days its events come on from `from` for 200 days, on this PC's clock, each with its title.
    /// A monthly event moved by one of its times comes on the day that time goes to, whatever the days between: the 28th
    /// of February to the 1st of March, on the first of every month from the 1st of February, and the second Tuesday to
    /// the day after, on the second Wednesday where the first month begins on one.
    #[test]
    fn a_monthly_event_moved_comes_on_the_day_it_is_moved_to() {
        let timed = |on: Day| {
            let start = zone::instant(zone::windows_zones::this_pc().as_ref(), values::wall(on, 9 * 3600));
            (Slot::Instant(start), When::Timed { start, end: start + 3600 })
        };
        let name = zone::windows_zones::this_pc_name();
        let made = |date: &str, rule: &str| calendar(&format!("BEGIN:VEVENT\r\nUID:m\r\nSUMMARY:m\r\nDTSTART;TZID={name}:{date}T090000\r\nDTEND;TZID={name}:{date}T100000\r\nRRULE:{rule}\r\nEND:VEVENT\r\n"));
        let moved = |calendar: &mut Component, from: Day, to: Day| {
            let ((slot, when), (_, goes)) = (timed(from), timed(to));
            assert!(apply(calendar, "m", slot, when, Scope::All, &Change::Set(Field::When(goes))));
        };
        let first = |calendar: &Component, from: Day| days(calendar, from).into_iter().map(|(day, _)| day).take(4).collect::<Vec<_>>();
        let mut one = made("20270128", "FREQ=MONTHLY");
        moved(&mut one, day(2027, 2, 28), day(2027, 3, 1));
        assert_eq!(first(&one, day(2027, 1, 1)), [day(2027, 2, 1), day(2027, 3, 1), day(2027, 4, 1), day(2027, 5, 1)]);
        // (The 14th of September 2027 is its second Tuesday, the 15th its third Wednesday.)
        let mut two = made("20270914", "FREQ=MONTHLY;BYDAY=2TU");
        moved(&mut two, day(2027, 10, 12), day(2027, 10, 13));
        assert_eq!(first(&two, day(2027, 9, 1)), [day(2027, 9, 8), day(2027, 10, 13), day(2027, 11, 10), day(2027, 12, 8)]);
        // Ended with a day, it comes as many times as it did.
        let mut ended = made("20270130", "FREQ=MONTHLY;BYMONTHDAY=30;UNTIL=20270630T235959Z");
        moved(&mut ended, day(2027, 4, 30), day(2027, 5, 2));
        assert_eq!(first(&ended, day(2027, 1, 1)), [day(2027, 2, 2), day(2027, 3, 2), day(2027, 4, 2), day(2027, 5, 2)]);
        assert_eq!(days(&ended, day(2027, 1, 1)).last().unwrap().0, day(2027, 7, 2));
        // (To a day February has too: the time moved is there, and the last one.)
        let mut shorter = made("20270130", "FREQ=MONTHLY;UNTIL=20270330T235959Z");
        moved(&mut shorter, day(2027, 3, 30), day(2027, 3, 28));
        assert_eq!(first(&shorter, day(2027, 1, 1)), [day(2027, 1, 28), day(2027, 2, 28), day(2027, 3, 28)]);
        // Its hour alone changed, a fifth Friday stays one.
        let mut fifth = made("20270129", "FREQ=MONTHLY;BYDAY=5FR");
        let (slot, when) = timed(day(2027, 1, 29));
        let When::Timed { start, end } = when else { unreachable!() };
        assert!(apply(&mut fifth, "m", slot, when, Scope::All, &Change::Set(Field::When(When::Timed { start: start + 3600, end: end + 3600 }))));
        assert_eq!(first(&fifth, day(2027, 1, 1)), [day(2027, 1, 29), day(2027, 4, 30)]);
    }

    /// An event one time of which others were invited to is not made two: they would not go with it.
    #[test]
    fn an_event_with_guests_at_one_time_is_not_made_two() {
        let events = |more: &str| calendar(&format!("BEGIN:VEVENT\r\nUID:g\r\nDTSTART:20261207T090000Z\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:g\r\nRECURRENCE-ID:20261221T090000Z\r\nDTSTART:20261221T100000Z\r\n{more}END:VEVENT\r\n"));
        assert!(splits(&records(&events("")).remove(0)));
        assert!(!splits(&records(&events("X-GLANCE-INVITED:TRUE\r\n")).remove(0)));
    }

    fn days(calendar: &Component, from: Day) -> Vec<(Day, String)> {
        let zones = Zones::of(calendar);
        let here = zone::windows_zones::this_pc();
        let range = Range { from, to: from.plus(200), here: here.as_ref() };
        let mut all: Vec<events::Occurrence> = records(calendar).iter().flat_map(|record| expand(record, &zones, &range).occurrences).collect();
        all.sort_by_key(|o| events::sort_key(&o.when, here.as_ref()));
        all.into_iter()
            .map(|o| {
                let day = match o.when {
                    When::Days { first, .. } => first,
                    When::Timed { start, .. } => values::day_of(zone::wall_of(here.as_ref(), start)),
                    When::Floating { start, .. } => values::day_of(start),
                };
                (day, o.title)
            })
            .collect()
    }

    /// An event of this PC's calendar titled Swim, an hour from 19:00 on `first`, repeating as `rule` says.
    fn swim(first: Day, rule: &str, more: &str) -> Component {
        let name = zone::windows_zones::this_pc_name();
        let date = format!("{:04}{:02}{:02}", first.year, first.month, first.day);
        calendar(&format!("BEGIN:VEVENT\r\nUID:s\r\nSUMMARY:Swim\r\nDTSTART;TZID={name}:{date}T190000\r\nDTEND;TZID={name}:{date}T200000\r\nRRULE:{rule}\r\nEND:VEVENT\r\n{more}"))
    }

    /// The exception of Swim for `on`, titled `title`.
    fn own(on: Day, title: &str) -> String {
        let name = zone::windows_zones::this_pc_name();
        let date = format!("{:04}{:02}{:02}", on.year, on.month, on.day);
        format!("BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID;TZID={name}:{date}T190000\r\nSUMMARY:{title}\r\nDTSTART;TZID={name}:{date}T190000\r\nDTEND;TZID={name}:{date}T200000\r\nEND:VEVENT\r\n")
    }

    fn repeat(unit: Unit, start: Day) -> Repeat {
        Repeat::every(unit, start, false)
    }

    /// Changed from one of its times on, a series is two: the times before as they were, those from it on changed, as
    /// many as there were, what was changed or taken out of single times with the one it is of.
    #[test]
    fn a_series_changed_from_a_time_on_is_two() {
        let tuesday = day(2026, 12, 1);
        let mut series = swim(tuesday, "FREQ=WEEKLY;COUNT=6", &(own(day(2026, 12, 8), "Early") + &own(day(2026, 12, 29), "Late")));
        assert!(apply(&mut series, "s", slot(hour(day(2027, 1, 5), 19)), hour(day(2027, 1, 5), 19), Scope::One, &Change::Delete));
        let third = hour(day(2026, 12, 15), 19);
        assert!(apply(&mut series, "s", slot(third), third, Scope::Later, &Change::Set(Field::Title("Dive".into()))));
        let said: Vec<(Day, String)> = days(&series, tuesday);
        let is = |d: Day, title: &str| (d, title.to_string());
        assert_eq!(said, [is(tuesday, "Swim"), is(day(2026, 12, 8), "Early"), is(day(2026, 12, 15), "Dive"), is(day(2026, 12, 22), "Dive"), is(day(2026, 12, 29), "Dive")]);
        assert_eq!(records(&series).iter().map(|r| r.uid.as_str()).collect::<Vec<_>>(), ["s", "fresh"]);
        let later = records(&series).remove(1);
        assert_eq!(later.master.unwrap().property("RRULE").unwrap().value, "FREQ=WEEKLY;COUNT=4", "as many as were left, the one taken out among them");
        assert_eq!(later.exceptions.len(), 1);
        // From its first time on is all of it.
        let first = hour(tuesday, 19);
        assert!(apply(&mut series, "s", slot(first), first, Scope::Later, &Change::Set(Field::Title("Row".into()))));
        assert_eq!(records(&series).len(), 2);
        assert_eq!(days(&series, tuesday)[0].1, "Row");
        // Taken away from a time on, those before stay.
        let second = hour(day(2026, 12, 22), 19);
        assert!(apply(&mut series, "fresh", slot(second), second, Scope::Later, &Change::Delete));
        assert_eq!(days(&series, tuesday).len(), 3);
    }

    /// An event made to repeat comes at its time of the day the year round, from the day it is on, or the first after
    /// it its rule comes on.
    #[test]
    fn an_event_is_made_to_repeat() {
        let wednesday = day(2026, 12, 23);
        let when = hour(wednesday, 9);
        let single = {
            let When::Timed { start, .. } = when else { unreachable!() };
            let utc = values::written("DTSTART", &Moment::Utc(start)).value;
            calendar(&format!("BEGIN:VEVENT\r\nUID:s\r\nSUMMARY:Talk\r\nDTSTART:{utc}\r\nDURATION:PT1H\r\nEND:VEVENT\r\n"))
        };
        let mut weekly = single.clone();
        assert!(apply(&mut weekly, "s", slot(when), when, Scope::All, &Change::Set(Field::Repeat(Some(repeat(Unit::Week, wednesday))))));
        let zones = Zones::of(&weekly);
        let here = zone::windows_zones::this_pc();
        let all = expand(&records(&weekly)[0], &zones, &Range { from: wednesday, to: wednesday.plus(200), here: here.as_ref() }).occurrences;
        assert_eq!(all.len(), 29);
        assert!(all.iter().enumerate().all(|(n, o)| o.when == hour(wednesday.plus(7 * n as i64), 9)), "at nine, summer time or not");
        // On Fridays alone: from that Friday.
        let mut fridays = single.clone();
        let friday = Repeat { weekdays: [false, false, false, false, true, false, false], ..repeat(Unit::Week, wednesday) };
        assert!(apply(&mut fridays, "s", slot(when), when, Scope::All, &Change::Set(Field::Repeat(Some(friday)))));
        assert_eq!(days(&fridays, wednesday)[..2].iter().map(|(d, _)| *d).collect::<Vec<_>>(), [day(2026, 12, 25), day(2027, 1, 1)]);
    }

    /// Made not to repeat, the time it was set from stays, as it was changed on its own, the others gone: all of them, or
    /// those after it.
    #[test]
    fn a_series_made_not_to_repeat_leaves_the_time_it_was_set_from() {
        let tuesday = day(2026, 12, 1);
        let series = swim(tuesday, "FREQ=WEEKLY", &own(day(2026, 12, 15), "Final"));
        let third = hour(day(2026, 12, 15), 19);
        let mut all = series.clone();
        assert!(apply(&mut all, "s", slot(third), third, Scope::All, &Change::Set(Field::Repeat(None))));
        assert_eq!(days(&all, tuesday), [(day(2026, 12, 15), "Final".to_string())]);
        assert!(!repeats(records(&all)[0].master.as_ref().unwrap()));
        let mut later = series.clone();
        assert!(apply(&mut later, "s", slot(third), third, Scope::Later, &Change::Set(Field::Repeat(None))));
        assert_eq!(days(&later, tuesday).into_iter().map(|(_, title)| title).collect::<Vec<_>>(), ["Swim", "Swim", "Final"]);
    }

    /// Given another rule, a series keeps what was changed or taken out of single times where it still comes then, and
    /// no more.
    #[test]
    fn a_series_given_another_rule_keeps_what_is_still_its_own() {
        let tuesday = day(2026, 12, 1);
        let name = zone::windows_zones::this_pc_name();
        let mut series = swim(tuesday, "FREQ=WEEKLY", &(own(day(2026, 12, 8), "Odd") + &own(day(2026, 12, 15), "Even")));
        let master = series.components.iter_mut().find(|c| c.name == "VEVENT").unwrap();
        master.properties.push(ics::read(format!("BEGIN:X\r\nEXDATE;TZID={name}:20261222T190000,20261229T190000\r\nEND:X\r\n").as_bytes()).unwrap().remove(0).properties.remove(0));
        let every_two = Repeat { every: 2, ..repeat(Unit::Week, tuesday) };
        let first = hour(tuesday, 19);
        assert!(apply(&mut series, "s", slot(first), first, Scope::All, &Change::Set(Field::Repeat(Some(every_two)))));
        let is = |d: Day, title: &str| (d, title.to_string());
        assert_eq!(days(&series, tuesday)[..3], [is(tuesday, "Swim"), is(day(2026, 12, 15), "Even"), is(day(2027, 1, 12), "Swim")], "the 29th taken out still");
        let master = records(&series)[0].master.clone().unwrap();
        assert_eq!(master.all("EXDATE").flat_map(values::moments).count(), 1);
    }

    /// A series moved to another day comes on that day from then on, whatever its rule names: its weekdays, which days
    /// are of one week, its weekday of the month. What was changed of single times goes with them.
    #[test]
    fn a_series_moved_to_another_day_comes_on_it() {
        let wednesday = day(2026, 12, 2);
        let from = hour(wednesday, 19);
        let to = hour(day(2026, 12, 3), 20);
        let mut weekly = swim(wednesday, "FREQ=WEEKLY;BYDAY=WE;UNTIL=20270101T235959Z", &own(day(2026, 12, 16), "Final"));
        assert!(apply(&mut weekly, "s", slot(from), from, Scope::All, &Change::Set(Field::When(to))));
        let is = |d: u32, title: &str| (day(2026, 12, d), title.to_string());
        // (The one with a title of its own comes when they do.)
        assert_eq!(days(&weekly, wednesday), [is(3, "Swim"), is(10, "Swim"), is(17, "Final"), is(24, "Swim"), is(31, "Swim")]);
        // One moved on its own stays when it is, told from the others by the time it had among them. One taken out as
        // Google does it is out still.
        let name = zone::windows_zones::this_pc_name();
        let moved = own(day(2026, 12, 9), "Moved").replace("DTSTART;TZID=", "DTSTART;X-W=1;TZID=").replace(&format!("X-W=1;TZID={name}:20261209T19"), &format!("TZID={name}:20261212T09")).replace(&format!("DTEND;TZID={name}:20261209T20"), &format!("DTEND;TZID={name}:20261212T10"));
        let out = format!("BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID;TZID={name}:20261216T190000\r\nSTATUS:CANCELLED\r\nDTSTART;TZID={name}:20261216T190000\r\nEND:VEVENT\r\n");
        let mut weekly = swim(wednesday, "FREQ=WEEKLY;UNTIL=20261225T000000Z", &(moved + &out));
        assert!(apply(&mut weekly, "s", slot(from), from, Scope::All, &Change::Set(Field::When(to))));
        assert_eq!(days(&weekly, wednesday), [is(3, "Swim"), is(12, "Moved"), is(24, "Swim")]);
        assert_eq!(records(&weekly)[0].exceptions.len(), 1);
        // Monday and Sunday of every other week, a day on: Tuesday, and the Monday right after that week.
        let monday = day(2026, 12, 7);
        let mut other = swim(monday, "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,SU;COUNT=4", "");
        assert!(apply(&mut other, "s", slot(hour(monday, 19)), hour(monday, 19), Scope::All, &Change::Set(Field::When(hour(monday.plus(1), 19)))));
        assert_eq!(days(&other, monday).iter().map(|(d, _)| *d).collect::<Vec<_>>(), [day(2026, 12, 8), day(2026, 12, 14), day(2026, 12, 22), day(2026, 12, 28)]);
        // The fourth Wednesday made the fourth Friday: the second of them, called off, is so still.
        let fourth = day(2026, 12, 23);
        let mut monthly = swim(fourth, "FREQ=MONTHLY;BYDAY=4WE;COUNT=4", "");
        let second = hour(day(2027, 1, 27), 19);
        assert!(apply(&mut monthly, "s", slot(second), second, Scope::One, &Change::Delete));
        assert!(apply(&mut monthly, "s", slot(hour(fourth, 19)), hour(fourth, 19), Scope::All, &Change::Set(Field::When(hour(day(2026, 12, 25), 19)))));
        assert_eq!(days(&monthly, fourth).iter().map(|(d, _)| *d).collect::<Vec<_>>(), [day(2026, 12, 25), day(2027, 2, 26), day(2027, 3, 26)]);
    }

    /// A series whose rule says more than Glance sets is given another time of the day, never another day, which its rule
    /// would not come on.
    #[test]
    fn a_series_of_another_app_s_rule_keeps_its_days() {
        let last = day(2026, 12, 31);
        let rule = "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1";
        let series = swim(last, rule, "");
        let from = hour(last, 19);
        let mut moved = series.clone();
        assert!(!apply(&mut moved, "s", slot(from), from, Scope::All, &Change::Set(Field::When(hour(last.plus(-1), 19)))));
        assert_eq!(moved, series);
        assert!(apply(&mut moved, "s", slot(from), from, Scope::All, &Change::Set(Field::When(hour(last, 8)))));
        assert_eq!(records(&moved)[0].master.as_ref().unwrap().property("RRULE").unwrap().value, rule);
        assert_eq!(days(&moved, last)[1].0, day(2027, 1, 29));
    }

    /// Changed elsewhere meanwhile, a series is not split, nor made one event, at a time it comes at no more. A rule that
    /// leaves no time of it is not taken. All times before it taken out, nothing of the first is left. An event made one
    /// again keeps its alarms, one from a place to another repeats by the first's clock.
    #[test]
    fn a_series_is_not_left_with_no_time_nor_changed_from_one_gone() {
        let tuesday = day(2026, 12, 1);
        let second = hour(tuesday.plus(7), 19);
        let alarm = "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VEVENT";
        let mut series = swim(tuesday, "FREQ=WEEKLY", "");
        let once = Change::Set(Field::Repeat(None));
        assert!(apply(&mut series, "s", slot(second), second, Scope::One, &Change::Delete));
        for (scope, change) in [(Scope::All, once.clone()), (Scope::Later, once.clone()), (Scope::Later, Change::Delete), (Scope::Later, Change::Set(Field::Title("x".into())))] {
            assert!(!apply(&mut series.clone(), "s", slot(second), second, scope, &change), "{scope:?} {change:?}");
        }
        let (first, third) = (hour(tuesday, 19), hour(tuesday.plus(14), 19));
        assert!(apply(&mut series, "s", slot(first), first, Scope::One, &Change::Delete));
        let ends = Repeat { ends: super::super::repeat::Ends::Until(tuesday.plus(7)), ..repeat(Unit::Week, tuesday) };
        assert!(!apply(&mut series.clone(), "s", slot(third), third, Scope::All, &Change::Set(Field::Repeat(Some(ends)))));
        assert!(apply(&mut series, "s", slot(third), third, Scope::Later, &Change::Set(Field::Title("Dive".into()))));
        assert_eq!(records(&series).len(), 1);
        let text = ics::written(&swim(tuesday, "FREQ=WEEKLY", "").components).replace("END:VEVENT", alarm);
        let mut alarmed = calendar(&text);
        assert!(apply(&mut alarmed, "s", slot(third), third, Scope::All, &once));
        assert_eq!((days(&alarmed, tuesday).len(), alarmed.components.iter().find(|c| c.name == "VEVENT").unwrap().components.len()), (1, 1));
        let mut flight = calendar("BEGIN:VEVENT\r\nUID:s\r\nDTSTART;TZID=America/New_York:20261201T100000\r\nDTEND;TZID=America/Los_Angeles:20261201T130000\r\nEND:VEVENT\r\n");
        let when = timed(utc(2026, 12, 1, 15, 0), utc(2026, 12, 1, 21, 0));
        assert!(apply(&mut flight, "s", slot(when), when, Scope::All, &Change::Set(Field::Repeat(Some(repeat(Unit::Week, tuesday))))));
        let zone_of = |name: &str| flight.components.iter().find(|c| c.name == "VEVENT").unwrap().property(name).unwrap().parameter("TZID").map(str::to_string);
        assert_eq!(zone_of("DTSTART"), zone_of("DTEND"));
        assert_eq!(times(&flight)[0].1, when);
    }

    /// Dates given to a series besides its rule go as many days on as it does, one with a length of its own keeping it,
    /// and it is not made two. A leap day's is found however many years on.
    #[test]
    fn dates_given_to_a_series_go_with_it() {
        let name = zone::windows_zones::this_pc_name();
        let first = day(2026, 12, 15);
        let mut series = swim(first, "FREQ=MONTHLY;COUNT=2", "");
        let master = series.components.iter_mut().find(|c| c.name == "VEVENT").unwrap();
        master.properties.push(Property { name: "RDATE".into(), parameters: vec![("TZID".into(), vec![name.clone()]), ("VALUE".into(), vec!["PERIOD".into()])], value: "20261220T190000/PT3H".into() });
        assert!(!splits(&records(&series)[0]));
        let (from, to) = (hour(first, 19), hour(first.plus(2), 20));
        assert!(!apply(&mut series.clone(), "s", slot(hour(day(2026, 12, 20), 19)), from, Scope::Later, &Change::Delete));
        assert!(apply(&mut series, "s", slot(from), from, Scope::All, &Change::Set(Field::When(to))));
        assert_eq!(days(&series, first).into_iter().map(|(d, _)| d).collect::<Vec<_>>(), [first.plus(2), day(2026, 12, 22), day(2027, 1, 17)]);
        let given = records(&series)[0].master.clone().unwrap().property("RDATE").unwrap().clone();
        assert_eq!((given.value.as_str(), given.parameter("VALUE")), ("20261222T200000/PT10800S", Some("PERIOD")));
        let yearly = repeat(Unit::Year, day(2024, 3, 1));
        assert_eq!(moved_by(&yearly, day(2024, 2, 29), -1).day_at(day(2024, 2, 29), 10), Some(day(2064, 2, 29)));
    }

    /// An event others are invited to, or with a meeting made for it, is not made two (the one made anew would have
    /// neither), nor one that does not repeat, or whose rule is not all known.
    #[test]
    fn an_event_bound_to_its_account_is_not_made_two() {
        let of = |more: &str, rule: &str| splits(&records(&calendar(&format!("BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261201T140000Z\r\n{rule}{more}END:VEVENT\r\n")))[0]);
        assert!(of("", "RRULE:FREQ=DAILY\r\n"));
        assert!(!of("", ""));
        assert!(!of("X-GLANCE-INVITED:TRUE\r\n", "RRULE:FREQ=DAILY\r\n"));
        assert!(!of("X-GLANCE-MEETING:TRUE\r\n", "RRULE:FREQ=DAILY\r\n"));
        assert!(!of("", "RRULE:FREQ=MONTHLY;RSCALE=CHINESE\r\n"));
    }
}
