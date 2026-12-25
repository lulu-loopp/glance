//! How an event repeats, as it is set in Glance: every so many days, weeks (on which weekdays), months (on its date, the
//! last day, or which of its weekday it is) or years, for ever, up to a day or so many times. Read from an event's rule
//! (RRULE) where that says no more than this (else it is a rule of another app's, shown and kept as it is), and written
//! as one.
//!
//! The days it makes are told by `rule`, as every event's are: nothing here reckons them again.

use super::events::Zones;
use super::rule::{Frequency, Judged, Rule};
use super::values::{self, Moment, DAY};
use super::zone;
use crate::todo::Day;
use crate::ui::text::Lang;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Unit {
    Day,
    Week,
    Month,
    Year,
}

/// Which day of a month an event that repeats by months comes on, by the day it begins on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InMonth {
    /// The same date. A month without it: see `Repeat::clamped`.
    Date,
    /// The month's last day.
    End,
    /// The same weekday, as many of it into the month (the fourth Wednesday).
    Nth,
    /// The last of that weekday in the month.
    Last,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ends {
    Never,
    /// The last day it may come on.
    Until(Day),
    /// How many times it comes, its first among them.
    Count(u32),
}

/// The most units between two times of it, and the most times it comes, that may be set.
pub const EVERY_MOST: u32 = 99;
pub const COUNT_MOST: u32 = 999;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Repeat {
    pub unit: Unit,
    pub every: u32,
    /// The weekdays it comes on, by weeks (Monday first), and the day its weeks begin on (Monday 0: which days are of
    /// one week matters where weeks are passed over).
    pub weekdays: [bool; 7],
    pub week_start: u32,
    pub in_month: InMonth,
    pub ends: Ends,
    /// Whether a month (or a year) without its date has it on its last day, as Outlook does, not none at all, as
    /// iCalendar and Google do.
    pub clamped: bool,
}

const WEEKDAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];

/// Which of its weekday `day` is in its month (1 the first).
fn nth(day: Day) -> u32 {
    (day.day - 1) / 7 + 1
}

fn length(day: Day) -> u32 {
    Day::month_days(day.year, day.month)
}

impl Repeat {
    /// Every one `unit` from `start` on, for ever: by weeks on its weekday, by months on its date.
    pub fn every(unit: Unit, start: Day, clamped: bool) -> Repeat {
        let mut weekdays = [false; 7];
        weekdays[start.weekday() as usize] = true;
        Repeat { unit, every: 1, weekdays, week_start: 0, in_month: InMonth::Date, ends: Ends::Never, clamped }
    }

    /// The rule `value` (an RRULE's) of an event begun at `start` (as its DTSTART is written) in a calendar defining
    /// `zones`: none where it says more than can be set here.
    pub fn read(value: &str, start: &Moment, zones: &Zones) -> Option<Repeat> {
        let rule = Rule::read(value)?;
        let day = values::day_of(start.wall());
        let plain = !rule.unknown && rule.seconds.is_empty() && rule.minutes.is_empty() && rule.hours.is_empty() && rule.year_days.is_empty() && rule.weeks.is_empty();
        if !plain {
            return None;
        }
        let unit = match rule.frequency {
            Frequency::Daily => Unit::Day,
            Frequency::Weekly => Unit::Week,
            Frequency::Monthly => Unit::Month,
            Frequency::Yearly => Unit::Year,
            _ => return None,
        };
        let ends = match (rule.count, &rule.until) {
            (Some(_), Some(_)) => return None,
            (Some(count), None) => Ends::Count(count),
            (None, Some(until)) => Ends::Until(last_day(until, start, zones)?),
            (None, None) => Ends::Never,
        };
        let mut repeat = Repeat { every: u32::try_from(rule.interval).ok()?, week_start: rule.week_start, ends, ..Repeat::every(unit, day, false) };
        // (No part that says which days, or one that says what no part would.)
        let no_days = rule.weekdays.is_empty() && rule.month_days.is_empty() && rule.set_positions.is_empty();
        let on_date = rule.weekdays.is_empty() && rule.set_positions.is_empty() && rule.month_days == [day.day as i32];
        // (On its date, or a shorter month's last day: see `parts`.)
        let on_clamped = rule.weekdays.is_empty() && rule.set_positions == [-1] && day.day > 28 && rule.month_days == (28..=day.day as i32).collect::<Vec<_>>();
        match unit {
            Unit::Day => (no_days && rule.months.is_empty()).then_some(repeat),
            Unit::Week => {
                let weekly = rule.month_days.is_empty() && rule.set_positions.is_empty() && rule.months.is_empty() && rule.weekdays.iter().all(|(which, _)| *which == 0);
                if !weekly {
                    return None;
                }
                if !rule.weekdays.is_empty() {
                    repeat.weekdays = [false; 7];
                    for (_, weekday) in &rule.weekdays {
                        repeat.weekdays[*weekday as usize] = true;
                    }
                }
                // (Begun on a day its rule does not come on: that day is one of its times all the same, which cannot be
                // said here.)
                repeat.weekdays[day.weekday() as usize].then_some(repeat)
            }
            Unit::Month => {
                if !rule.months.is_empty() {
                    return None;
                }
                repeat.clamped = on_clamped;
                repeat.in_month = if no_days || on_date || on_clamped {
                    InMonth::Date
                } else if day.day == length(day) && rule.weekdays.is_empty() && ((rule.month_days == [-1] && rule.set_positions.is_empty()) || (rule.month_days == [28, 29, 30, 31] && rule.set_positions == [-1])) {
                    // (Outlook's 31st, begun in a shorter month, too.)
                    InMonth::End
                } else {
                    // Which of its weekday: said with the weekday, or as the place among all of it in the month.
                    let which = match (rule.weekdays.as_slice(), rule.set_positions.as_slice()) {
                        ([(which, weekday)], []) if *weekday == day.weekday() && *which != 0 => *which,
                        ([(0, weekday)], [which]) if *weekday == day.weekday() => *which,
                        _ => return None,
                    };
                    match which {
                        -1 if rule.month_days.is_empty() && day.day + 7 > length(day) => InMonth::Last,
                        which if rule.month_days.is_empty() && which == nth(day) as i32 => InMonth::Nth,
                        _ => return None,
                    }
                };
                Some(repeat)
            }
            Unit::Year => {
                repeat.clamped = on_clamped;
                let its_month = rule.months.is_empty() || rule.months == [day.month];
                // (A date alone, with no month, would be that date of every month.)
                ((no_days && its_month) || ((on_date || on_clamped) && rule.months == [day.month])).then_some(repeat)
            }
        }
    }

