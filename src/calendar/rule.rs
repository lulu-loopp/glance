//! Recurrence rules (RRULE, RFC 5545 3.3.10 and 3.8.5.3): the times a rule makes, on the wall clock of its event's
//! zone. Every frequency and every BY part, as the RFC's table has each expand or limit the set for each frequency.
//!
//! The rule is told on the wall clock (a meeting every Monday at nine stays at nine across a change of summer time),
//! the caller turns each time into an instant in its zone, and tells whether one is past the rule's UNTIL.

use crate::todo::Day;

use super::values::{self, Moment, Wall, DAY};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Frequency {
    Secondly,
    Minutely,
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// What the caller makes of a time a rule made (see `Rule::times`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Judged {
    /// An occurrence.
    Keep,
    /// No occurrence and not counted: a wall time the zone's clock never showed (RFC 5545 3.3.10).
    Skip,
    /// Past the rule's UNTIL: no more.
    Stop,
}

/// The times a rule made, and whether it stopped short of what it would make, having looked at as many as it may.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Times {
    pub walls: Vec<Wall>,
    pub cut: bool,
}

/// A recurrence rule read.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Rule {
    pub frequency: Frequency,
    pub interval: i64,
    pub count: Option<u32>,
    pub until: Option<Moment>,
    pub seconds: Vec<u32>,
    pub minutes: Vec<u32>,
    pub hours: Vec<u32>,
    /// BYDAY: which in its month or year (0: every, 1 the first, -1 the last…), and the weekday (Monday 0).
    pub weekdays: Vec<(i32, u32)>,
    pub month_days: Vec<i32>,
    pub year_days: Vec<i32>,
    pub weeks: Vec<i32>,
    pub months: Vec<u32>,
    pub set_positions: Vec<i32>,
    /// The day weeks begin on (Monday 0), for WEEKLY and BYWEEKNO.
    pub week_start: u32,
    /// A part it holds that Glance does not tell times by (another calendar's scale, RFC 7529): the rule is not to be
    /// told as if it were not there.
    pub unknown: bool,
}

fn weekday(text: &str) -> Option<u32> {
    ["MO", "TU", "WE", "TH", "FR", "SA", "SU"].iter().position(|name| text.eq_ignore_ascii_case(name)).map(|n| n as u32)
}

