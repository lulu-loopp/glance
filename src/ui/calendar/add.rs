//! The calendar lane's form to add an event or a to-do on the day chosen (see `view::calendar`): what it adds (switched
//! by its two segments), what is written for it, its time (set in the picker, see `ui::pick`), and an event's calendar
//! (chosen in a menu of those it may be added to). Its words are written as the to-do field's are, its window taking
//! the keys (see `ui::todo`, which holds it): Enter adds what is written, Esc puts the form away.
//!
//! An event is first an hour: today, from the next whole hour (none later than 22:00), another day from nine. A to-do
//! is first due on the day chosen, with no time, unless its words name one (see `todo::words`). An event goes to the
//! calendar new events go to (see `store::home`) unless another is chosen.

use std::time::Instant;

use crate::calendar::events::When;
use crate::calendar::repeat::{days_long, Repeat};
use crate::calendar::store;
use crate::calendar::{edit, local, values, zone};
use crate::todo::{Day, Due};
use crate::ui::text::Lang;
use crate::ui::typing::Typing;

/// How long its thumb slides to what it adds.
pub const SWITCH: std::time::Duration = crate::ui::motion::STANDARD;

/// The most what is written holds (UTF-16 units), as a to-do's.
const MOST: usize = 500;

/// The form: whether it adds an event (else a to-do), what is written, an event's time and calendar, a to-do's time,
/// the day it was opened on, and when what it adds was last switched (and where its thumb was then: 0 on an event, 1 on
/// a to-do) and its time last changed (their motion: see `view::calendar::Form`).
#[derive(Clone)]
pub struct Adding {
    pub event: bool,
    pub typing: Typing,
    pub when: When,
    pub due: Option<Due>,
    pub calendar: Option<String>,
    /// How an event repeats (none: not).
    pub repeat: Option<Repeat>,
    /// Its time and how it repeated as its time began to be chosen: what is chosen is told from that, not from what was
    /// on the way there (put back, it repeats as it did).
    picked: Option<(When, Option<Repeat>)>,
    pub day: Day,
    pub switched: Option<(Instant, f32)>,
    pub timed: Option<Instant>,
    pub repeated: Option<Instant>,
}

impl Adding {
    /// The form opened on `day` at `now` (seconds since 1970), an event's calendar `home`.
    pub fn new(day: Day, now: i64, home: Option<String>) -> Adding {
        Adding { event: true, typing: Typing::most(MOST), when: first_event(day, now), due: Some(Due { day, time: None }), calendar: home, repeat: None, picked: None, day, switched: None, timed: None, repeated: None }
    }

    /// What is added switched: an event (`event`), else a to-do. Its thumb slides from where it is.
    pub fn switch(&mut self, event: bool) {
        if self.event != event {
            let now = Instant::now();
            let from = self.thumb(now);
            self.event = event;
            self.switched = Some((now, from));
        }
    }

    /// Where the thumb of what it adds is at `now`: 0 on an event, 1 on a to-do, between as it slides (as a mark
    /// chosen, see `motion::STANDARD`; with motion reduced, there at once).
    pub fn thumb(&self, now: Instant) -> f32 {
        let to = if self.event { 0.0 } else { 1.0 };
        match self.switched {
            Some((since, from)) if !crate::ui::motion::reduced() => {
                from + (to - from) * crate::ui::motion::MOVE.at(now.saturating_duration_since(since).as_secs_f32() / SWITCH.as_secs_f32())
            }
            _ => to,
        }
    }

    /// An event's time about to be chosen: from the first it comes at, as its chip says it.
    pub fn picking(&mut self) {
        self.when = self.comes();
        self.picked = Some((self.when, self.repeat));
    }

    /// An event's time set to `when`: how it repeats gone with it to another day.
    pub fn set_when(&mut self, when: When) {
        if self.when != when {
            let (from, repeat) = self.picked.unwrap_or((self.when, self.repeat));
            self.when = when;
            let (was, now) = (first_day(from), first_day(when));
            self.repeat = repeat.map(|repeat| if now == was { repeat } else { edit::moved_by(&repeat, now, now.number() - was.number()) }).filter(|repeat| !repeat.overlaps(self.long()));
            self.timed = Some(Instant::now());
        }
    }

    /// How many days long an event is, as far as it may repeat goes.
    fn long(&self) -> i64 {
        match self.when {
            When::Days { first, end } => (end.number() - first.number()).max(1),
            When::Timed { start, end } | When::Floating { start, end } => days_long(end - start),
        }
    }