    /// Its rule's parts but the one that ends it, of an event begun on `start`.
    fn parts(&self, start: Day) -> Vec<String> {
        let unit = match self.unit {
            Unit::Day => "DAILY",
            Unit::Week => "WEEKLY",
            Unit::Month => "MONTHLY",
            Unit::Year => "YEARLY",
        };
        let mut parts = vec![format!("FREQ={unit}")];
        if self.every > 1 {
            parts.push(format!("INTERVAL={}", self.every));
        }
        // (A shorter month's last day in the place of a date it has not: the last there is of the days up to it.)
        let clamped = self.clamped && start.day > 28;
        let up_to = || (28..=start.day).map(|day| day.to_string()).collect::<Vec<_>>().join(",");
        match self.unit {
            Unit::Day => {}
            Unit::Week => {
                if self.week_start != 0 {
                    parts.push(format!("WKST={}", WEEKDAYS[self.week_start as usize]));
                }
                let days: Vec<&str> = WEEKDAYS.iter().zip(self.weekdays).filter(|(_, on)| *on).map(|(name, _)| *name).collect();
                parts.push(format!("BYDAY={}", days.join(",")));
            }
            Unit::Month => match self.in_month {
                InMonth::Date if clamped => parts.push(format!("BYMONTHDAY={};BYSETPOS=-1", up_to())),
                InMonth::Date => parts.push(format!("BYMONTHDAY={}", start.day)),
                InMonth::End => parts.push("BYMONTHDAY=-1".into()),
                InMonth::Nth => parts.push(format!("BYDAY={}{}", nth(start), WEEKDAYS[start.weekday() as usize])),
                InMonth::Last => parts.push(format!("BYDAY=-1{}", WEEKDAYS[start.weekday() as usize])),
            },
            Unit::Year if clamped && start.month == 2 => parts.push(format!("BYMONTH=2;BYMONTHDAY={};BYSETPOS=-1", up_to())),
            Unit::Year => {}
        }
        parts
    }

    /// Its rule (an RRULE's value), of an event begun at `start` (as its DTSTART is written) in a calendar defining
    /// `zones`.
    pub fn written(&self, start: &Moment, zones: &Zones) -> String {
        let mut parts = self.parts(values::day_of(start.wall()));
        match self.ends {
            Ends::Never => {}
            Ends::Count(count) => parts.push(format!("COUNT={count}")),
            Ends::Until(day) => parts.push(until(day, start, zones)),
        }
        parts.join(";")
    }

    /// The days it comes on of an event begun on `start` (which it comes on), up to `to`.
    pub fn days(&self, start: Day, to: Day) -> Vec<Day> {
        let mut parts = self.parts(start);
        if let Ends::Count(count) = self.ends {
            parts.push(format!("COUNT={count}"));
        }
        let rule = Rule::read(&parts.join(";")).expect("a rule written here");
        let last = match self.ends {
            Ends::Until(day) => day.min(to),
            _ => to,
        };
        rule.times(values::wall(start, 0), true, values::wall(last, 0), &|_| Judged::Keep, usize::MAX).walls.into_iter().map(values::day_of).collect()
    }