impl Rule {
    /// An RRULE's value read. None where it is not a rule (no FREQ, a part out of its range).
    pub fn read(value: &str) -> Option<Rule> {
        let mut rule = Rule {
            frequency: Frequency::Daily,
            interval: 1,
            count: None,
            until: None,
            seconds: vec![],
            minutes: vec![],
            hours: vec![],
            weekdays: vec![],
            month_days: vec![],
            year_days: vec![],
            weeks: vec![],
            months: vec![],
            set_positions: vec![],
            week_start: 0,
            unknown: false,
        };
        let mut frequency = None;
        fn list<T: std::str::FromStr>(text: &str, ok: impl Fn(&T) -> bool) -> Option<Vec<T>> {
            text.split(',').map(|one| one.trim().parse::<T>().ok().filter(|n| ok(n))).collect()
        }
        for part in value.trim().split(';').filter(|part| !part.trim().is_empty()) {
            let (name, text) = part.split_once('=')?;
            match name.trim().to_ascii_uppercase().as_str() {
                "FREQ" => {
                    frequency = Some(match text.trim().to_ascii_uppercase().as_str() {
                        "SECONDLY" => Frequency::Secondly,
                        "MINUTELY" => Frequency::Minutely,
                        "HOURLY" => Frequency::Hourly,
                        "DAILY" => Frequency::Daily,
                        "WEEKLY" => Frequency::Weekly,
                        "MONTHLY" => Frequency::Monthly,
                        "YEARLY" => Frequency::Yearly,
                        _ => return None,
                    })
                }
                "INTERVAL" => rule.interval = text.trim().parse().ok().filter(|&n: &i64| n >= 1)?,
                "COUNT" => rule.count = Some(text.trim().parse().ok()?),
                "UNTIL" => {
                    let text = text.trim();
                    rule.until = Some(if text.len() == 8 {
                        Moment::Date(values::date(text)?)
                    } else {
                        let (wall, utc) = values::date_time(text)?;
                        if utc {
                            Moment::Utc(wall)
                        } else {
                            Moment::Floating(wall)
                        }
                    });
                }
                "BYSECOND" => rule.seconds = list(text, |&n: &u32| n <= 60)?,
                "BYMINUTE" => rule.minutes = list(text, |&n: &u32| n <= 59)?,
                "BYHOUR" => rule.hours = list(text, |&n: &u32| n <= 23)?,
                "BYDAY" => {
                    for one in text.split(',') {
                        let one = one.trim();
                        if one.len() < 2 {
                            return None;
                        }
                        let (which, day) = one.split_at(one.len() - 2);
                        let which: i32 = if which.is_empty() || which == "+" { 0 } else { which.parse().ok()? };
                        if which.abs() > 53 {
                            return None;
                        }
                        rule.weekdays.push((which, weekday(day)?));
                    }
                }
                "BYMONTHDAY" => rule.month_days = list(text, |&n: &i32| n != 0 && n.abs() <= 31)?,
                "BYYEARDAY" => rule.year_days = list(text, |&n: &i32| n != 0 && n.abs() <= 366)?,
                "BYWEEKNO" => rule.weeks = list(text, |&n: &i32| n != 0 && n.abs() <= 53)?,
                "BYMONTH" => rule.months = list(text, |&n: &u32| (1..=12).contains(&n))?,
                "BYSETPOS" => rule.set_positions = list(text, |&n: &i32| n != 0 && n.abs() <= 366)?,
                "WKST" => rule.week_start = weekday(text.trim())?,
                // RFC 7529's, where they say what RFC 5545 does without them: the Gregorian calendar, an invalid day
                // passed over.
                "RSCALE" if text.trim().eq_ignore_ascii_case("GREGORIAN") => {}
                "SKIP" if text.trim().eq_ignore_ascii_case("OMIT") => {}
                _ => rule.unknown = true,
            }
        }
        rule.frequency = frequency?;
        Some(rule)
    }

    /// The times the rule makes for an event begun at `start` (its wall clock, `date_only` an event of whole days), in
    /// order, from `start` itself (always the first, as RFC 5545 counts it) to `last` at most: as many as COUNT allows,
    /// each judged by the caller, who knows the event's zone (whether the zone's clock ever showed it, whether it is past
    /// a UNTIL in UTC). No more than `budget` times are looked at (a rule may make many that are not kept): where that is
    /// not enough, what was found so far, `cut`.
    pub fn times(&self, start: Wall, date_only: bool, last: Wall, judge: &dyn Fn(Wall) -> Judged, budget: usize) -> Times {
        let mut found = Times::default();
        if start > last {
            return found;
        }
        let limit = self.count.map_or(usize::MAX, |n| n as usize);
        if limit == 0 {
            return found;
        }
        found.walls.push(start);
        if found.walls.len() >= limit {
            return found;
        }
        let first_day = values::day_of(start);
        let start_time = values::seconds_of(start);
        let mut looked = 0usize;
        for k in 0.. {
            let Some((period_from, examined, candidates)) = self.period(k, start, first_day, start_time, date_only) else { break };
            if period_from > last {
                break;
            }
            looked += examined + candidates.len() + 1;
            if looked > budget {
                found.cut = true;
                break;
            }
            for wall in candidates {
                if wall <= start {
                    continue;
                }
                if wall > last {
                    return found;
                }
                match judge(wall) {
                    Judged::Stop => return found,
                    Judged::Skip => continue,
                    Judged::Keep => {}
                }
                found.walls.push(wall);
                if found.walls.len() >= limit {
                    return found;
                }
            }
        }
        found
    }

    /// The first time from `start` on the rule itself makes of an event begun at `start` (that, where it does): none where
    /// it makes none in all the calendar's years. (Of a rule that comes by days or longer.)
    pub fn first(&self, start: Wall, date_only: bool) -> Option<Wall> {
        let (first_day, start_time) = (values::day_of(start), values::seconds_of(start));
        (0..).map_while(|k| self.period(k, start, first_day, start_time, date_only)).find_map(|(_, _, times)| times.into_iter().find(|wall| *wall >= start))
    }

