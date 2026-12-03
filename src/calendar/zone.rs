//! Time zones: how far a zone's wall clock is from UTC at an instant, and the instant a wall time of a zone is.
//!
//! Every zone is told the same way, by the changes of its clock (`Changes`), whoever tells them: a calendar's file,
//! where it defines a zone (VTIMEZONE, RFC 5545 3.6.5: used for that file's times alone), Windows' ICU, for a zone a
//! file names without defining (by its IANA name, or its Windows name), Windows itself, for this PC's zone.

use super::ics::Component;
use super::rule::{Judged, Rule};
use super::values::{self, Moment, Utc, Wall, DAY};
use crate::todo::Day;

/// A time zone: how many seconds its wall clock is ahead of UTC at `utc`.
pub trait Zone: Send + Sync {
    fn offset(&self, utc: Utc) -> i64;
}

/// The wall time of `utc` in `zone`.
pub fn wall_of(zone: &dyn Zone, utc: Utc) -> Wall {
    utc + zone.offset(utc)
}

/// The instant `wall` is in `zone`, as RFC 5545 3.3.5 tells it where the clock was changed: a wall time that came twice
/// (the clock turned back) is the first of them, one that never came (the clock turned forward past it) is read with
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

/// Whether `zone`'s clock ever showed `wall` (not, where it was turned forward past it).
pub fn shows(zone: &dyn Zone, wall: Wall) -> bool {
    wall_of(zone, instant(zone, wall)) == wall
}

/// A zone told by the changes of its clock: the offset before the first, and each change's instant and the offset from
/// it, in order.
#[derive(Clone, PartialEq, Debug)]
pub struct Changes {
    pub before: i64,
    pub list: Vec<(Utc, i64)>,
}

impl Changes {
    /// A zone whose clock is never changed.
    pub fn fixed(offset: i64) -> Changes {
        Changes { before: offset, list: Vec::new() }
    }

    /// `list` put in order, and changes that change nothing left out.
    fn ordered(before: i64, mut list: Vec<(Utc, i64)>) -> Changes {
        list.sort_unstable();
        list.dedup_by_key(|change| change.0);
        let mut kept: Vec<(Utc, i64)> = Vec::with_capacity(list.len());
        let mut was = before;
        for (at, offset) in list {
            if offset != was {
                kept.push((at, offset));
                was = offset;
            }
        }
        Changes { before, list: kept }
    }
}

impl Zone for Changes {
    fn offset(&self, utc: Utc) -> i64 {
        match self.list.partition_point(|&(at, _)| at <= utc) {
            0 => self.before,
            n => self.list[n - 1].1,
        }
    }
}

/// The first and last years zones are told for: before and after, the first and last offsets hold.
const FIRST_YEAR: i32 = 1900;
const LAST_YEAR: i32 = 2200;

/// The zone a VTIMEZONE defines, and its name (TZID). None where it defines no observance it can be told by.
pub fn defined(component: &Component) -> Option<(String, Changes)> {
    let name = component.property("TZID")?.value.trim().to_string();
    let last = values::wall(Day { year: LAST_YEAR, month: 1, day: 1 }, 0);
    // Each STANDARD and DAYLIGHT: from when (its wall time, told with the offset before it), the offsets before and
    // after, and when again (a rule, days).
    let mut list = Vec::new();
    let mut first: Option<(Utc, i64)> = None;
    for part in &component.components {
        if part.name != "STANDARD" && part.name != "DAYLIGHT" {
            continue;
        }
        let Some(start) = part.property("DTSTART").and_then(values::moment) else { continue };
        let (Some(from), Some(to)) = (part.property("TZOFFSETFROM").and_then(|p| offset(&p.value)), part.property("TZOFFSETTO").and_then(|p| offset(&p.value))) else { continue };
        let start = start.wall();
        let mut walls = vec![start];
        if let Some(rule) = part.property("RRULE").and_then(|p| Rule::read(&p.value)) {
            // A rule's UNTIL in a VTIMEZONE is in UTC: the wall time with the offset before the change.
            let until = rule.until.clone();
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
            walls = rule.times(start, false, last, &judge, 1_000_000).walls;
        }
        walls.extend(part.all("RDATE").flat_map(values::moments).map(|m| m.wall()));
        if first.is_none_or(|(at, _)| start - from < at) {
            first = Some((start - from, from));
        }
        list.extend(walls.into_iter().map(|wall| (wall - from, to)));
    }
    let (_, before) = first?;
    Some((name, Changes::ordered(before, list)))
}