    /// The day it comes on for the `n`th time (from none) of an event begun on `start` (none: it ended before).
    pub fn day_at(&self, start: Day, n: usize) -> Option<Day> {
        if matches!(self.ends, Ends::Count(count) if n >= count as usize) {
            return None;
        }
        let rule = Rule::read(&format!("{};COUNT={}", self.parts(start).join(";"), n + 1)).expect("a rule written here");
        let last = Day { year: 9999, month: 12, day: 31 };
        let days = rule.times(values::wall(start, 0), true, values::wall(last, 0), &|_| Judged::Keep, usize::MAX).walls;
        days.get(n).map(|wall| values::day_of(*wall)).filter(|day| !matches!(self.ends, Ends::Until(last) if *day > last))
    }

    /// Whether it says the same as `other` does of an event begun on `start`: what is kept of the units it does not
    /// come by aside.
    pub fn same(&self, other: &Repeat, start: Day) -> bool {
        self.ends == other.ends && self.parts(start) == other.parts(start)
    }

    /// The days it comes on, all of them, where it ends.
    pub fn all_days(&self, start: Day) -> Option<Vec<Day>> {
        (self.ends != Ends::Never).then(|| self.days(start, Day { year: 9999, month: 12, day: 31 }))
    }

    /// The first day it comes on from `day` on: by weeks, the first of its weekdays, else that day.
    pub fn first_from(&self, day: Day) -> Day {
        if self.unit != Unit::Week {
            return day;
        }
        (0..7).map(|n| day.plus(n)).find(|day| self.weekdays[day.weekday() as usize]).unwrap_or(day)
    }

    /// Whether an event `long` days long would not be over as it comes again.
    pub fn overlaps(&self, long: i64) -> bool {
        let every = i64::from(self.every);
        let least = match self.unit {
            Unit::Day => every,
            Unit::Week => {
                let on: Vec<i64> = (0..7).filter(|&n| self.weekdays[((n + self.week_start) % 7) as usize]).map(i64::from).collect();
                (0..on.len()).map(|n| on.get(n + 1).copied().unwrap_or_else(|| on[0] + 7 * every) - on[n]).min().unwrap_or(7 * every)
            }
            Unit::Month => 28 * every,
            Unit::Year => 365 * every,
        };
        least < long
    }

    /// The fewest units there may be between two times of an event `long` days long.
    pub fn least(unit: Unit, long: i64) -> u32 {
        let days = match unit {
            Unit::Day => 1,
            Unit::Week => 7,
            Unit::Month => 28,
            Unit::Year => 365,
        };
        ((long + days - 1) / days).clamp(1, i64::from(EVERY_MOST)) as u32
    }

    /// The day an event that comes on `day` by months or years comes on in the month `at` (months counted from year 0):
    /// none where that month has no such day (its last, where it is `clamped`).
    pub fn in_month_of(&self, day: Day, at: i32) -> Option<Day> {
        let (year, month) = (at.div_euclid(12), at.rem_euclid(12) as u32 + 1);
        let last = Day::month_days(year, month);
        let on = |n: u32| Day { year, month, day: n };
        let by_month = self.unit == Unit::Month;
        match self.in_month {
            InMonth::End if by_month => Some(on(last)),
            InMonth::Last if by_month => Some(on(last - (on(last).weekday() + 7 - day.weekday()) % 7)),
            InMonth::Nth if by_month => {
                let nth = 1 + (day.weekday() + 7 - on(1).weekday()) % 7 + 7 * (nth(day) - 1);
                (nth <= last).then(|| on(nth))
            }
            _ if day.day <= last => Some(on(day.day)),
            _ => self.clamped.then(|| on(last)),
        }
    }

    /// The day an event begins on that comes on `day` by months or years, `months` months on: the first it comes on from
    /// that month (one without such a day passed over).
    pub fn begun(&self, day: Day, months: i32) -> Day {
        let step = if self.unit == Unit::Year { 12 } else { 1 } * self.every as i32;
        let here = month_at(day);
        (0..).map(|n| here - months + n * step).take_while(|at| *at < here).find_map(|at| self.in_month_of(day, at)).unwrap_or(day)
    }

    /// The ways an event begun on `start` may come in a month: its date, the last day (begun on it), which of its
    /// weekday (there is a fifth only in some months: not that), the last of it.
    pub fn in_months(start: Day) -> Vec<InMonth> {
        let length = length(start);
        let mut ways = vec![InMonth::Date];
        if start.day == length {
            ways.push(InMonth::End);
        }
        if start.day <= 28 {
            ways.push(InMonth::Nth);
        }
        if start.day + 7 > length {
            ways.push(InMonth::Last);
        }
        ways
    }

