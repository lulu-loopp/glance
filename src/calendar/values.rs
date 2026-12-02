//! iCalendar's values of time (RFC 5545 3.3): DATE, DATE-TIME (in UTC, in a named zone, or floating) and DURATION, and
//! the clocks they are told in.

use crate::todo::Day;

use super::ics::Property;

/// A moment told by a clock: seconds from 1970-01-01 00:00 of that clock. In UTC, an instant, told by a zone's wall
/// clock (`Wall`), a time of a day there, the same count as `remind::Local` keeps of this PC's.
pub type Utc = i64;
pub type Wall = i64;

pub const DAY: i64 = 86_400;

/// The wall clock's `seconds` of `day`.
pub fn wall(day: Day, seconds: i64) -> Wall {
    day.number() * DAY + seconds
}

/// The day of `wall`.
pub fn day_of(wall: Wall) -> Day {
    Day::from_number(wall.div_euclid(DAY))
}

/// The seconds of its day `wall` is at.
pub fn seconds_of(wall: Wall) -> i64 {
    wall.rem_euclid(DAY)
}

/// A DATE or DATE-TIME property's value, as it is written.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Moment {
    /// A day (VALUE=DATE).
    Date(Day),
    /// A time with no zone: whatever wall clock reads it.
    Floating(Wall),
    /// A time in UTC (`Z`).
    Utc(Utc),
    /// A time of the zone named (TZID).
    Zoned(Wall, String),
}

impl Moment {
    /// Its day and time as its own clock tells them (a day: its beginning).
    pub fn wall(&self) -> Wall {
        match self {
            Moment::Date(day) => wall(*day, 0),
            Moment::Floating(wall) | Moment::Utc(wall) | Moment::Zoned(wall, _) => *wall,
        }
    }

    pub fn is_date(&self) -> bool {
        matches!(self, Moment::Date(_))
    }

    /// The same kind of moment (same zone, same type) at `wall`.
    pub fn at(&self, wall: Wall) -> Moment {
        match self {
            Moment::Date(_) => Moment::Date(day_of(wall)),
            Moment::Floating(_) => Moment::Floating(wall),
            Moment::Utc(_) => Moment::Utc(wall),
            Moment::Zoned(_, zone) => Moment::Zoned(wall, zone.clone()),
        }
    }
}

/// The moment a DATE or DATE-TIME property tells (`DTSTART`, `DTEND`, `RECURRENCE-ID`…).
pub fn moment(property: &Property) -> Option<Moment> {
    let value = property.value.trim();
    let date_only = property.parameter("VALUE").is_some_and(|v| v.eq_ignore_ascii_case("DATE")) || value.len() == 8;
    if date_only {
        return date(value).map(Moment::Date);
    }
    let (wall, utc) = date_time(value)?;
    Some(match property.parameter("TZID") {
        _ if utc => Moment::Utc(wall),
        Some(zone) => Moment::Zoned(wall, zone.to_string()),
        None => Moment::Floating(wall),
    })
}

/// The moments of a property that may hold several (`EXDATE`, `RDATE`): comma between them. A PERIOD of RDATE
/// (`start/end`) is taken by its start.
pub fn moments(property: &Property) -> Vec<Moment> {
    property
        .value
        .split(',')
        .filter_map(|one| {
            let one = one.split('/').next()?.trim();
            moment(&Property { value: one.to_string(), ..property.clone() })
        })
        .collect()
}

/// `YYYYMMDD`.
pub fn date(value: &str) -> Option<Day> {
    let bytes = value.as_bytes();
    if bytes.len() != 8 || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Day::of(value[0..4].parse().ok()?, value[4..6].parse().ok()?, value[6..8].parse().ok()?)
}

/// `YYYYMMDDTHHMMSS`, `Z` after it where it is in UTC: its wall time, and whether in UTC. A second of 60 (a leap
/// second) is taken as the next minute's first.
pub fn date_time(value: &str) -> Option<(Wall, bool)> {
    let (value, utc) = match value.strip_suffix(['Z', 'z']) {
        Some(value) => (value, true),
        None => (value, false),
    };
    let (day, time) = value.split_once(['T', 't'])?;
    let day = date(day)?;
    let bytes = time.as_bytes();
    if bytes.len() != 6 || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let (hour, minute, second): (i64, i64, i64) = (time[0..2].parse().ok()?, time[2..4].parse().ok()?, time[4..6].parse().ok()?);
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some((wall(day, hour * 3600 + minute * 60 + second), utc))
}

