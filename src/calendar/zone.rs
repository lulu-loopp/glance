//! Time zones: how far a zone's wall clock is from UTC at an instant, and the instant a wall time of a zone is.
//!
//! A calendar's file defines the zones its times are told in (VTIMEZONE, RFC 5545 3.6.5): those definitions are read
//! here and used as they are. A zone named and not defined in the file is told by Windows' own zone data (see
//! `windows_zone`); this PC's own zone, for what is shown, as Windows keeps it.

use std::sync::OnceLock;

use super::ics::Component;
use super::rule::{Judged, Rule};
use super::values::{self, Moment, Utc, Wall, DAY};

/// A time zone: how many seconds its wall clock is ahead of UTC at `utc`.
pub trait Zone: Send + Sync {
    fn offset(&self, utc: Utc) -> i64;
}

/// The wall time of `utc` in `zone`.
pub fn wall_of(zone: &dyn Zone, utc: Utc) -> Wall {
    utc + zone.offset(utc)
}

/// The instant `wall` is in `zone`, as RFC 5545 3.3.5 tells it where the clock was changed: a wall time that came twice
/// (the clock turned back) is the first of them; one that never came (the clock turned forward past it) is read with
/// the offset before the change (so it lands as far after the change as it was meant to be after the time before).
pub fn instant(zone: &dyn Zone, wall: Wall) -> Utc {
    // The offsets about it: a zone's clock changes at most once in a day.
    let before = zone.offset(wall - DAY);
    let after = zone.offset(wall + DAY);
    let mut found: Option<Utc> = None;
    for offset in [before, after] {
        let utc = wall - offset;
        if zone.offset(utc) == offset {
            found = Some(found.map_or(utc, |f: Utc| f.min(utc)));
        }
    }
    found.unwrap_or(wall - before)
}

/// A zone whose clock is never changed.
pub struct Fixed(pub i64);

impl Zone for Fixed {
    fn offset(&self, _: Utc) -> i64 {
        self.0
    }
}

/// A zone as a VTIMEZONE defines it: the changes of its clock, each the instant from which an offset holds, in order.
pub struct Defined {
    pub name: String,
    observances: Vec<Observance>,
    changes: OnceLock<Vec<(Utc, i64)>>,
}

/// One STANDARD or DAYLIGHT of a VTIMEZONE: from when (its wall time, told with the offset before it), the offsets
/// before and after, and when again (a rule, days).
struct Observance {
    start: Wall,
    from: i64,
    to: i64,
    rule: Option<Rule>,
    dates: Vec<Wall>,
}

/// The last year a zone's rule is told for: later instants keep the last change before it.
const LAST_YEAR: i32 = 2200;

impl Defined {
    /// The zone a VTIMEZONE defines. None where it defines no observance it can be told by.
    pub fn read(component: &Component) -> Option<Defined> {
        let name = component.property("TZID")?.value.trim().to_string();
        let mut observances = Vec::new();
        for part in &component.components {
            if part.name != "STANDARD" && part.name != "DAYLIGHT" {
                continue;
            }
            let Some(start) = part.property("DTSTART").and_then(values::moment) else { continue };
            let (Some(from), Some(to)) = (part.property("TZOFFSETFROM").and_then(|p| offset(&p.value)), part.property("TZOFFSETTO").and_then(|p| offset(&p.value))) else { continue };
            let rule = part.property("RRULE").and_then(|p| Rule::read(&p.value));
            let dates = part.all("RDATE").flat_map(values::moments).map(|m| m.wall()).collect();
            observances.push(Observance { start: start.wall(), from, to, rule, dates });
        }
        (!observances.is_empty()).then(|| Defined { name, observances, changes: OnceLock::new() })
    }

    fn changes(&self) -> &[(Utc, i64)] {
        self.changes.get_or_init(|| {
            let last = values::wall(crate::todo::Day { year: LAST_YEAR, month: 1, day: 1 }, 0);
            let mut changes = Vec::new();
            for observance in &self.observances {
                let mut walls = vec![observance.start];
                if let Some(rule) = &observance.rule {
                    // A rule's UNTIL in a VTIMEZONE is in UTC: the wall time with the offset before the change.
                    let until = rule.until.clone();
                    let from = observance.from;
                    let judge = move |wall: Wall| {
                        let past = match &until {
                            Some(Moment::Utc(u)) => wall - from > *u,
                            Some(Moment::Date(day)) => values::day_of(wall) > *day,
                            Some(other) => wall > other.wall(),
                            None => false,
                        };
                        if past {
                            Judged::Stop
                        } else {
                            Judged::Keep
                        }
                    };
                    // A change a year, or a few: years enough, whatever the rule.
                    walls = rule.times(observance.start, false, last, &judge, 1_000_000).walls;
                }
                walls.extend(observance.dates.iter().copied());
                changes.extend(walls.into_iter().map(|wall| (wall - observance.from, observance.to)));
            }
            changes.sort_unstable();
            changes.dedup_by_key(|change| change.0);
            changes
        })
    }