/// A VTIMEZONE named `name` telling `changes` from `from` up to `to`: an observance for each kind of change (from one
/// offset to another), first at its first change, then at each of its others (RDATE), as any calendar reads them.
/// Each is DAYLIGHT where it turns the clock forward, STANDARD where back (a name only: the offsets tell the times).
pub fn vtimezone(name: &str, changes: &Changes, from: Utc, to: Utc) -> Component {
    use super::ics::Property;
    let property = |name: &str, value: String| Property { name: name.to_string(), parameters: Vec::new(), value };
    let offset_text = |offset: i64| {
        let sign = if offset < 0 { '-' } else { '+' };
        let offset = offset.abs();
        if offset % 60 == 0 {
            format!("{sign}{:02}{:02}", offset / 3600, offset / 60 % 60)
        } else {
            format!("{sign}{:02}{:02}{:02}", offset / 3600, offset / 60 % 60, offset % 60)
        }
    };
    let wall_text = |wall: Wall| values::written("DTSTART", &Moment::Floating(wall)).value;
    // The offset at `from`, held from then (the first observance), and each kind of change after it.
    let at_from = changes.offset(from);
    let mut kinds: Vec<((i64, i64), Vec<Wall>)> = Vec::new();
    let mut was = at_from;
    for &(at, offset) in changes.list.iter().filter(|&&(at, _)| at > from && at < to) {
        let wall = at + was;
        match kinds.iter_mut().find(|(kind, _)| *kind == (was, offset)) {
            Some((_, walls)) => walls.push(wall),
            None => kinds.push(((was, offset), vec![wall])),
        }
        was = offset;
    }
    let observance = |kind: &str, before: i64, after: i64, walls: &[Wall]| {
        let mut properties = vec![property("DTSTART", wall_text(walls[0])), property("TZOFFSETFROM", offset_text(before)), property("TZOFFSETTO", offset_text(after))];
        properties.extend(walls[1..].iter().map(|&wall| property("RDATE", wall_text(wall))));
        Component { name: kind.to_string(), properties, components: Vec::new() }
    };
    let mut components = vec![observance("STANDARD", at_from, at_from, &[from + at_from])];
    for ((before, after), walls) in &kinds {
        components.push(observance(if after > before { "DAYLIGHT" } else { "STANDARD" }, *before, *after, walls));
    }
    Component { name: "VTIMEZONE".to_string(), properties: vec![property("TZID", name.to_string())], components }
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

/// A rule of the Windows kind for a change of the clock (`SYSTEMTIME` in a `TIME_ZONE_INFORMATION`): in `month`, the
/// `week`th (5: the last) `weekday` (Sunday 0), at `seconds` of that day. Its day in `year`.
pub fn rule_day(year: i32, month: u32, weekday: u32, week: u32) -> Option<Day> {
    let first = Day::of(year, month, 1)?;
    let first_weekday = (first.weekday() + 1) % 7;
    let mut day = 1 + (weekday + 7 - first_weekday) % 7 + (week.clamp(1, 5) - 1) * 7;
    while day > Day::month_days(year, month) {
        day -= 7;
    }
    Day::of(year, month, day)
}

/// One year's rule of a zone of the Windows kind: its offset in standard time and in daylight time, and when each
/// begins (its day and the seconds of it, told by the clock before the change). No daylight time: `None`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct YearRule {
    pub standard: i64,
    pub daylight: i64,
    pub changes: Option<((Day, i64), (Day, i64))>,
}