    /// Whether the rule itself makes the time `start` of an event begun then (which has it as its first all the same).
    pub fn makes(&self, start: Wall, date_only: bool) -> bool {
        self.period(0, start, values::day_of(start), values::seconds_of(start), date_only).is_some_and(|(_, _, times)| times.contains(&start))
    }

    /// The `k`th period's (counted in INTERVALs from the one `start` is in) beginning, how many of its days were looked
    /// at, and the times of it the rule keeps, in order, BYSETPOS applied. None where no later period can be (beyond the
    /// calendar's days).
    fn period(&self, k: i64, start: Wall, first_day: Day, start_time: i64, date_only: bool) -> Option<(Wall, usize, Vec<Wall>)> {
        use Frequency::*;
        let step = k * self.interval;
        // The period's days, and its time of the day where it is shorter than a day.
        let (from, days, within): (Wall, Vec<Day>, Option<Wall>) = match self.frequency {
            Yearly => {
                let year = first_day.year as i64 + step;
                if year > 9999 {
                    return None;
                }
                let year = year as i32;
                (values::wall(Day::of(year, 1, 1)?, 0), self.year_days_of(year), None)
            }
            Monthly => {
                let index = first_day.year as i64 * 12 + (first_day.month as i64 - 1) + step;
                let (year, month) = (index.div_euclid(12), index.rem_euclid(12) as u32 + 1);
                if year > 9999 {
                    return None;
                }
                let year = year as i32;
                let days = (1..=Day::month_days(year, month)).filter_map(|d| Day::of(year, month, d)).collect();
                (values::wall(Day::of(year, month, 1)?, 0), days, None)
            }
            Weekly => {
                let back = (first_day.weekday() + 7 - self.week_start) % 7;
                let begins = first_day.plus(-(back as i64) + step * 7);
                if begins.year > 9999 {
                    return None;
                }
                ((values::wall(begins, 0)), (0..7).map(|n| begins.plus(n)).collect(), None)
            }
            Daily => {
                let day = first_day.plus(step);
                if day.year > 9999 {
                    return None;
                }
                (values::wall(day, 0), vec![day], None)
            }
            Hourly | Minutely | Secondly => {
                let unit = match self.frequency {
                    Hourly => 3600,
                    Minutely => 60,
                    _ => 1,
                };
                let at = start - start.rem_euclid(unit) + step * unit;
                (at, vec![values::day_of(at)], Some(at))
            }
        };
        let examined = days.len();
        let days: Vec<Day> = days.into_iter().filter(|&day| self.keeps_day(day, first_day)).collect();
        let mut times: Vec<Wall> = Vec::new();
        for day in days {
            if date_only {
                times.push(values::wall(day, 0));
                continue;
            }
            for seconds in self.times_of_day(within, start_time) {
                times.push(values::wall(day, seconds));
            }
        }
        times.sort_unstable();
        times.dedup();
        if !self.set_positions.is_empty() {
            let n = times.len() as i32;
            let mut kept: Vec<Wall> = self
                .set_positions
                .iter()
                .filter_map(|&p| {
                    let at = if p > 0 { p - 1 } else { n + p };
                    (0..n).contains(&at).then(|| times[at as usize])
                })
                .collect();
            kept.sort_unstable();
            kept.dedup();
            times = kept;
        }
        Some((from, examined, times))
    }