    /// The offset before the first change it tells: the first observance's `from`.
    fn first_from(&self) -> i64 {
        self.observances.iter().min_by_key(|o| o.start - o.from).map_or(0, |o| o.from)
    }
}

impl Zone for Defined {
    fn offset(&self, utc: Utc) -> i64 {
        let changes = self.changes();
        match changes.partition_point(|&(at, _)| at <= utc) {
            0 => self.first_from(),
            n => changes[n - 1].1,
        }
    }
}

/// A UTC-OFFSET (`+0800`, `-0530`, `+013045`): seconds east of UTC.
pub fn offset(value: &str) -> Option<i64> {
    let value = value.trim();
    let (sign, digits) = match value.as_bytes().first()? {
        b'+' => (1, &value[1..]),
        b'-' => (-1, &value[1..]),
        _ => return None,
    };
    if !(digits.len() == 4 || digits.len() == 6) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours: i64 = digits[0..2].parse().ok()?;
    let minutes: i64 = digits[2..4].parse().ok()?;
    let seconds: i64 = if digits.len() == 6 { digits[4..6].parse().ok()? } else { 0 };
    Some(sign * (hours * 3600 + minutes * 60 + seconds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::ics;
    use crate::todo::Day;

    const NEW_YORK: &str = "BEGIN:VTIMEZONE\r\nTZID:America/New_York\r\nBEGIN:DAYLIGHT\r\nTZOFFSETFROM:-0500\r\nTZOFFSETTO:-0400\r\nDTSTART:20070311T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\r\nTZNAME:EDT\r\nEND:DAYLIGHT\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:-0400\r\nTZOFFSETTO:-0500\r\nDTSTART:20071104T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\r\nTZNAME:EST\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";

    fn new_york() -> Defined {
        Defined::read(&ics::read(NEW_YORK.as_bytes()).unwrap()[0]).unwrap()
    }

    fn wall(y: i32, m: u32, d: u32, h: i64, min: i64) -> Wall {
        values::wall(Day::of(y, m, d).unwrap(), h * 3600 + min * 60)
    }

    #[test]
    fn a_defined_zone_tells_its_offset_on_either_side_of_a_change() {
        let zone = new_york();
        // 2026: summer time from March 8 02:00 (07:00 UTC) to November 1 02:00 (06:00 UTC).
        assert_eq!(zone.offset(wall(2026, 3, 8, 6, 59)), -5 * 3600);
        assert_eq!(zone.offset(wall(2026, 3, 8, 7, 0)), -4 * 3600);
        assert_eq!(zone.offset(wall(2026, 11, 1, 5, 59)), -4 * 3600);
        assert_eq!(zone.offset(wall(2026, 11, 1, 6, 0)), -5 * 3600);
        // Before the first change it tells: the offset the first observance changes from.
        assert_eq!(zone.offset(wall(2001, 6, 1, 0, 0)), -5 * 3600);
    }

    #[test]
    fn a_wall_time_that_came_twice_or_never_is_read_as_rfc_5545_says() {
        let zone = new_york();
        // 01:30 on November 1 came twice: the first (summer time, 05:30 UTC).
        assert_eq!(instant(&zone, wall(2026, 11, 1, 1, 30)), wall(2026, 11, 1, 5, 30));
        // 02:30 on March 8 never came: read with the offset before (-5), 07:30 UTC, which is 03:30 summer time.
        assert_eq!(instant(&zone, wall(2026, 3, 8, 2, 30)), wall(2026, 3, 8, 7, 30));
        assert_eq!(wall_of(&zone, instant(&zone, wall(2026, 3, 8, 2, 30))), wall(2026, 3, 8, 3, 30));
        // An ordinary time.
        assert_eq!(instant(&zone, wall(2026, 7, 4, 9, 0)), wall(2026, 7, 4, 13, 0));
    }

    #[test]
    fn offsets_are_read() {
        assert_eq!(offset("+0800"), Some(8 * 3600));
        assert_eq!(offset("-0530"), Some(-(5 * 3600 + 30 * 60)));
        assert_eq!(offset("+013045"), Some(3600 + 30 * 60 + 45));
        assert_eq!(offset("0800"), None);
    }
}