    /// How an event repeats set to `repeat`.
    pub fn set_repeat(&mut self, repeat: Option<Repeat>) {
        self.picked = None;
        if self.repeat != repeat {
            self.repeat = repeat;
            self.repeated = Some(Instant::now());
        }
    }

    /// Whether its calendar has a month without a date have what comes on it on its last day (Outlook's).
    fn clamped(&self) -> bool {
        store::snapshot().calendars.iter().any(|c| Some(&c.key) == self.calendar.as_ref() && c.kind == store::Kind::Outlook)
    }

    /// What the plate how it repeats is set on is opened with (see `ui::repeat`).
    pub fn asked(&self) -> crate::ui::repeat::Asked {
        crate::ui::repeat::asked_new(first_day(self.when), self.long(), self.repeat, self.clamped())
    }

    /// It seen in the calendar as it is chosen (see `store::preview_new`).
    pub fn preview(&self) {
        if let Some(calendar) = self.calendar.as_deref() {
            crate::ui::repeat::preview_new(calendar, self.when, self.repeat);
        }
    }

    /// How an event repeats, as its chip says it (none: it does not).
    pub fn repeat_said(&self, lang: Lang) -> Option<String> {
        self.repeat.map(|repeat| repeat.said_short(repeat.first_from(first_day(self.when)), lang))
    }

    /// Its time from the first day it comes on.
    fn comes(&self) -> When {
        let first = first_day(self.when);
        let days = self.repeat.map_or(0, |repeat| repeat.first_from(first).number() - first.number());
        if days == 0 {
            return self.when;
        }
        let here = zone::windows_zones::this_pc();
        let on = |utc: values::Utc| zone::instant(here.as_ref(), zone::wall_of(here.as_ref(), utc) + days * values::DAY);
        match self.when {
            When::Days { first, end } => When::Days { first: first.plus(days), end: end.plus(days) },
            When::Timed { start, end } => When::Timed { start: on(start), end: on(end) },
            When::Floating { start, end } => When::Floating { start: start + days * values::DAY, end: end + days * values::DAY },
        }
    }

    /// A to-do's time set to `due`.
    pub fn set_due(&mut self, due: Option<Due>) {
        if self.due != due {
            self.due = due;
            self.timed = Some(Instant::now());
        }
    }

    /// An event's calendar set to `key`.
    pub fn set_calendar(&mut self, key: String) {
        self.calendar = Some(key);
        self.picked = None;
        let clamped = self.clamped();
        self.repeat = self.repeat.map(|repeat| Repeat { clamped, ..repeat });
    }

    /// Its time, as its chip says it, on `today`, in `lang`: an event's (`event`), or a to-do's (both told, the one
    /// giving way to the other as what is added is switched).
    pub fn when_said(&self, event: bool, today: Day, lang: Lang) -> String {
        let zh = lang == Lang::Zh;
        if !event {
            return self.due.map_or_else(|| lang.pick("不设日期", "No date").to_string(), |due| due.label(today, zh));
        }
        let day = |day: Day| Due { day, time: None }.label(today, zh);
        let here = zone::windows_zones::this_pc();
        let clock = |wall: values::Wall| {
            let seconds = values::seconds_of(wall);
            format!("{:02}:{:02}", seconds / 3600, seconds / 60 % 60)
        };
        let all = lang.pick("全天", "all day");
        let (from, to) = match self.comes() {
            When::Days { first, end } => {
                let last = end.plus(-1).max(first);
                return if last == first { format!("{} {all}", day(first)) } else { format!("{} – {} {all}", day(first), day(last)) };
            }
            When::Timed { start, end } => (zone::wall_of(here.as_ref(), start), zone::wall_of(here.as_ref(), end)),
            When::Floating { start, end } => (start, end),
        };
        let (first, last) = (values::day_of(from), values::day_of(to));
        if first == last {
            format!("{} {} – {}", day(first), clock(from), clock(to))
        } else {
            format!("{} {} – {} {}", day(first), clock(from), day(last), clock(to))
        }
    }

    /// The day what is added is on (an event's first, a to-do's, none: a to-do with no date).
    fn on(&self) -> Option<Day> {
        if !self.event {
            return self.due.map(|due| due.day);
        }
        Some(first_day(self.comes()))
    }