    /// A YEARLY period's days before they are kept or not: those of the weeks BYWEEKNO names (which may begin in the
    /// year before, or end in the next), else those of the months BYMONTH names, else the year's.
    fn year_days_of(&self, year: i32) -> Vec<Day> {
        if !self.weeks.is_empty() {
            let first = self.week_one(year);
            let weeks = (self.week_one(year + 1).number() - first.number()) / 7;
            let mut days = Vec::new();
            for &week in &self.weeks {
                let n = if week > 0 { week as i64 - 1 } else { weeks + week as i64 };
                if (0..weeks).contains(&n) {
                    days.extend((0..7).map(|d| first.plus(n * 7 + d)));
                }
            }
            days.sort_unstable();
            days.dedup();
            return days;
        }
        let months: Vec<u32> = if self.months.is_empty() { (1..=12).collect() } else { self.months.clone() };
        let mut days: Vec<Day> = months.iter().flat_map(|&m| (1..=Day::month_days(year, m)).filter_map(move |d| Day::of(year, m, d))).collect();
        days.sort_unstable();
        days
    }

    /// The first day of `year`'s week 1: the first week (begun on WKST) with at least four of its days in the year.
    fn week_one(&self, year: i32) -> Day {
        let january = Day { year, month: 1, day: 1 };
        let back = (january.weekday() + 7 - self.week_start) % 7;
        let begins = january.plus(-(back as i64));
        if 7 - back >= 4 {
            begins
        } else {
            begins.plus(7)
        }
    }

    /// Whether the rule keeps `day` of a period (its BY parts on days, as each limits or expands for the frequency,
    /// with none of them, the day of the month, week or year the event began on).
    fn keeps_day(&self, day: Day, first: Day) -> bool {
        use Frequency::*;
        if !self.months.is_empty() && !self.months.contains(&day.month) {
            return false;
        }
        let year_length = if Day::month_days(day.year, 2) == 29 { 366 } else { 365 };
        let of_year = (day.number() - Day { year: day.year, month: 1, day: 1 }.number() + 1) as i32;
        let month_length = Day::month_days(day.year, day.month) as i32;
        let in_list = |list: &[i32], n: i32, length: i32| list.iter().any(|&w| if w > 0 { w == n } else { length + w + 1 == n });
        let year_days_apply = matches!(self.frequency, Yearly | Daily | Hourly | Minutely | Secondly);
        if year_days_apply && !self.year_days.is_empty() && !in_list(&self.year_days, of_year, year_length) {
            return false;
        }
        let month_days_apply = self.frequency != Weekly;
        if month_days_apply && !self.month_days.is_empty() && !in_list(&self.month_days, day.day as i32, month_length) {
            return false;
        }
        if !self.weekdays.is_empty() {
            let weekday = day.weekday();
            // Which of its weekday it is in its month (Monthly, Yearly with BYMONTH) or year (Yearly), counted from
            // either end, elsewhere (or with BYWEEKNO) its weekday alone counts.
            let scope = match self.frequency {
                Monthly => Some((day.day as i32, month_length)),
                Yearly if self.weeks.is_empty() && !self.months.is_empty() => Some((day.day as i32, month_length)),
                Yearly if self.weeks.is_empty() => Some((of_year, year_length)),
                _ => None,
            };
            let kept = self.weekdays.iter().any(|&(which, w)| {
                w == weekday
                    && match (which, scope) {
                        (0, _) | (_, None) => true,
                        (n, Some((at, _))) if n > 0 => (at - 1) / 7 + 1 == n,
                        (n, Some((at, length))) => (length - at) / 7 + 1 == -n,
                    }
            });
            if !kept {
                return false;
            }
        }
        // With no BY part to say which days, the day the event began on, in its month, week or year.
        let any_day_part = !self.weekdays.is_empty() || !self.month_days.is_empty() || (year_days_apply && !self.year_days.is_empty());
        match self.frequency {
            Yearly if !any_day_part && !self.weeks.is_empty() => day.weekday() == first.weekday(),
            Yearly if !any_day_part && !self.months.is_empty() => day.day == first.day,
            Yearly if !any_day_part => day.month == first.month && day.day == first.day,
            Monthly if !any_day_part => day.day == first.day,
            Weekly if self.weekdays.is_empty() => day.weekday() == first.weekday(),
            _ => true,
        }
    }

