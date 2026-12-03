//! The United States' federal holidays, as the law sets them (5 U.S.C. 6103): each on its date, or on a weekday of its
//! month by rule, and where one falls on a Saturday it is observed the Friday before, on a Sunday the Monday after.
//! Juneteenth from 2021, when it was made one.

use crate::todo::Day;

/// A federal holiday: its name in Chinese and English, and a short one for a cell of the month, in each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Federal {
    pub name: (&'static str, &'static str),
    pub short: (&'static str, &'static str),
}

/// When a holiday is: on a date, or on the `nth` (from 1, or -1 for the last) `weekday` (0 Monday) of its month.
#[derive(Clone, Copy)]
enum On {
    Date(u32, u32),
    Weekday { month: u32, weekday: u32, nth: i32 },
}

const HOLIDAYS: [(On, Federal, i32); 11] = [
    (On::Date(1, 1), Federal { name: ("元旦", "New Year's Day"), short: ("元旦", "New Year") }, 0),
    (On::Weekday { month: 1, weekday: 0, nth: 3 }, Federal { name: ("马丁·路德·金纪念日", "Martin Luther King Jr. Day"), short: ("金恩日", "MLK Day") }, 1986),
    (On::Weekday { month: 2, weekday: 0, nth: 3 }, Federal { name: ("总统日", "Presidents' Day"), short: ("总统日", "Presidents") }, 0),
    (On::Weekday { month: 5, weekday: 0, nth: -1 }, Federal { name: ("阵亡将士纪念日", "Memorial Day"), short: ("国殇日", "Memorial") }, 0),
    (On::Date(6, 19), Federal { name: ("六月节", "Juneteenth"), short: ("六月节", "Juneteenth") }, 2021),
    (On::Date(7, 4), Federal { name: ("独立日", "Independence Day"), short: ("独立日", "July 4th") }, 0),
    (On::Weekday { month: 9, weekday: 0, nth: 1 }, Federal { name: ("劳工节", "Labor Day"), short: ("劳工节", "Labor Day") }, 0),
    (On::Weekday { month: 10, weekday: 0, nth: 2 }, Federal { name: ("哥伦布日", "Columbus Day"), short: ("哥伦布日", "Columbus") }, 0),
    (On::Date(11, 11), Federal { name: ("退伍军人节", "Veterans Day"), short: ("老兵节", "Veterans") }, 0),
    (On::Weekday { month: 11, weekday: 3, nth: 4 }, Federal { name: ("感恩节", "Thanksgiving Day"), short: ("感恩节", "Thanksgiving") }, 0),
    (On::Date(12, 25), Federal { name: ("圣诞节", "Christmas Day"), short: ("圣诞节", "Christmas") }, 0),
];

/// The day `on` is in `year`.
fn day_in(on: On, year: i32) -> Option<Day> {
    match on {
        On::Date(month, day) => Day::of(year, month, day),
        On::Weekday { month, weekday, nth } => {
            let first = Day::of(year, month, 1)?;
            let to_first = (weekday + 7 - first.weekday()) % 7;
            if nth > 0 {
                Day::of(year, month, 1 + to_first + 7 * (nth as u32 - 1))
            } else {
                let last = Day::of(year, month, Day::month_days(year, month))?;
                Some(last.plus(-(((last.weekday() + 7 - weekday) % 7) as i64)))
            }
        }
    }
}

/// The holiday `day` is, where it is one.
pub fn on(day: Day) -> Option<Federal> {
    HOLIDAYS.iter().find(|(on, _, since)| day.year >= *since && day_in(*on, day.year) == Some(day)).map(|(_, holiday, _)| *holiday)
}

/// The holiday whose day off `day` is in its place (it fell on a Saturday or a Sunday), where it is one. (New Year's
/// Day on a Saturday is observed the Friday before, in the year before.)
pub fn observed(day: Day) -> Option<Federal> {
    // (A Friday holds the Saturday's after it, a Monday the Sunday's before it.)
    match day.weekday() {
        4 => on(day.plus(1)),
        0 => on(day.plus(-1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> Day {
        Day::of(y, m, d).unwrap()
    }

    /// Each holiday on its day as OPM lists them for 2026 and 2027.
    #[test]
    fn falls_where_opm_lists_it() {
        let named = |d: Day| on(d).map(|holiday| holiday.name.1);
        for (d, name) in [
            (day(2026, 1, 1), "New Year's Day"),
            (day(2026, 1, 19), "Martin Luther King Jr. Day"),
            (day(2026, 2, 16), "Presidents' Day"),
            (day(2026, 5, 25), "Memorial Day"),
            (day(2026, 6, 19), "Juneteenth"),
            (day(2026, 7, 4), "Independence Day"),
            (day(2026, 9, 7), "Labor Day"),
            (day(2026, 10, 12), "Columbus Day"),
            (day(2026, 11, 11), "Veterans Day"),
            (day(2026, 11, 26), "Thanksgiving Day"),
            (day(2026, 12, 25), "Christmas Day"),
            (day(2027, 1, 18), "Martin Luther King Jr. Day"),
            (day(2027, 5, 31), "Memorial Day"),
            (day(2027, 11, 25), "Thanksgiving Day"),
        ] {
            assert_eq!(named(d), Some(name), "{d:?}");
        }
        assert_eq!(on(day(2026, 11, 27)), None);
        assert_eq!(on(day(2020, 6, 19)), None, "Juneteenth from 2021");
        // Independence Day 2026 is a Saturday: the Friday before is off. Christmas 2027 a Saturday, New Year's Day
        // 2028 too: the Fridays before (the last in 2027). Juneteenth 2027 a Saturday. 2028's July 4th a Tuesday: none.
        assert_eq!(observed(day(2026, 7, 3)).map(|holiday| holiday.name.1), Some("Independence Day"));
        assert_eq!(observed(day(2027, 12, 24)).map(|holiday| holiday.name.1), Some("Christmas Day"));
        assert_eq!(observed(day(2027, 12, 31)).map(|holiday| holiday.name.1), Some("New Year's Day"));
        assert_eq!(observed(day(2027, 6, 18)).map(|holiday| holiday.name.1), Some("Juneteenth"));
        assert_eq!(observed(day(2028, 7, 3)), None);
        // On a Sunday: the Monday after (Christmas 2022, New Year's Day 2023).
        assert_eq!(observed(day(2022, 12, 26)).map(|holiday| holiday.name.1), Some("Christmas Day"));
        assert_eq!(observed(day(2023, 1, 2)).map(|holiday| holiday.name.1), Some("New Year's Day"));
    }
}