    /// What is written added (an event to its calendar, a to-do to the to-dos): the day it is on, where it was added.
    /// Nothing written adds nothing, nor does an event with no calendar to go to, or whose calendar takes none now.
    pub fn submit(&self) -> Option<Option<Day>> {
        let written = self.typing.string();
        let written = written.trim();
        if written.is_empty() {
            return None;
        }
        if self.event {
            let calendar = self.calendar.as_deref()?;
            store::add(calendar, edit::new_repeating(&local::new_uid(), written, self.when, self.repeat)).then_some(self.on())
        } else {
            // A time its words name its time, unless another than its first was chosen.
            let first = Some(Due { day: self.day, time: None });
            let due = if self.due == first { crate::todo::words(written, Day::today()).1.or(first) } else { self.due };
            crate::todo::add(written, due)?;
            Some(due.map(|due| due.day))
        }
    }
}

/// The day `when` begins on, on this PC's clock.
pub fn first_day(when: When) -> Day {
    let here = zone::windows_zones::this_pc();
    match when {
        When::Days { first, .. } => first,
        When::Timed { start, .. } => values::day_of(zone::wall_of(here.as_ref(), start)),
        When::Floating { start, .. } => values::day_of(start),
    }
}

/// An event's first time on `day`, at `now` (seconds since 1970): an hour, today from the next whole hour (none
/// later than 22:00), another day from nine, in this PC's zone.
pub fn first_event(day: Day, now: i64) -> When {
    let here = zone::windows_zones::this_pc();
    let wall_now = zone::wall_of(here.as_ref(), now);
    let start = if values::day_of(wall_now) == day {
        let minutes = values::seconds_of(wall_now) / 60;
        ((minutes / 60 + 1) * 60).min(22 * 60)
    } else {
        9 * 60
    };
    let at = |minutes: i64| zone::instant(here.as_ref(), values::wall(day, minutes * 60));
    When::Timed { start: at(start), end: at(start + 60) }
}