/// `moment` written as a property's value, with its parameters: a day `VALUE=DATE`, a zone's time its `TZID`.
pub fn written(name: &str, moment: &Moment) -> Property {
    let day_text = |day: Day| format!("{:04}{:02}{:02}", day.year, day.month, day.day);
    let time_text = |wall: Wall| {
        let s = seconds_of(wall);
        format!("{}T{:02}{:02}{:02}", day_text(day_of(wall)), s / 3600, s / 60 % 60, s % 60)
    };
    let (parameters, value) = match moment {
        Moment::Date(day) => (vec![("VALUE".to_string(), vec!["DATE".to_string()])], day_text(*day)),
        Moment::Floating(wall) => (vec![], time_text(*wall)),
        Moment::Utc(wall) => (vec![], time_text(*wall) + "Z"),
        Moment::Zoned(wall, zone) => (vec![("TZID".to_string(), vec![zone.clone()])], time_text(*wall)),
    };
    Property { name: name.to_string(), parameters, value }
}

/// A DURATION (RFC 5545 3.3.6): days (weeks counted as seven) kept apart from the time, as a day is not always 24
/// hours of a zone's clock (one is added on the calendar, the time as it passes).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Duration {
    pub days: i64,
    pub seconds: i64,
}

/// `[+-]P…` read.
pub fn duration(value: &str) -> Option<Duration> {
    let value = value.trim();
    let (sign, value) = match value.as_bytes().first()? {
        b'-' => (-1, &value[1..]),
        b'+' => (1, &value[1..]),
        _ => (1, value),
    };
    let value = value.strip_prefix(['P', 'p'])?;
    let mut found = Duration::default();
    let mut number = String::new();
    let mut in_time = false;
    let mut any = false;
    for c in value.chars() {
        match c.to_ascii_uppercase() {
            '0'..='9' => number.push(c),
            'T' if !in_time && number.is_empty() => in_time = true,
            unit => {
                let n: i64 = number.parse().ok()?;
                number.clear();
                any = true;
                match (unit, in_time) {
                    ('W', false) => found.days += n * 7,
                    ('D', false) => found.days += n,
                    ('H', true) => found.seconds += n * 3600,
                    ('M', true) => found.seconds += n * 60,
                    ('S', true) => found.seconds += n,
                    _ => return None,
                }
            }
        }
    }
    (any && number.is_empty()).then_some(Duration { days: sign * found.days, seconds: sign * found.seconds })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn property(value: &str, parameters: &[(&str, &str)]) -> Property {
        Property { name: "DTSTART".into(), parameters: parameters.iter().map(|(n, v)| (n.to_string(), vec![v.to_string()])).collect(), value: value.into() }
    }

    #[test]
    fn each_kind_of_moment_is_read() {
        let d = Day::of(2026, 12, 1).unwrap();
        assert_eq!(moment(&property("20261201", &[("VALUE", "DATE")])), Some(Moment::Date(d)));
        assert_eq!(moment(&property("20261201", &[])), Some(Moment::Date(d)));
        assert_eq!(moment(&property("20261201T150000Z", &[])), Some(Moment::Utc(wall(d, 15 * 3600))));
        assert_eq!(moment(&property("20261201T150000", &[("TZID", "Asia/Shanghai")])), Some(Moment::Zoned(wall(d, 15 * 3600), "Asia/Shanghai".into())));
        assert_eq!(moment(&property("20261201T150000", &[])), Some(Moment::Floating(wall(d, 15 * 3600))));
        assert_eq!(moment(&property("20261301T150000", &[])), None);
        assert_eq!(moment(&property("20261201T250000", &[])), None);
    }

    #[test]
    fn several_moments_and_periods_are_read() {
        let found = moments(&property("20261201T090000Z,20261203T090000Z/PT1H", &[]));
        assert_eq!(found.len(), 2);
        assert_eq!(found[1], Moment::Utc(wall(Day::of(2026, 12, 3).unwrap(), 9 * 3600)));
    }

    #[test]
    fn durations_keep_days_apart_from_time() {
        assert_eq!(duration("PT1H30M"), Some(Duration { days: 0, seconds: 5400 }));
        assert_eq!(duration("P1W2DT3S"), Some(Duration { days: 9, seconds: 3 }));
        assert_eq!(duration("-P1D"), Some(Duration { days: -1, seconds: 0 }));
        assert_eq!(duration("P"), None);
        assert_eq!(duration("PT5"), None);
        assert_eq!(duration("P1H"), None);
    }

    #[test]
    fn moments_are_written_as_they_read() {
        let d = Day::of(2027, 1, 9).unwrap();
        for m in [Moment::Date(d), Moment::Utc(wall(d, 3661)), Moment::Zoned(wall(d, 7200), "Europe/Berlin".into()), Moment::Floating(wall(d, 59))] {
            assert_eq!(moment(&written("DTSTART", &m)), Some(m));
        }
    }
}