    /// How it repeats, said, of an event begun on `start`: "每周三、五", "Every 2 weeks on Wed, Fri".
    pub fn said(&self, start: Day, lang: Lang) -> String {
        let n = self.every;
        let zh = lang == Lang::Zh;
        let units = |one: &str, many: &str| if n == 1 { one.to_string() } else { format!("Every {n} {many}") };
        match self.unit {
            Unit::Day if zh => if n == 1 { "每天".into() } else { format!("每 {n} 天") },
            Unit::Day => units("Every day", "days"),
            Unit::Week => {
                let on: Vec<usize> = (0..7).filter(|&n| self.weekdays[n]).collect();
                if on.len() == 7 && n == 1 {
                    return lang.pick("每天", "Every day").into();
                }
                let workdays = on == [0, 1, 2, 3, 4];
                if zh {
                    let days = match on.len() {
                        7 => "每一天".to_string(),
                        _ if workdays => "周一至周五".to_string(),
                        _ => format!("周{}", on.iter().map(|&n| WEEKDAYS_ZH[n]).collect::<Vec<_>>().join("、")),
                    };
                    if n == 1 { format!("每{days}") } else { format!("每 {n} 周的{days}") }
                } else {
                    let days = match on.as_slice() {
                        _ if on.len() == 7 => "every day".to_string(),
                        _ if workdays => "Mon to Fri".to_string(),
                        [one] => WEEKDAYS_WHOLE[*one].to_string(),
                        many => many.iter().map(|&n| &WEEKDAYS_WHOLE[n][..3]).collect::<Vec<_>>().join(", "),
                    };
                    format!("{} on {days}", units("Every week", "weeks"))
                }
            }
            Unit::Month => {
                let way = in_month_said(self.in_month, start, lang);
                if zh {
                    // (A date's number with a space before it, as numbers are written among words.)
                    let gap = if self.in_month == InMonth::Date { " " } else { "" };
                    if n == 1 { format!("每月{gap}{way}") } else { format!("每 {n} 个月的{gap}{way}") }
                } else {
                    // (Which of its weekday in figures: said with how often, words of it are long.)
                    let way = if self.in_month == InMonth::Nth { format!("the {} {}", NTH[nth(start) as usize - 1], WEEKDAYS_WHOLE[start.weekday() as usize]) } else { lower_first(&way) };
                    format!("{} on {way}", units("Every month", "months"))
                }
            }
            Unit::Year if zh => if n == 1 { format!("每年 {}月{}日", start.month, start.day) } else { format!("每 {n} 年的 {}月{}日", start.month, start.day) },
            Unit::Year => format!("{} on {} {}", units("Every year", "years"), MONTHS[start.month as usize - 1], start.day),
        }
    }

    /// `said` where there is little room (a chip): in English in fewer words, "Every Wed", "Every 2 weeks on Wed,
    /// Fri". Chinese is as short as it is.
    pub fn said_short(&self, start: Day, lang: Lang) -> String {
        if lang == Lang::Zh {
            return self.said(start, lang);
        }
        let n = self.every;
        let units = |one: &str, many: &str| if n == 1 { one.to_string() } else { format!("Every {n} {many}") };
        let weekday = |n: usize| &WEEKDAYS_WHOLE[n][..3];
        let starts_on = weekday(start.weekday() as usize);
        match self.unit {
            Unit::Day => units("Daily", "days"),
            Unit::Week => {
                let on: Vec<usize> = (0..7).filter(|&n| self.weekdays[n]).collect();
                let workdays = on == [0, 1, 2, 3, 4];
                match on.len() {
                    7 if n == 1 => "Daily".into(),
                    _ if workdays && n == 1 => "Weekdays".into(),
                    len => {
                        let days = if len == 7 { "all days".to_string() } else if workdays { "weekdays".to_string() } else { on.iter().map(|&n| weekday(n)).collect::<Vec<_>>().join(", ") };
                        if n == 1 { format!("Every {days}") } else { format!("Every {n} weeks on {days}") }
                    }
                }
            }
            Unit::Month => {
                let way = match self.in_month {
                    InMonth::Date => format!("day {}", start.day),
                    InMonth::End => "last day".into(),
                    InMonth::Nth => format!("{} {starts_on}", NTH[nth(start) as usize - 1]),
                    InMonth::Last => format!("last {starts_on}"),
                };
                format!("{} on {way}", units("Monthly", "months"))
            }
            Unit::Year => format!("{} on {} {}", units("Yearly", "years"), MONTHS[start.month as usize - 1], start.day),
        }
    }