/// The calendars an event may go to, as the menu of its chip lists them (`chosen` ticked), in `lang`: those it may be
/// added to, each by its colour and name (an account's saying whose), then those subscribed to, dimmed, as they may
/// only be looked at. The key of each that may be chosen, in order.
pub fn calendars(chosen: Option<&str>, lang: Lang) -> (Vec<crate::ui::menu::Item<'static>>, Vec<String>) {
    use crate::ui::canvas::Color;
    use crate::ui::menu::{Item, Mark};
    let snapshot = store::snapshot();
    let mut items = Vec::new();
    let mut keys = Vec::new();
    for calendar in store::writable(&snapshot) {
        let mut item = Item::new(calendar.name.clone(), Some(Mark::Colour(Color::hex(calendar.colour, 1.0))), chosen == Some(calendar.key.as_str()), false);
        item.detail = match calendar.kind {
            store::Kind::Google => Some(lang.pick("Google 日历", "Google Calendar").into()),
            store::Kind::Outlook => Some(lang.pick("Outlook 日历", "Outlook Calendar").into()),
            store::Kind::Local | store::Kind::Subscription => None,
        };
        items.push(item);
        keys.push(calendar.key.clone());
    }
    for calendar in snapshot.calendars.iter().filter(|c| c.shown && !c.writable && c.kind == store::Kind::Subscription) {
        let mut item = Item::new(calendar.name.clone(), Some(Mark::Colour(Color::hex(calendar.colour, 1.0))), false, keys.len() == items.len() && !items.is_empty());
        item.detail = Some(lang.pick("只能查看", "View only").into());
        item.dimmed = true;
        items.push(item);
    }
    (items, keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An event is first an hour: today from the next whole hour after now (an hour on where it is one now), none
    /// later than 22:00. Another day from nine.
    #[test]
    fn an_event_is_first_the_next_whole_hour_today_else_nine() {
        let here = zone::windows_zones::this_pc();
        let day = Day::of(2026, 12, 1).unwrap();
        let at = |d: Day, h: i64, m: i64| zone::instant(here.as_ref(), values::wall(d, h * 3600 + m * 60));
        let hour = |d: Day, h: i64| When::Timed { start: at(d, h, 0), end: at(d, h + 1, 0) };
        assert_eq!(first_event(day, at(day, 14, 20)), hour(day, 15));
        assert_eq!(first_event(day, at(day, 14, 0)), hour(day, 15), "on the hour: the next");
        assert_eq!(first_event(day, at(day, 21, 59)), hour(day, 22));
        assert_eq!(first_event(day, at(day, 23, 30)), hour(day, 22), "none later than 22:00");
        assert_eq!(first_event(day.plus(1), at(day, 14, 20)), hour(day.plus(1), 9));
        assert_eq!(first_event(day.plus(-3), at(day, 14, 20)), hour(day.plus(-3), 9));
    }

    /// Its chip says its time as the to-dos' do their days: an hour "今天 15:00 – 16:00", over midnight its last day
    /// too, whole days "全天", several their first and last. A to-do its time, or that it has no date.
    #[test]
    fn its_time_is_said_as_its_chip_says_it() {
        let here = zone::windows_zones::this_pc();
        let today = Day::of(2026, 12, 1).unwrap();
        let at = |d: Day, h: i64| zone::instant(here.as_ref(), values::wall(d, h * 3600));
        let mut adding = Adding::new(today, at(today, 10), None);
        assert_eq!(adding.when_said(adding.event, today, Lang::Zh), "今天 11:00 – 12:00");
        assert_eq!(adding.when_said(adding.event, today, Lang::En), "Today 11:00 – 12:00");
        adding.set_when(When::Timed { start: at(today, 22), end: at(today.plus(1), 1) });
        assert_eq!(adding.when_said(adding.event, today, Lang::Zh), "今天 22:00 – 明天 01:00");
        adding.set_when(When::Days { first: today.plus(1), end: today.plus(2) });
        assert_eq!(adding.when_said(adding.event, today, Lang::Zh), "明天 全天");
        adding.set_when(When::Days { first: today.plus(1), end: today.plus(4) });
        assert_eq!(adding.when_said(adding.event, today, Lang::Zh), "明天 – 周五 全天");
        adding.switch(false);
        assert_eq!(adding.when_said(adding.event, today, Lang::Zh), "今天");
        adding.set_due(Some(Due { day: today.plus(1), time: Some((18, 30)) }));
        assert_eq!(adding.when_said(adding.event, today, Lang::Zh), "明天 18:30");
        adding.set_due(None);
        assert_eq!(adding.when_said(adding.event, today, Lang::En), "No date");
    }

    /// An event that repeats goes to another day with its weekdays, begins on the first day it comes on, and does not
    /// repeat any more once it is too long for it.
    #[test]
    fn how_it_repeats_goes_with_its_time() {
        use crate::calendar::repeat::Unit;
        let here = zone::windows_zones::this_pc();
        let today = Day::of(2026, 12, 23).unwrap();
        let at = |d: Day, h: i64| zone::instant(here.as_ref(), values::wall(d, h * 3600));
        let mut adding = Adding::new(today, at(today, 10), None);
        adding.set_repeat(Some(Repeat { weekdays: [false, false, false, false, true, false, false], ..Repeat::every(Unit::Week, today, false) }));
        assert_eq!(adding.when_said(adding.event, today, Lang::Zh), "后天 11:00 – 12:00", "from Friday");
        assert_eq!(adding.repeat_said(Lang::Zh).as_deref(), Some("每周五"));
        adding.set_when(When::Timed { start: at(today.plus(1), 11), end: at(today.plus(1), 12) });
        assert_eq!(adding.repeat_said(Lang::Zh).as_deref(), Some("每周六"), "a day on");
        adding.set_when(When::Days { first: today, end: today.plus(9) });
        assert_eq!(adding.repeat, None, "nine days do not come every week");
        // Its time being chosen: from the first it comes at, how it repeats told from that as it is chosen, back as it
        // was where it is put back.
        let friday = Some(Repeat { weekdays: [false, false, false, false, true, false, false], ..Repeat::every(Unit::Week, today, false) });
        adding.set_when(When::Timed { start: at(today, 11), end: at(today, 12) });
        adding.set_repeat(friday);
        adding.picking();
        assert_eq!(first_day(adding.when), today.plus(2));
        let was = adding.when;
        adding.set_when(When::Days { first: today, end: today.plus(9) });
        assert_eq!(adding.repeat, None);
        adding.set_when(was);
        assert_eq!(adding.repeat, friday);
        // (Switched to a to-do and back, it repeats as it did.)
        adding.switch(false);
        adding.switch(true);
        assert_eq!(adding.repeat, friday);
    }
}