/// The changes of a zone told year by year as Windows tells them (see `YearRule`): `rule_of` each year's.
pub fn from_years(rule_of: impl Fn(i32) -> YearRule) -> Changes {
    let mut list = Vec::new();
    let mut before = None;
    for year in FIRST_YEAR..=LAST_YEAR {
        let rule = rule_of(year);
        let january = values::wall(Day { year, month: 1, day: 1 }, 0);
        let Some(((daylight_day, daylight_at), (standard_day, standard_at))) = rule.changes else {
            before.get_or_insert(rule.standard);
            list.push((january - rule.standard, rule.standard));
            continue;
        };
        let daylight_from = values::wall(daylight_day, daylight_at);
        let standard_from = values::wall(standard_day, standard_at);
        // Where daylight time begins later in the year than it ends, the year begins in it (south of the equator).
        let at_new_year = if daylight_from > standard_from { rule.daylight } else { rule.standard };
        before.get_or_insert(at_new_year);
        list.push((january - at_new_year, at_new_year));
        list.push((daylight_from - rule.standard, rule.daylight));
        list.push((standard_from - rule.daylight, rule.standard));
    }
    Changes::ordered(before.unwrap_or(0), list)
}

/// Windows' own zone data: a zone by its IANA or Windows name (ICU's, which Windows has had since Windows 10 1703), and
/// this PC's zone.
#[cfg(windows)]
pub mod windows_zones {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use windows::core::PCSTR;
    use windows::Win32::Globalization::{
        ucal_close, ucal_get, ucal_getCanonicalTimeZoneID, ucal_getDefaultTimeZone, ucal_getTimeZoneIDForWindowsID, ucal_getTimeZoneTransitionDate, ucal_open, ucal_setMillis, UErrorCode, UCAL_DST_OFFSET, UCAL_GREGORIAN, UCAL_TZ_TRANSITION_NEXT, UCAL_ZONE_OFFSET,
    };
    use windows::Win32::System::Time::{GetDynamicTimeZoneInformation, GetTimeZoneInformationForYear, DYNAMIC_TIME_ZONE_INFORMATION, TIME_ZONE_INFORMATION};

    use super::{from_years, rule_day, Changes, YearRule, FIRST_YEAR, LAST_YEAR};
    use crate::system_libraries::Optional;
    use crate::todo::Day;

    /// The zones asked for by name, as ICU told them (None: not a zone ICU knows, or no ICU on this Windows).
    static NAMED: Mutex<Option<HashMap<String, Option<Arc<Changes>>>>> = Mutex::new(None);

    /// The zone named `name` (an IANA name, `Asia/Shanghai`, or a Windows one, `China Standard Time`).
    pub fn named(name: &str) -> Option<Arc<Changes>> {
        let mut named = NAMED.lock().unwrap();
        named.get_or_insert_with(HashMap::new).entry(name.to_string()).or_insert_with(|| told_by_icu(name).map(Arc::new)).clone()
    }

    fn failed(status: UErrorCode) -> bool {
        status.0 > 0
    }

    /// The IANA name of the zone named `name` (an IANA name, or a Windows one), as ICU tells it.
    pub fn iana(name: &str) -> Option<String> {
        let (id, length) = icu_id(name)?;
        Some(String::from_utf16_lossy(&id[..length as usize]))
    }

    /// The zone named `name` as ICU knows it: its IANA id, and how long it is.
    fn icu_id(name: &str) -> Option<([u16; 128], i32)> {
        if !Optional::Icu.present() {
            return None;
        }
        let wide: Vec<u16> = name.trim().encode_utf16().collect();
        let mut id = [0u16; 128];
        let mut system: i8 = 0;
        let mut status = UErrorCode::default();
        let length = unsafe { ucal_getCanonicalTimeZoneID(wide.as_ptr(), wide.len() as i32, id.as_mut_ptr(), id.len() as i32, &mut system, &mut status) };
        if !failed(status) && system != 0 && length > 0 {
            return Some((id, length));
        }
        let mut status = UErrorCode::default();
        let length = unsafe { ucal_getTimeZoneIDForWindowsID(wide.as_ptr(), wide.len() as i32, PCSTR::null(), id.as_mut_ptr(), id.len() as i32, &mut status) };
        (!failed(status) && length > 0).then_some((id, length))
    }