    /// When it ends, said, of an event begun on `start`: nothing where it does not.
    pub fn ends_said(&self, start: Day, lang: Lang) -> Option<String> {
        match self.ends {
            Ends::Never => None,
            Ends::Until(day) => Some(format!("{} {}", lang.pick("到", "Until"), day_said(day, lang))),
            Ends::Count(count) => {
                let last = self.all_days(start).and_then(|days| days.last().copied()).unwrap_or(start);
                Some(match (lang, count) {
                    (Lang::Zh, _) => format!("共 {count} 次，到 {}", day_said(last, lang)),
                    (Lang::En, 1) => format!("Once, on {}", day_said(last, lang)),
                    (Lang::En, _) => format!("{count} times, until {}", day_said(last, lang)),
                })
            }
        }
    }

    /// What a month or a year without its date does, said where there are any: nothing where every one has it.
    pub fn missing_said(&self, start: Day, lang: Lang) -> Option<&'static str> {
        let by_date = match self.unit {
            Unit::Month => self.in_month == InMonth::Date && start.day > 28,
            Unit::Year => start.month == 2 && start.day == 29,
            _ => false,
        };
        Some(match (self.clamped, self.unit, start.day) {
            _ if !by_date => return None,
            (true, Unit::Year, _) => lang.pick("平年改为 2月28日。", "In other years, on Feb 28."),
            (false, Unit::Year, _) => lang.pick("仅在闰年重复。", "Leap years only."),
            (true, ..) => lang.pick("较短的月份改为最后一天。", "In shorter months, on the last day."),
            (false, _, 31) => lang.pick("没有 31 日的月份不重复。", "Months without day 31 are skipped."),
            (false, _, 30) => lang.pick("2 月不重复。", "February is skipped."),
            (false, ..) => lang.pick("平年的 2 月不重复。", "February is skipped except in leap years."),
        })
    }
}

/// The part of a rule that ends it with `day`, of an event begun at `start`: up to when it would come that day, written
/// of the kind the start is (a day, a floating time, else UTC).
pub fn until(day: Day, start: &Moment, zones: &Zones) -> String {
    let wall = values::wall(day, values::seconds_of(start.wall()));
    let until = match start {
        Moment::Date(_) => Moment::Date(day),
        Moment::Floating(_) => Moment::Floating(wall),
        Moment::Utc(_) => Moment::Utc(wall),
        Moment::Zoned(_, name) => zones.zone(name).map_or(Moment::Floating(wall), |zone| Moment::Utc(zone::instant(zone.as_ref(), wall))),
    };
    format!("UNTIL={}", values::written("UNTIL", &until).value)
}

/// The last day an event begun at `start` may come on, its rule ending at `until`: none where the time it comes at is
/// past `until` that day.
pub fn last_day(until: &Moment, start: &Moment, zones: &Zones) -> Option<Day> {
    let wall = match (until, start) {
        (Moment::Date(day), _) => return Some(*day),
        (Moment::Utc(utc), Moment::Zoned(_, name)) => zone::wall_of(zones.zone(name)?.as_ref(), *utc),
        (other, _) => other.wall(),
    };
    let day = values::day_of(wall);
    let over = !start.is_date() && values::seconds_of(wall) < values::seconds_of(start.wall());
    Some(if over { day.plus(-1) } else { day })
}

/// The month `day` is in, months counted from year 0.
pub fn month_at(day: Day) -> i32 {
    day.year * 12 + day.month as i32 - 1
}

/// How many days long an event of `seconds` is, as far as it may repeat goes: the days there must be from one time of it
/// to the next.
pub fn days_long(seconds: i64) -> i64 {
    ((seconds + DAY - 1) / DAY).max(1)
}