    /// The times of a kept day (seconds from its beginning): BYHOUR, BYMINUTE, BYSECOND, each expanding where the
    /// frequency is longer than it, limiting the period's own where not, the event's own where a part is not given.
    /// `within`: the period's own time, where it is shorter than a day.
    fn times_of_day(&self, within: Option<Wall>, start_time: i64) -> Vec<i64> {
        use Frequency::*;
        let own = within.map(values::seconds_of);
        let part = |list: &[u32], of_own: Option<i64>, of_start: i64| -> Vec<i64> {
            match of_own {
                Some(value) if list.is_empty() || list.contains(&(value as u32)) => vec![value],
                Some(_) => vec![],
                None if list.is_empty() => vec![of_start],
                None => list.iter().map(|&n| n as i64).collect(),
            }
        };
        let hour_own = (self.frequency <= Hourly).then(|| own.map(|s| s / 3600)).flatten();
        let minute_own = (self.frequency <= Minutely).then(|| own.map(|s| s / 60 % 60)).flatten();
        let second_own = (self.frequency <= Secondly).then(|| own.map(|s| s % 60)).flatten();
        let hours = part(&self.hours, hour_own, start_time / 3600);
        let minutes = part(&self.minutes, minute_own, start_time / 60 % 60);
        let seconds = part(&self.seconds, second_own, start_time % 60);
        let mut times = Vec::new();
        for &h in &hours {
            for &m in &minutes {
                for &s in &seconds {
                    times.push(h * 3600 + m * 60 + s.min(59));
                }
            }
        }
        times.retain(|&t| t < DAY);
        times
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rule that makes no time at all ends in being asked of it: whether it makes its first by its first period alone,
    /// its first of all with the calendar's years.
    #[test]
    fn a_rule_that_makes_nothing_ends() {
        let start = at(2026, 12, 7, 9, 0);
        for rule in ["FREQ=WEEKLY;BYDAY=MO;BYSETPOS=2", "FREQ=DAILY;BYMONTH=2;BYMONTHDAY=30"] {
            let rule = Rule::read(rule).unwrap();
            assert!(!rule.makes(start, false));
            assert_eq!(rule.first(start, false), None);
        }
        let weekly = Rule::read("FREQ=WEEKLY;BYDAY=MO,WE").unwrap();
        assert!(weekly.makes(start, false) && !weekly.makes(at(2026, 12, 8, 9, 0), false));
    }

    fn at(y: i32, m: u32, d: u32, h: i64, min: i64) -> Wall {
        values::wall(Day::of(y, m, d).unwrap(), h * 3600 + min * 60)
    }

    fn days(rule: &str, start: Wall, last: Wall) -> Vec<String> {
        Rule::read(rule)
            .unwrap()
            .times(start, false, last, &|_| Judged::Keep, usize::MAX)
            .walls
            .into_iter()
            .map(|w| {
                let d = values::day_of(w);
                let s = values::seconds_of(w);
                format!("{:04}-{:02}-{:02} {:02}:{:02}", d.year, d.month, d.day, s / 3600, s / 60 % 60)
            })
            .collect()
    }

    // The examples below are RFC 5545 3.8.5.3's own, told in its words.

    #[test]
    fn daily_for_ten_occurrences() {
        let found = days("FREQ=DAILY;COUNT=10", at(1997, 9, 2, 9, 0), at(2100, 1, 1, 0, 0));
        assert_eq!(found.len(), 10);
        assert_eq!(found[9], "1997-09-11 09:00");
    }

    #[test]
    fn every_other_week_on_tuesday_and_thursday_till_december() {
        let found = days("FREQ=WEEKLY;INTERVAL=2;UNTIL=19971224T000000Z;WKST=SU;BYDAY=TU,TH", at(1997, 9, 2, 9, 0), at(1998, 1, 1, 0, 0));
        // The caller tells the UNTIL (here on the wall clock): December 23 the last, 25 past it.
        assert_eq!(found[..4], ["1997-09-02 09:00", "1997-09-04 09:00", "1997-09-16 09:00", "1997-09-18 09:00"]);
        let rule = Rule::read("FREQ=WEEKLY;INTERVAL=2;UNTIL=19971224T000000Z;WKST=SU;BYDAY=TU,TH").unwrap();
        let until = at(1997, 12, 24, 0, 0);
        let kept = rule.times(at(1997, 9, 2, 9, 0), false, at(1998, 1, 1, 0, 0), &|w| if w > until { Judged::Stop } else { Judged::Keep }, usize::MAX);
        assert_eq!(kept.walls.len(), 17);
    }

    #[test]
    fn monthly_on_the_first_friday_and_the_last_sunday() {
        let found = days("FREQ=MONTHLY;COUNT=10;BYDAY=1FR", at(1997, 9, 5, 9, 0), at(2100, 1, 1, 0, 0));
        assert_eq!(found[..3], ["1997-09-05 09:00", "1997-10-03 09:00", "1997-11-07 09:00"]);
        let found = days("FREQ=MONTHLY;INTERVAL=2;COUNT=10;BYDAY=1SU,-1SU", at(1997, 9, 7, 9, 0), at(2100, 1, 1, 0, 0));
        assert_eq!(found[..4], ["1997-09-07 09:00", "1997-09-28 09:00", "1997-11-02 09:00", "1997-11-30 09:00"]);
    }

    #[test]
    fn monthly_on_the_second_to_last_monday_and_the_third_to_last_day() {
        let found = days("FREQ=MONTHLY;COUNT=6;BYDAY=-2MO", at(1997, 9, 22, 9, 0), at(2100, 1, 1, 0, 0));
        assert_eq!(found[..3], ["1997-09-22 09:00", "1997-10-20 09:00", "1997-11-17 09:00"]);
        let found = days("FREQ=MONTHLY;BYMONTHDAY=-3", at(1997, 9, 28, 9, 0), at(1998, 2, 28, 0, 0));
        assert_eq!(found[..4], ["1997-09-28 09:00", "1997-10-29 09:00", "1997-11-28 09:00", "1997-12-29 09:00"]);
    }

    #[test]
    fn a_thirty_first_is_kept_only_where_a_month_has_one() {
        let found = days("FREQ=MONTHLY;COUNT=5", at(2027, 1, 31, 9, 0), at(2100, 1, 1, 0, 0));
        assert_eq!(found, ["2027-01-31 09:00", "2027-03-31 09:00", "2027-05-31 09:00", "2027-07-31 09:00", "2027-08-31 09:00"]);
    }

    #[test]
    fn yearly_in_june_and_july_and_on_the_twentieth_monday() {
        let found = days("FREQ=YEARLY;COUNT=10;BYMONTH=6,7", at(1997, 6, 10, 9, 0), at(2100, 1, 1, 0, 0));
        assert_eq!(found[..4], ["1997-06-10 09:00", "1997-07-10 09:00", "1998-06-10 09:00", "1998-07-10 09:00"]);
        let found = days("FREQ=YEARLY;BYDAY=20MO", at(1997, 5, 19, 9, 0), at(1999, 12, 31, 0, 0));
        assert_eq!(found, ["1997-05-19 09:00", "1998-05-18 09:00", "1999-05-17 09:00"]);
    }

    #[test]
    fn yearly_on_the_monday_of_week_twenty_and_thursdays_in_march() {
        let found = days("FREQ=YEARLY;BYWEEKNO=20;BYDAY=MO", at(1997, 5, 12, 9, 0), at(1999, 12, 31, 0, 0));
        assert_eq!(found, ["1997-05-12 09:00", "1998-05-11 09:00", "1999-05-17 09:00"]);
        let found = days("FREQ=YEARLY;BYMONTH=3;BYDAY=TH", at(1997, 3, 13, 9, 0), at(1997, 12, 31, 0, 0));
        assert_eq!(found, ["1997-03-13 09:00", "1997-03-20 09:00", "1997-03-27 09:00"]);
    }

    #[test]
    fn friday_the_thirteenth_and_the_us_election_day() {
        let found = days("FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13", at(1997, 9, 2, 9, 0), at(1999, 1, 1, 0, 0));
        // DTSTART is not a Friday the 13th: counted first all the same, as the RFC's example says it is.
        assert_eq!(found, ["1997-09-02 09:00", "1998-02-13 09:00", "1998-03-13 09:00", "1998-11-13 09:00"]);
        let found = days("FREQ=YEARLY;INTERVAL=4;BYMONTH=11;BYDAY=TU;BYMONTHDAY=2,3,4,5,6,7,8", at(1996, 11, 5, 9, 0), at(2005, 1, 1, 0, 0));
        assert_eq!(found, ["1996-11-05 09:00", "2000-11-07 09:00", "2004-11-02 09:00"]);
    }

    #[test]
    fn the_last_work_day_of_the_month_by_setpos() {
        let found = days("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1", at(1997, 9, 30, 9, 0), at(1998, 1, 1, 0, 0));
        assert_eq!(found, ["1997-09-30 09:00", "1997-10-31 09:00", "1997-11-28 09:00", "1997-12-31 09:00"]);
    }

    #[test]
    fn hourly_and_by_minute_on_a_day() {
        let found = days("FREQ=HOURLY;INTERVAL=3;UNTIL=19970902T170000Z", at(1997, 9, 2, 9, 0), at(1997, 9, 2, 17, 0));
        assert_eq!(found, ["1997-09-02 09:00", "1997-09-02 12:00", "1997-09-02 15:00"]);
        let found = days("FREQ=DAILY;BYHOUR=9,10,11,12,13,14,15,16;BYMINUTE=0,20,40", at(1997, 9, 2, 9, 0), at(1997, 9, 2, 23, 0));
        assert_eq!(found.len(), 24);
        let found = days("FREQ=MINUTELY;INTERVAL=20;BYHOUR=9,10,11,12,13,14,15,16", at(1997, 9, 2, 9, 0), at(1997, 9, 2, 23, 0));
        assert_eq!(found.len(), 24);
        assert_eq!(found[23], "1997-09-02 16:40");
    }

    #[test]
    fn wkst_changes_which_days_a_week_holds() {
        let mo = days("FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=MO", at(1997, 8, 5, 9, 0), at(2100, 1, 1, 0, 0));
        assert_eq!(mo, ["1997-08-05 09:00", "1997-08-10 09:00", "1997-08-19 09:00", "1997-08-24 09:00"]);
        let su = days("FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU", at(1997, 8, 5, 9, 0), at(2100, 1, 1, 0, 0));
        assert_eq!(su, ["1997-08-05 09:00", "1997-08-17 09:00", "1997-08-19 09:00", "1997-08-31 09:00"]);
    }

    #[test]
    fn a_time_skipped_is_not_counted() {
        // Daily at 02:30, five times, the third never shown by the clock (judged so): five kept all the same.
        let rule = Rule::read("FREQ=DAILY;COUNT=5").unwrap();
        let gap = at(2026, 3, 8, 2, 30);
        let kept = rule.times(at(2026, 3, 6, 2, 30), false, at(2027, 1, 1, 0, 0), &|w| if w == gap { Judged::Skip } else { Judged::Keep }, usize::MAX);
        assert_eq!(kept.walls.len(), 5);
        assert!(!kept.walls.contains(&gap));
        assert_eq!(*kept.walls.last().unwrap(), at(2026, 3, 11, 2, 30));
    }

    #[test]
    fn a_rule_that_keeps_little_stops_at_its_budget() {
        // February 30 never comes: a yearly rule for it looks through the years till its budget, then says so.
        let rule = Rule::read("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30").unwrap();
        let kept = rule.times(at(2026, 1, 1, 9, 0), false, at(9999, 1, 1, 0, 0), &|_| Judged::Keep, 10_000);
        assert_eq!(kept.walls, vec![at(2026, 1, 1, 9, 0)]);
        assert!(kept.cut);
    }

    #[test]
    fn a_rule_that_is_not_one_is_not_read() {
        assert_eq!(Rule::read("INTERVAL=2"), None);
        assert_eq!(Rule::read("FREQ=FORTNIGHTLY"), None);
        assert_eq!(Rule::read("FREQ=WEEKLY;BYDAY=XX"), None);
        assert_eq!(Rule::read("FREQ=MONTHLY;BYMONTHDAY=0"), None);
    }
}