    fn told_by_icu(name: &str) -> Option<Changes> {
        let (id, length) = icu_id(name)?;
        let mut status = UErrorCode::default();
        let calendar = unsafe { ucal_open(id.as_ptr(), length, PCSTR(c"en_US".as_ptr().cast()), UCAL_GREGORIAN, &mut status) };
        if failed(status) || calendar.is_null() {
            return None;
        }
        let offset_at = |ms: f64| -> Option<i64> {
            let mut status = UErrorCode::default();
            unsafe { ucal_setMillis(calendar, ms, &mut status) };
            let zone = unsafe { ucal_get(calendar as _, UCAL_ZONE_OFFSET, &mut status) };
            let daylight = unsafe { ucal_get(calendar as _, UCAL_DST_OFFSET, &mut status) };
            (!failed(status)).then(|| (zone as i64 + daylight as i64) / 1000)
        };
        let first = super::values::wall(Day { year: FIRST_YEAR, month: 1, day: 1 }, 0) as f64 * 1000.0;
        let last = super::values::wall(Day { year: LAST_YEAR, month: 1, day: 1 }, 0) as f64 * 1000.0;
        let told = (|| {
            let before = offset_at(first)?;
            let mut list = Vec::new();
            let mut at = first;
            loop {
                let mut status = UErrorCode::default();
                let mut next = 0f64;
                let found = unsafe { ucal_getTimeZoneTransitionDate(calendar as _, UCAL_TZ_TRANSITION_NEXT, &mut next, &mut status) };
                if failed(status) || found == 0 || next > last || next <= at {
                    break;
                }
                list.push(((next / 1000.0).floor() as i64, offset_at(next)?));
                at = next;
            }
            Some(Changes::ordered(before, list))
        })();
        unsafe { ucal_close(calendar) };
        told
    }

    /// The name of this PC's zone: its IANA name (ICU's, where this Windows has it), else Windows' own.
    pub fn this_pc_name() -> String {
        if Optional::Icu.present() {
            let mut id = [0u16; 128];
            let mut status = UErrorCode::default();
            let length = unsafe { ucal_getDefaultTimeZone(id.as_mut_ptr(), id.len() as i32, &mut status) };
            if !failed(status) && length > 0 {
                let name = String::from_utf16_lossy(&id[..length as usize]);
                // ("Etc/Unknown" where ICU could not tell it.)
                if name != "Etc/Unknown" {
                    return name;
                }
            }
        }
        let mut dynamic = DYNAMIC_TIME_ZONE_INFORMATION::default();
        unsafe { GetDynamicTimeZoneInformation(&mut dynamic) };
        let key = &dynamic.TimeZoneKeyName;
        String::from_utf16_lossy(&key[..key.iter().position(|&c| c == 0).unwrap_or(key.len())])
    }

    /// This PC's zone as Windows keeps it, year by year (as it changed over the years where Windows knows it did).
    static THIS_PC: Mutex<Option<Arc<Changes>>> = Mutex::new(None);

    pub fn this_pc() -> Arc<Changes> {
        THIS_PC.lock().unwrap().get_or_insert_with(|| Arc::new(told_by_windows())).clone()
    }

    /// This PC's zone told again: after Windows says its time or zone changed.
    pub fn this_pc_changed() {
        *THIS_PC.lock().unwrap() = None;
    }