const WEEKDAYS_ZH: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
const WEEKDAYS_WHOLE: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const NTH: [&str; 5] = ["1st", "2nd", "3rd", "4th", "5th"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// `way` as a choice of an event begun on `start` says it: "31 日", "第四个周三", "The fourth Wednesday".
pub fn in_month_said(way: InMonth, start: Day, lang: Lang) -> String {
    let n = nth(start) as usize - 1;
    let weekday = start.weekday() as usize;
    match (way, lang) {
        (InMonth::Date, Lang::Zh) => format!("{} 日", start.day),
        (InMonth::Date, Lang::En) => format!("Day {}", start.day),
        (InMonth::End, _) => lang.pick("最后一天", "The last day").into(),
        (InMonth::Nth, Lang::Zh) => format!("第{}个周{}", ["一", "二", "三", "四", "五"][n], WEEKDAYS_ZH[weekday]),
        (InMonth::Nth, Lang::En) => format!("The {} {}", ["first", "second", "third", "fourth", "fifth"][n], WEEKDAYS_WHOLE[weekday]),
        (InMonth::Last, Lang::Zh) => format!("最后一个周{}", WEEKDAYS_ZH[weekday]),
        (InMonth::Last, Lang::En) => format!("The last {}", WEEKDAYS_WHOLE[weekday]),
    }
}

fn lower_first(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or(String::new(), |first| first.to_lowercase().chain(letters).collect())
}

/// `day` said with its year, where that is not this one.
pub fn day_said(day: Day, lang: Lang) -> String {
    let other = day.year != Day::today().year;
    match lang {
        Lang::Zh => format!("{}{}月{}日", if other { format!("{}年", day.year) } else { String::new() }, day.month, day.day),
        Lang::En => format!("{} {}{}", MONTHS[day.month as usize - 1], day.day, if other { format!(", {}", day.year) } else { String::new() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::values::wall;

    fn day(y: i32, m: u32, d: u32) -> Day {
        Day::of(y, m, d).unwrap()
    }

    fn on(day: Day) -> Moment {
        Moment::Date(day)
    }

    fn read(rule: &str, start: Day) -> Option<Repeat> {
        Repeat::read(rule, &on(start), &Zones::default())
    }

    fn weekly(days: &[u32], every: u32) -> Repeat {
        let mut weekdays = [false; 7];
        days.iter().for_each(|&day| weekdays[day as usize] = true);
        Repeat { weekdays, every, ..Repeat::every(Unit::Week, day(2026, 12, 23), false) }
    }

    /// A rule read says what it says as other apps write it, and written again and read is the same.
    #[test]
    fn a_rule_is_read_as_it_is_written_by_this_and_other_apps() {
        let wednesday = day(2026, 12, 23);
        assert_eq!(read("FREQ=DAILY", wednesday), Some(Repeat::every(Unit::Day, wednesday, false)));
        assert_eq!(read("FREQ=WEEKLY", wednesday), Some(weekly(&[2], 1)));
        assert_eq!(read("FREQ=WEEKLY;INTERVAL=2;BYDAY=WE,FR;COUNT=5", wednesday), Some(Repeat { ends: Ends::Count(5), ..weekly(&[2, 4], 2) }));
        assert_eq!(read("FREQ=WEEKLY;WKST=SU;INTERVAL=2;BYDAY=SU,WE", wednesday), Some(Repeat { week_start: 6, ..weekly(&[2, 6], 2) }));
        let month = Repeat::every(Unit::Month, wednesday, false);
        for rule in ["FREQ=MONTHLY", "FREQ=MONTHLY;BYMONTHDAY=23"] {
            assert_eq!(read(rule, wednesday), Some(month), "{rule}");
        }
        for rule in ["FREQ=MONTHLY;BYDAY=4WE", "FREQ=MONTHLY;BYDAY=WE;BYSETPOS=4"] {
            assert_eq!(read(rule, wednesday), Some(Repeat { in_month: InMonth::Nth, ..month }), "{rule}");
        }
        assert_eq!(read("FREQ=MONTHLY;BYDAY=-1WE", day(2026, 12, 30)).map(|r| r.in_month), Some(InMonth::Last));
        assert_eq!(read("FREQ=MONTHLY;BYMONTHDAY=-1", day(2026, 12, 31)).map(|r| r.in_month), Some(InMonth::End));
        for rule in ["FREQ=YEARLY", "FREQ=YEARLY;BYMONTH=12", "FREQ=YEARLY;BYMONTH=12;BYMONTHDAY=23"] {
            assert_eq!(read(rule, wednesday), Some(Repeat::every(Unit::Year, wednesday, false)), "{rule}");
        }
        // Every one that can be set, written and read again.
        for start in [wednesday, day(2026, 12, 31), day(2027, 4, 30), day(2028, 2, 29), day(2026, 1, 29)] {
            for unit in [Unit::Day, Unit::Week, Unit::Month, Unit::Year] {
                for clamped in [false, true] {
                    for in_month in if unit == Unit::Month { Repeat::in_months(start) } else { vec![InMonth::Date] } {
                        for ends in [Ends::Never, Ends::Count(7), Ends::Until(start.plus(500))] {
                            let set = Repeat { in_month, ends, every: 3, ..Repeat::every(unit, start, clamped) };
                            let again = read(&set.written(&on(start), &Zones::default()), start).unwrap();
                            // (What a month without its date does is said only where there may be one.)
                            let matters = in_month == InMonth::Date && start.day > 28 && (unit == Unit::Month || (unit == Unit::Year && start.month == 2));
                            assert_eq!(again, Repeat { clamped: clamped && matters, ..set }, "{set:?}");
                        }
                    }
                }
            }
        }
    }

    /// A rule that says more than can be set here is told so, not read as less.
    #[test]
    fn a_rule_of_more_is_not_read_as_less() {
        let wednesday = day(2026, 12, 23);
        for rule in [
            "FREQ=HOURLY",
            "FREQ=DAILY;BYDAY=MO,TU",
            "FREQ=DAILY;BYHOUR=9,15",
            "FREQ=DAILY;BYMONTH=1",
            "FREQ=WEEKLY;BYDAY=FR",
            "FREQ=MONTHLY;BYMONTHDAY=1,23",
            "FREQ=MONTHLY;BYMONTHDAY=24",
            "FREQ=MONTHLY;BYDAY=2WE",
            "FREQ=MONTHLY;BYDAY=WE",
            "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
            "FREQ=YEARLY;BYMONTH=6,12",
            "FREQ=YEARLY;BYMONTHDAY=23",
            "FREQ=YEARLY;BYDAY=20MO",
            "FREQ=MONTHLY;RSCALE=CHINESE",
            "FREQ=DAILY;COUNT=3;UNTIL=20270101",
            "nonsense",
        ] {
            assert_eq!(read(rule, wednesday), None, "{rule}");
        }
    }

    /// The last day of a rule written in UTC is told on the clock of its event, and it still comes that day as that is
    /// written again: an evening of Shanghai is the day before in UTC, a morning of it whose rule ends at midnight UTC
    /// the same day.
    #[cfg(windows)]
    #[test]
    fn a_weekday_s_place_with_dates_besides_is_not_one_of_these() {
        let start = Moment::Date(Day::of(2026, 8, 31).unwrap());
        assert!(Repeat::read("FREQ=MONTHLY;BYDAY=-1MO", &start, &Zones::default()).is_some());
        assert_eq!(Repeat::read("FREQ=MONTHLY;BYDAY=-1MO;BYMONTHDAY=31", &start, &Zones::default()), None);
    }

    #[test]
    fn its_last_day_is_told_on_its_event_s_clock() {
        let zones = Zones::default();
        let at = |hour: i64| Moment::Zoned(wall(day(2026, 12, 23), hour * 3600), "Asia/Shanghai".into());
        let ends = |rule: &str, start: &Moment| Repeat::read(rule, start, &zones).unwrap().ends;
        // 07:00 on the 6th there is 23:00 on the 5th in UTC.
        assert_eq!(ends("FREQ=DAILY;UNTIL=20270105T230000Z", &at(7)), Ends::Until(day(2027, 1, 6)));
        assert_eq!(ends("FREQ=DAILY;UNTIL=20270105T225959Z", &at(7)), Ends::Until(day(2027, 1, 5)));
        assert_eq!(ends("FREQ=DAILY;UNTIL=20270105T155959Z", &at(19)), Ends::Until(day(2027, 1, 5)), "the end of that day there");
        for hour in [7, 19] {
            let set = Repeat { ends: Ends::Until(day(2027, 1, 6)), ..Repeat::every(Unit::Day, day(2026, 12, 23), false) };
            assert_eq!(Repeat::read(&set.written(&at(hour), &zones), &at(hour), &zones), Some(set));
        }
    }

    /// Months without its date are passed over, or have it on their last day where the calendar keeps it so.
    #[test]
    fn months_without_its_date_are_passed_over_or_end_with_it() {
        let last = day(2026, 12, 31);
        let days = |clamped| Repeat::every(Unit::Month, last, clamped).days(last, day(2027, 5, 31));
        assert_eq!(days(false), [last, day(2027, 1, 31), day(2027, 3, 31), day(2027, 5, 31)]);
        assert_eq!(days(true), [last, day(2027, 1, 31), day(2027, 2, 28), day(2027, 3, 31), day(2027, 4, 30), day(2027, 5, 31)]);
        let leap = day(2028, 2, 29);
        let years = |clamped| Repeat::every(Unit::Year, leap, clamped).days(leap, day(2032, 12, 31));
        assert_eq!(years(false), [leap, day(2032, 2, 29)]);
        assert_eq!(years(true), [leap, day(2029, 2, 28), day(2030, 2, 28), day(2031, 2, 28), day(2032, 2, 29)]);
    }

    /// Its days up to a day, or as many as it comes, and the first of them where it no longer comes on the day it began.
    #[test]
    fn its_days_end_as_it_says_and_begin_on_one_of_its_weekdays() {
        let wednesday = day(2026, 12, 23);
        let five = Repeat { ends: Ends::Count(5), ..weekly(&[2, 4], 1) };
        assert_eq!(five.all_days(wednesday).unwrap(), [wednesday, day(2026, 12, 25), day(2026, 12, 30), day(2027, 1, 1), day(2027, 1, 6)]);
        let until = Repeat { ends: Ends::Until(day(2027, 1, 1)), ..weekly(&[2, 4], 1) };
        assert_eq!(until.all_days(wednesday).unwrap().last(), Some(&day(2027, 1, 1)), "its last day with it");
        assert_eq!(weekly(&[2], 1).all_days(wednesday), None);
        assert_eq!(weekly(&[4], 1).first_from(wednesday), day(2026, 12, 25));
        assert_eq!(weekly(&[0], 1).first_from(wednesday), day(2026, 12, 28));
    }

    /// An event of three days does not come again before it is over.
    #[test]
    fn an_event_does_not_run_into_its_next_time() {
        let friday = day(2026, 12, 25);
        let daily = |every| Repeat { every, ..Repeat::every(Unit::Day, friday, false) };
        assert!(daily(2).overlaps(3) && !daily(3).overlaps(3));
        assert!(weekly(&[4, 6], 1).overlaps(3), "Sunday is its last day");
        assert!(!weekly(&[4, 0], 1).overlaps(3), "Monday the day after it");
        assert!(weekly(&[4, 2], 1).overlaps(3), "from Wednesday to Friday are two");
        assert!(weekly(&[4], 1).overlaps(8) && !weekly(&[4], 2).overlaps(8));
        assert_eq!((Repeat::least(Unit::Day, 3), Repeat::least(Unit::Week, 3), Repeat::least(Unit::Week, 8)), (3, 1, 2));
        assert_eq!((days_long(3600), days_long(DAY), days_long(DAY + 1)), (1, 1, 2));
    }

    #[test]
    fn it_is_said_in_both_languages() {
        let wednesday = day(2026, 12, 23);
        let last = day(2026, 12, 31);
        let said = |repeat: Repeat, start| (repeat.said(start, Lang::Zh), repeat.said(start, Lang::En));
        let is = |repeat, start, zh: &str, en: &str| assert_eq!(said(repeat, start), (zh.to_string(), en.to_string()));
        is(weekly(&[2], 1), wednesday, "每周三", "Every week on Wednesday");
        is(weekly(&[2, 4], 2), wednesday, "每 2 周的周三、五", "Every 2 weeks on Wed, Fri");
        is(weekly(&[0, 1, 2, 3, 4], 1), wednesday, "每周一至周五", "Every week on Mon to Fri");
        is(weekly(&[0, 1, 2, 3, 4, 5, 6], 1), wednesday, "每天", "Every day");
        let month = |in_month, every| Repeat { in_month, every, ..Repeat::every(Unit::Month, last, false) };
        is(month(InMonth::Date, 1), last, "每月 31 日", "Every month on day 31");
        is(month(InMonth::End, 2), last, "每 2 个月的最后一天", "Every 2 months on the last day");
        is(month(InMonth::Last, 1), last, "每月最后一个周四", "Every month on the last Thursday");
        is(month(InMonth::Nth, 1), wednesday, "每月第四个周三", "Every month on the 4th Wednesday");
        is(Repeat { every: 3, ..Repeat::every(Unit::Day, last, false) }, last, "每 3 天", "Every 3 days");
        is(Repeat::every(Unit::Year, last, false), last, "每年 12月31日", "Every year on Dec 31");
        let short = |repeat: Repeat, start, en: &str| assert_eq!((repeat.said_short(start, Lang::En), repeat.said_short(start, Lang::Zh)), (en.to_string(), repeat.said(start, Lang::Zh)));
        short(weekly(&[2], 1), wednesday, "Every Wed");
        short(weekly(&[2, 4], 2), wednesday, "Every 2 weeks on Wed, Fri");
        short(weekly(&[0, 1, 2, 3, 4], 1), wednesday, "Weekdays");
        short(weekly(&[0, 1, 2, 3, 4], 2), wednesday, "Every 2 weeks on weekdays");
        short(weekly(&[0, 1, 2, 3, 4, 5, 6], 1), wednesday, "Daily");
        short(Repeat { every: 3, ..Repeat::every(Unit::Day, last, false) }, last, "Every 3 days");
        short(month(InMonth::Date, 1), last, "Monthly on day 31");
        short(month(InMonth::End, 2), last, "Every 2 months on last day");
        short(month(InMonth::Last, 1), last, "Monthly on last Thu");
        short(month(InMonth::Nth, 1), wednesday, "Monthly on 4th Wed");
        short(Repeat::every(Unit::Year, last, false), last, "Yearly on Dec 31");
        let five = Repeat { ends: Ends::Count(5), ..weekly(&[2, 4], 1) };
        assert_eq!(five.ends_said(wednesday, Lang::Zh).unwrap(), format!("共 5 次，到 {}", day_said(day(2027, 1, 6), Lang::Zh)));
        assert_eq!(month(InMonth::End, 1).missing_said(last, Lang::Zh), None);
        assert_eq!(month(InMonth::Date, 1).missing_said(last, Lang::Zh), Some("没有 31 日的月份不重复。"));
        assert_eq!(Repeat { clamped: true, ..month(InMonth::Date, 1) }.missing_said(last, Lang::Zh), Some("较短的月份改为最后一天。"));
    }
}