    fn told_by_windows() -> Changes {
        let mut dynamic = DYNAMIC_TIME_ZONE_INFORMATION::default();
        unsafe { GetDynamicTimeZoneInformation(&mut dynamic) };
        from_years(|year| {
            let mut info = TIME_ZONE_INFORMATION::default();
            if unsafe { GetTimeZoneInformationForYear(year as u16, Some(&dynamic), &mut info) }.is_err() {
                info.Bias = dynamic.Bias;
            }
            let standard = -((info.Bias + info.StandardBias) as i64) * 60;
            let daylight = -((info.Bias + info.DaylightBias) as i64) * 60;
            let when = |at: &windows::Win32::Foundation::SYSTEMTIME| -> Option<(Day, i64)> {
                if at.wMonth == 0 {
                    return None;
                }
                let day = if at.wYear != 0 { Day::of(at.wYear as i32, at.wMonth as u32, at.wDay as u32)? } else { rule_day(year, at.wMonth as u32, at.wDayOfWeek as u32, at.wDay as u32)? };
                Some((day, at.wHour as i64 * 3600 + at.wMinute as i64 * 60 + at.wSecond as i64))
            };
            let changes = match (when(&info.DaylightDate), when(&info.StandardDate)) {
                (Some(d), Some(s)) if info.DaylightBias != info.StandardBias => Some((d, s)),
                _ => None,
            };
            YearRule { standard, daylight, changes }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::ics;

    const NEW_YORK: &str = "BEGIN:VTIMEZONE\r\nTZID:America/New_York\r\nBEGIN:DAYLIGHT\r\nTZOFFSETFROM:-0500\r\nTZOFFSETTO:-0400\r\nDTSTART:20070311T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\r\nTZNAME:EDT\r\nEND:DAYLIGHT\r\nBEGIN:STANDARD\r\nTZOFFSETFROM:-0400\r\nTZOFFSETTO:-0500\r\nDTSTART:20071104T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\r\nTZNAME:EST\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";

    fn new_york() -> Changes {
        defined(&ics::read(NEW_YORK.as_bytes()).unwrap()[0]).unwrap().1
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
        assert!(!shows(&zone, wall(2026, 3, 8, 2, 30)));
        assert!(shows(&zone, wall(2026, 11, 1, 1, 30)));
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

    #[test]
    fn a_zone_written_reads_back_the_same() {
        let zone = new_york();
        let (from, to) = (wall(2020, 1, 1, 0, 0), wall(2030, 1, 1, 0, 0));
        let text = ics::written(&[vtimezone("America/New_York", &zone, from, to)]);
        let (name, again) = defined(&ics::read(text.as_bytes()).unwrap()[0]).unwrap();
        assert_eq!(name, "America/New_York");
        let mut at = from;
        while at < to {
            assert_eq!(again.offset(at), zone.offset(at), "{at}");
            at += 3 * 3600;
        }
        // Two kinds of change and the first observance: three, the rest as RDATEs.
        assert_eq!(ics::read(text.as_bytes()).unwrap()[0].components.len(), 3);
    }

    #[test]
    fn a_windows_rule_tells_its_day() {
        // The second Sunday of March 2026, the first of November, the last Sunday of October (Europe).
        assert_eq!(rule_day(2026, 3, 0, 2), Day::of(2026, 3, 8));
        assert_eq!(rule_day(2026, 11, 0, 1), Day::of(2026, 11, 1));
        assert_eq!(rule_day(2026, 10, 0, 5), Day::of(2026, 10, 25));
    }

    #[test]
    fn zones_told_year_by_year_on_both_sides_of_the_equator() {
        // Sydney: daylight time from the first Sunday of October 02:00 to the first Sunday of April 03:00 (+11 / +10).
        let sydney = from_years(|year| YearRule {
            standard: 10 * 3600,
            daylight: 11 * 3600,
            changes: Some(((rule_day(year, 10, 0, 1).unwrap(), 2 * 3600), (rule_day(year, 4, 0, 1).unwrap(), 3 * 3600))),
        });
        assert_eq!(sydney.offset(wall(2027, 1, 15, 0, 0)), 11 * 3600);
        assert_eq!(sydney.offset(wall(2027, 6, 15, 0, 0)), 10 * 3600);
        // April 4, 2027, 03:00 daylight time is 16:00 UTC the day before.
        assert_eq!(sydney.offset(wall(2027, 4, 3, 15, 59)), 11 * 3600);
        assert_eq!(sydney.offset(wall(2027, 4, 3, 16, 0)), 10 * 3600);
        // China: no daylight time, one change table entry at most.
        let china = from_years(|_| YearRule { standard: 8 * 3600, daylight: 8 * 3600, changes: None });
        assert!(china.list.is_empty());
        assert_eq!(china.offset(wall(2027, 1, 1, 0, 0)), 8 * 3600);
    }

    #[cfg(windows)]
    #[test]
    fn windows_tells_zones_by_iana_and_windows_names() {
        use crate::system_libraries::Optional;
        if !Optional::Icu.present() {
            return;
        }
        let berlin = windows_zones::named("Europe/Berlin").unwrap();
        assert_eq!(berlin.offset(wall(2026, 7, 1, 12, 0)), 2 * 3600);
        assert_eq!(berlin.offset(wall(2026, 12, 1, 12, 0)), 3600);
        let shanghai = windows_zones::named("China Standard Time").unwrap();
        assert_eq!(shanghai.offset(wall(2026, 7, 1, 12, 0)), 8 * 3600);
        assert!(windows_zones::named("Not/A_Zone").is_none());
    }
}
