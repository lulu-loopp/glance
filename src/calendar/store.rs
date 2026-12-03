//! The calendars shown, as one snapshot every view reads (the panel's lane, the picker's dots, widgets, reminders):
//! published whole, never changed in place, so a view reads it without waiting on anything. What each calendar holds
//! is read and written on a thread of the calendar's own (see `start`), never on a window's.
//!
//! A change made here is shown at once (the snapshot published with it) and written after, in the order made.

use std::sync::{Arc, Condvar, Mutex};

use super::edit;
use super::events::{self, Expanded, Occurrence, Range, Record, When, Zones};
use super::ics::Component;
use super::local::{self, Local};
use super::values;
use super::zone::{self, Zone};
use crate::notes::store::{Folder, Written};
use crate::todo::Day;

/// The colours an event may be given (Google Calendar's, by its ids, in the order the picker shows them): the id, the
/// colour (RGB), and its name in Chinese and English.
pub const COLOURS: [(u8, u32, &str, &str); 11] = [
    (11, 0xff7b70, "番茄红", "Tomato"),
    (4, 0xf6a39c, "火烈鸟粉", "Flamingo"),
    (6, 0xff9b5e, "橘色", "Tangerine"),
    (5, 0xffd45e, "香蕉黄", "Banana"),
    (2, 0x79d7a6, "鼠尾草绿", "Sage"),
    (10, 0x3fbf7f, "罗勒绿", "Basil"),
    (7, 0x4fc3f7, "孔雀蓝", "Peacock"),
    (9, 0x7f8cff, "蓝莓色", "Blueberry"),
    (1, 0xaab4ff, "薰衣草紫", "Lavender"),
    (3, 0xc48cff, "葡萄紫", "Grape"),
    (8, 0xb6b6bf, "石墨灰", "Graphite"),
];

/// The colour of the event colour `id`, where it is one.
pub fn colour_of(id: u8) -> Option<u32> {
    COLOURS.iter().find(|c| c.0 == id).map(|c| c.1)
}

/// What kind of calendar it is: where its events come from, and so what can be done to them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// This PC's own (see `local`).
    Local,
    /// An address subscribed to: shown, never changed.
    Subscription,
    Google,
    Outlook,
}

/// How a calendar's events are, as last read.
#[derive(Clone, PartialEq, Debug)]
pub enum State {
    /// As its source has them.
    Ready,
    /// Not read yet.
    Reading,
    /// As last read: reading again failed (why, for its hover card).
    Stale(String),
    /// Not to be read (why).
    Problem(String),
}

/// A calendar shown: what it is known by, its name and colour, what kind it is, whether its events may be changed,
/// whether it is shown, its events, the zones its file defines, and how they are.
#[derive(Clone)]
pub struct Calendar {
    pub key: String,
    pub name: String,
    pub colour: u32,
    pub kind: Kind,
    pub writable: bool,
    pub shown: bool,
    pub records: Arc<Vec<Record>>,
    pub zones: Arc<Zones>,
    pub state: State,
    /// Whether it is its account's own (the one new events go to unless another is chosen).
    pub primary: bool,
    /// The region whose public holidays it is, where it is one of those its provider offers (see
    /// `google::holidays_of`).
    pub holidays_of: Option<String>,
}

impl Calendar {
    /// A calendar read from its iCalendar text (its VCALENDAR).
    pub fn of(key: &str, name: &str, colour: u32, kind: Kind, writable: bool, calendar: &Component, state: State) -> Calendar {
        Calendar { key: key.into(), name: name.into(), colour, kind, writable, shown: true, records: Arc::new(events::records(calendar)), zones: Arc::new(Zones::of(calendar)), state, primary: false, holidays_of: None }
    }
}

/// The calendars shown, and how many times they were published (a view redraws where it changed).
#[derive(Clone, Default)]
pub struct Snapshot {
    pub calendars: Vec<Calendar>,
    pub generation: u64,
}

/// The local calendar's key.
pub const LOCAL: &str = "local";

static SNAPSHOT: Mutex<Option<Arc<Snapshot>>> = Mutex::new(None);

/// What the user chose of the calendars (see `follow_settings`): those not shown, by their keys, and the one new events
/// go to.
struct Chosen {
    hidden: Vec<String>,
    home: Option<String>,
}

static CHOSEN: Mutex<Chosen> = Mutex::new(Chosen { hidden: Vec::new(), home: None });

/// The calendars shown and the one new events go to as `settings` have them: the calendars published again where
/// which are shown changed. This PC's own is always shown (it is not listed to be hidden: where it was hidden before,
/// what was added in Glance went out of sight).
pub fn follow_settings(settings: &crate::settings::Settings) {
    let mut chosen = CHOSEN.lock().unwrap();
    chosen.home = settings.calendar_home.clone();
    let hidden: Vec<String> = settings.calendars_hidden.iter().filter(|key| key.as_str() != LOCAL).cloned().collect();
    if chosen.hidden == hidden {
        return;
    }
    chosen.hidden = hidden;
    let mut shown = SNAPSHOT.lock().unwrap();
    let Some(now) = shown.as_mut() else { return };
    let mut next = (**now).clone();
    for calendar in &mut next.calendars {
        calendar.shown = !chosen.hidden.contains(&calendar.key);
    }
    next.generation += 1;
    *now = Arc::new(next);
}

/// The calendars as they are now.
pub fn snapshot() -> Arc<Snapshot> {
    SNAPSHOT.lock().unwrap().get_or_insert_with(|| Arc::new(Snapshot::default())).clone()
}

/// `calendar` published in the place of the one of its key (or after the others).
pub(super) fn publish(calendar: Calendar) {
    let mut shown = SNAPSHOT.lock().unwrap();
    let now = shown.get_or_insert_with(|| Arc::new(Snapshot::default()));
    let mut next = (**now).clone();
    let shown = !CHOSEN.lock().unwrap().hidden.contains(&calendar.key);
    let calendar = Calendar { shown, ..calendar };
    match next.calendars.iter().position(|c| c.key == calendar.key) {
        Some(at) => next.calendars[at] = calendar,
        None => next.calendars.push(calendar),
    }
    next.generation += 1;
    *now = Arc::new(next);
}

/// The calendar `key` no longer shown (a subscription taken away).
pub(super) fn unpublish(key: &str) {
    let mut shown = SNAPSHOT.lock().unwrap();
    let Some(now) = shown.as_mut() else { return };
    let mut next = (**now).clone();
    next.calendars.retain(|calendar| calendar.key != key);
    next.generation += 1;
    *now = Arc::new(next);
}

/// How the calendar `key` is, as last published.
pub(super) fn state_of(key: &str) -> Option<State> {
    snapshot().calendars.iter().find(|calendar| calendar.key == key).map(|calendar| calendar.state.clone())
}

/// `calendars` shown in place of those there (a test's, or the studio's made-up ones).
#[cfg(test)]
pub fn pretend(calendars: Vec<Calendar>) {
    let mut shown = SNAPSHOT.lock().unwrap();
    let generation = shown.as_ref().map_or(0, |s| s.generation) + 1;
    *shown = Some(Arc::new(Snapshot { calendars, generation }));
}

/// A change to the local calendar's text (see `local`), made where it is shown and again where it is written.
pub type Edit = Arc<dyn Fn(&mut Component) + Send + Sync>;

/// The local calendar: its file, the calendar as shown (its changes made, written or not), the changes not written
/// yet, and what became of the last written (a conflict's copy made, for the lane to say).
struct Own {
    local: Option<Local>,
    shown: Component,
    waiting: Vec<Edit>,
    apart: Option<String>,
}

static OWN: Mutex<Own> = Mutex::new(Own { local: None, shown: Component { name: String::new(), properties: Vec::new(), components: Vec::new() }, waiting: Vec::new(), apart: None });
static WRITE: Condvar = Condvar::new();

fn local_name() -> &'static str {
    crate::update::language().pick("本机日历", "This PC")
}

fn publish_own(own: &Own) {
    let problem = own.local.as_ref().and_then(|l| l.problem.clone());
    let state = match problem {
        Some(local::Problem::Unreadable(_)) => State::Problem(crate::update::language().pick("文件无法读取", "The file cannot be read").into()),
        Some(local::Problem::Unwritten(error)) => State::Stale(error),
        None => State::Ready,
    };
    let writable = !matches!(state, State::Problem(_));
    publish(Calendar::of(LOCAL, local_name(), ACCENT, Kind::Local, writable, &own.shown, state));
}

/// The local calendar's colour: the accent's.
pub const ACCENT: u32 = 0x4ea1ff;

/// `edit` made to the local calendar: shown at once, written after (see `start`).
pub fn change_local(edit: Edit) {
    let mut own = OWN.lock().unwrap();
    edit(&mut own.shown);
    own.waiting.push(edit);
    publish_own(&own);
    WRITE.notify_one();
}

/// What an event was before a change made to it: its calendar, its UID, its series and exceptions as they were written
/// (see `undo`).
#[derive(Clone, PartialEq, Debug)]
pub struct Before {
    calendar: String,
    uid: String,
    events: Vec<Component>,
}

/// The event `uid`'s time at `slot` of the calendar `key`, shown `shown`, changed by `change` made to `scope` (see
/// `edit::apply`): shown at once, written after (to the local calendar's file, or sent to the account's calendar). What
/// it was before, to be put back so (see `undo`), none where the calendar may not be written, or the event is not in
/// it.
pub fn change(key: &str, uid: &str, slot: events::Slot, shown: When, scope: edit::Scope, change: edit::Change) -> Option<Before> {
    if key != LOCAL {
        // An account's: made there (see `account::change`).
        let mut before = None;
        let changed = super::account::change(key, |calendar| {
            let events = of_uid(calendar, uid);
            if edit::apply(calendar, uid, slot, shown, scope, &change) {
                before = Some(events);
            }
        });
        return before.filter(|_| changed).map(|events| Before { calendar: key.to_string(), uid: uid.to_string(), events });
    }
    let mut own = OWN.lock().unwrap();
    if own.local.as_ref().is_some_and(|l| matches!(l.problem, Some(local::Problem::Unreadable(_)))) {
        return None;
    }
    let before = Before { calendar: key.to_string(), uid: uid.to_string(), events: of_uid(&own.shown, uid) };
    let mut changed = own.shown.clone();
    if !edit::apply(&mut changed, uid, slot, shown, scope, &change) {
        return None;
    }
    own.shown = changed;
    let uid = uid.to_string();
    own.waiting.push(Arc::new(move |calendar: &mut Component| {
        edit::apply(calendar, &uid, slot, shown, scope, &change);
    }));
    publish_own(&own);
    WRITE.notify_one();
    Some(before)
}

/// `event` added to the calendar `key` (see `edit::new_event`): shown at once, written after. Whether it was (the
/// calendar may be written).
pub fn add(key: &str, event: Component) -> bool {
    if key != LOCAL {
        let event = super::account::new_event_for(key, event);
        return super::account::change(key, move |calendar| edit::add(calendar, event));
    }
    let mut own = OWN.lock().unwrap();
    if own.local.as_ref().is_some_and(|l| matches!(l.problem, Some(local::Problem::Unreadable(_)))) {
        return false;
    }
    edit::add(&mut own.shown, event.clone());
    own.waiting.push(Arc::new(move |calendar: &mut Component| edit::add(calendar, event.clone())));
    publish_own(&own);
    WRITE.notify_one();
    true
}

/// The calendars an event may be added to: those shown that are written here, in the order they are shown.
pub fn writable(snapshot: &Snapshot) -> Vec<&Calendar> {
    snapshot.calendars.iter().filter(|c| c.writable && c.shown).collect()
}

/// The calendar a new event goes to unless another is chosen there: the one the user chose (see `follow_settings`),
/// else an account's own calendar (the first account's, as they are shown), else the local one, where it may be
/// written. Else the first that may.
pub fn home(snapshot: &Snapshot) -> Option<&Calendar> {
    let chosen = CHOSEN.lock().unwrap().home.clone();
    home_of(snapshot, chosen.as_deref())
}

/// The same, the user having chosen `chosen`.
pub fn home_of<'a>(snapshot: &'a Snapshot, chosen: Option<&str>) -> Option<&'a Calendar> {
    let writable = writable(snapshot);
    let chosen = chosen.and_then(|key| writable.iter().find(|c| c.key == key));
    // (The first account's own calendar, in the order the accounts were connected: not the one read first.)
    let primary = writable.iter().filter(|c| c.primary).min_by_key(|c| super::account::rank(&c.key).unwrap_or(usize::MAX));
    chosen.or(primary).or(writable.iter().find(|c| c.key == LOCAL)).or(writable.first()).copied()
}

/// A time of an event found again as it is now: its calendar, the time, and whether its event repeats.
pub struct Found {
    pub calendar: Calendar,
    pub occurrence: Occurrence,
    pub repeats: bool,
}

/// The time at `slot` of the event `uid` in the calendar `key`, last known to be `when` (where its exception moved it),
/// as it is now, its days read by `here`.
pub fn find(key: &str, uid: &str, slot: events::Slot, when: When, here: &dyn Zone) -> Option<Found> {
    let snapshot = snapshot();
    let calendar = snapshot.calendars.iter().find(|c| c.key == key)?;
    let record = calendar.records.iter().find(|r| r.uid == uid)?;
    let day_of = |slot: events::Slot| match slot {
        events::Slot::Day(day) => day,
        events::Slot::Instant(utc) => values::day_of(zone::wall_of(here, utc)),
        events::Slot::Floating(wall) => values::day_of(wall),
    };
    let shown = day_of(match when {
        When::Days { first, .. } => events::Slot::Day(first),
        When::Timed { start, .. } => events::Slot::Instant(start),
        When::Floating { start, .. } => events::Slot::Floating(start),
    });
    let (first, last) = (day_of(slot).min(shown), day_of(slot).max(shown));
    let range = Range { from: first.plus(-1), to: last.plus(2), here };
    let occurrence = events::expand(record, &calendar.zones, &range).occurrences.into_iter().find(|o| o.slot == slot)?;
    let repeats = record.master.as_ref().is_some_and(|master| master.properties.iter().any(|p| p.name == "RRULE" || p.name == "RDATE"));
    Some(Found { calendar: calendar.clone(), occurrence, repeats })
}

/// The event changed put back as it was `before` the change (its series and exceptions as they were written then).
pub fn undo(before: Before) {
    let put_back = move |calendar: &mut Component| {
        calendar.components.retain(|c| !(c.name == "VEVENT" && c.property("UID").is_some_and(|p| p.value.trim() == before.uid)));
        calendar.components.extend(before.events.iter().cloned());
    };
    if before.calendar != LOCAL {
        let key = before.calendar.clone();
        super::account::change(&key, put_back);
        return;
    }
    change_local(Arc::new(put_back));
}

/// The events of `uid` in `calendar` (its series and exceptions).
fn of_uid(calendar: &Component, uid: &str) -> Vec<Component> {
    calendar.components.iter().filter(|c| c.name == "VEVENT" && c.property("UID").is_some_and(|p| p.value.trim() == uid)).cloned().collect()
}

/// The conflict's copy the last write of the local calendar made, if it made one (taken: told once).
pub fn take_apart() -> Option<String> {
    OWN.lock().unwrap().apart.take()
}

/// Reads the calendars and writes what is changed here, on a thread of its own, `told` after each change to what is
/// shown. The local calendar's file is read again where it changed outside, looked at every `LOOK`.
pub fn start(told: impl Fn() + Send + 'static) {
    {
        let mut own = OWN.lock().unwrap();
        let local = Local::open(Folder { path: crate::settings::config_dir(), apart: crate::update::language().pick("（冲突副本）", " (conflicted copy)") });
        own.shown = local.calendar().clone();
        own.local = Some(local);
        publish_own(&own);
    }
    told();
    let _ = std::thread::Builder::new().name("glance: calendar".into()).spawn(move || loop {
        let (own, _) = WRITE.wait_timeout_while(OWN.lock().unwrap(), LOOK, |own| own.waiting.is_empty()).unwrap();
        let mut own = own;
        if own.waiting.is_empty() {
            // Looked at again: read where it changed outside (and nothing waits to be written over it).
            let changed = own.local.as_mut().is_some_and(Local::refresh);
            if changed {
                own.shown = own.local.as_ref().unwrap().calendar().clone();
                publish_own(&own);
                drop(own);
                told();
            }
            continue;
        }
        let waiting = std::mem::take(&mut own.waiting);
        let mut local = own.local.take().expect("opened by start");
        drop(own);
        let written = local.change(|calendar| {
            for edit in &waiting {
                edit(calendar);
            }
        });
        let mut own = OWN.lock().unwrap();
        if let Ok(Written::Apart(name, _)) = &written {
            own.apart = Some(name.clone());
        }
        if let Err(problem) = &written {
            crate::journal::note(format!("calendar: not written ({problem:?})"));
        }
        // Shown as written (or as the file is now), with what was changed here since.
        own.shown = local.calendar().clone();
        for edit in own.waiting.clone() {
            edit(&mut own.shown);
        }
        own.local = Some(local);
        publish_own(&own);
        drop(own);
        told();
    });
}

const LOOK: std::time::Duration = std::time::Duration::from_secs(20);

/// An occurrence shown: the calendar it is of (its place among the snapshot's), the occurrence, its colour (its own,
/// else its calendar's), and whether it may be changed.
#[derive(Clone, PartialEq, Debug)]
pub struct Shown {
    pub calendar: usize,
    pub occurrence: Occurrence,
    pub colour: u32,
    pub writable: bool,
}

/// What a range of days holds: each day's occurrences (those of whole days first, then by when they begin), and the
/// calendars whose events were not all told (their places: a red dot, why on hover).
#[derive(Clone, PartialEq, Debug)]
pub struct Days {
    pub from: Day,
    pub days: Vec<Vec<Shown>>,
    pub problems: Vec<(usize, events::Problem)>,
    pub cut: Vec<usize>,
}

/// The days from `from` up to `to` of the calendars shown in `snapshot`, as this PC's zone `here` tells them.
pub fn project(snapshot: &Snapshot, from: Day, to: Day, here: &dyn Zone) -> Days {
    let count = (to.number() - from.number()).max(0) as usize;
    let mut days = Days { from, days: vec![Vec::new(); count], problems: Vec::new(), cut: Vec::new() };
    let range = Range { from, to, here };
    for (at, calendar) in snapshot.calendars.iter().enumerate() {
        if !calendar.shown {
            continue;
        }
        for record in calendar.records.iter() {
            let Expanded { occurrences, cut, problem } = events::expand(record, &calendar.zones, &range);
            if let Some(problem) = problem {
                days.problems.push((at, problem));
            }
            if cut && !days.cut.contains(&at) {
                days.cut.push(at);
            }
            for occurrence in occurrences {
                let colour = occurrence.colour.and_then(colour_of).unwrap_or(calendar.colour);
                let writable = calendar.writable && !occurrence.others;
                let shown = Shown { calendar: at, occurrence, colour, writable };
                for n in days_of(&shown.occurrence.when, from, to, here) {
                    days.days[(n.number() - from.number()) as usize].push(shown.clone());
                }
            }
        }
    }
    for day in &mut days.days {
        day.sort_by_key(|s| (!matches!(s.occurrence.when, When::Days { .. }), events::sort_key(&s.occurrence.when, here), s.occurrence.title.clone()));
    }
    days
}

/// The events to be told of (see `remind`): the occurrences of the calendars shown in `snapshot` from the day before
/// `today` up to the day after the next, their times as this PC's zone `here` tells them, and the calendars shown that
/// are not read now (being read, or not to be read).
pub fn comings(snapshot: &Snapshot, today: Day, here: &dyn Zone) -> crate::remind::Events {
    let range = Range { from: today.plus(-1), to: today.plus(3), here };
    let mut found = crate::remind::Events::default();
    for calendar in snapshot.calendars.iter().filter(|calendar| calendar.shown) {
        if matches!(calendar.state, State::Reading | State::Problem(_)) {
            found.unread.push(calendar.key.clone());
            continue;
        }
        for record in calendar.records.iter() {
            for occurrence in events::expand(record, &calendar.zones, &range).occurrences {
                let (start, end, all_day) = match occurrence.when {
                    When::Days { first, end } => (values::wall(first, 0), values::wall(end, 0), true),
                    When::Timed { start, end } => (zone::wall_of(here, start), zone::wall_of(here, end), false),
                    When::Floating { start, end } => (start, end, false),
                };
                let key = crate::remind::event_key(&calendar.key, &occurrence.uid, start);
                found.comings.push(crate::remind::Coming { key, title: occurrence.title, place: occurrence.place, meeting: occurrence.meeting, start, end, all_day });
            }
        }
    }
    found
}

/// The days from `from` up to `to` that `when` is on: those it touches (one ending at a midnight is not on the day
/// after it), as this PC's zone tells its days.
pub fn days_of(when: &When, from: Day, to: Day, here: &dyn Zone) -> Vec<Day> {
    let midnight = |day: Day| zone::instant(here, values::wall(day, 0));
    let on = |day: Day| -> bool {
        match *when {
            When::Days { first, end } => first <= day && day < end,
            When::Timed { start, end } => {
                let (open, close) = (midnight(day), midnight(day.plus(1)));
                if start == end {
                    open <= start && start < close
                } else {
                    start < close && end > open
                }
            }
            When::Floating { start, end } => {
                let (open, close) = (values::wall(day, 0), values::wall(day.plus(1), 0));
                if start == end {
                    open <= start && start < close
                } else {
                    start < close && end > open
                }
            }
        }
    };
    (from.number()..to.number()).map(Day::from_number).filter(|&day| on(day)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::ics;

    fn calendar(key: &str, text: &str) -> Calendar {
        let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{text}END:VCALENDAR\r\n");
        Calendar::of(key, key, 0x123456, Kind::Subscription, false, &ics::read(text.as_bytes()).unwrap()[0], State::Ready)
    }

    fn day(y: i32, m: u32, d: u32) -> Day {
        Day::of(y, m, d).unwrap()
    }

    #[test]
    fn each_day_holds_what_touches_it_days_first() {
        let snapshot = Snapshot {
            calendars: vec![
                calendar("a", "BEGIN:VEVENT\r\nUID:late\r\nSUMMARY:Late\r\nDTSTART:20261201T150000Z\r\nDTEND:20261201T170000Z\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:trip\r\nSUMMARY:Trip\r\nDTSTART;VALUE=DATE:20261201\r\nDTEND;VALUE=DATE:20261203\r\nX-GLANCE-COLOR:11\r\nEND:VEVENT\r\n"),
                calendar("b", "BEGIN:VEVENT\r\nUID:early\r\nSUMMARY:Early\r\nDTSTART:20261201T000000Z\r\nDTEND:20261201T010000Z\r\nEND:VEVENT\r\n"),
            ],
            generation: 1,
        };
        // Here +8: Late is 23:00 on the 1st to 01:00 on the 2nd, Early 08:00 on the 1st.
        let here = zone::Changes::fixed(8 * 3600);
        let days = project(&snapshot, day(2026, 12, 1), day(2026, 12, 4), &here);
        let titles = |n: usize| days.days[n].iter().map(|s| s.occurrence.title.as_str()).collect::<Vec<_>>();
        assert_eq!(titles(0), ["Trip", "Early", "Late"]);
        assert_eq!(titles(1), ["Trip", "Late"]);
        assert!(titles(2).is_empty());
        // Its own colour, else its calendar's.
        assert_eq!(days.days[0][0].colour, 0xff7b70);
        assert_eq!(days.days[0][1].colour, 0x123456);
        assert_eq!(days.days[0][1].calendar, 1);
    }

    #[test]
    fn events_to_be_told_of_are_those_of_calendars_shown_and_read_near_today_in_this_pc_s_time() {
        let meet = "BEGIN:VEVENT\r\nUID:meet\r\nSUMMARY:Review\r\nDTSTART:20261201T060000Z\r\nDTEND:20261201T070000Z\r\nLOCATION:https://meet.google.com/abc-defg-hij\r\nEND:VEVENT\r\n";
        let trip = "BEGIN:VEVENT\r\nUID:trip\r\nSUMMARY:Trip\r\nDTSTART;VALUE=DATE:20261202\r\nDTEND;VALUE=DATE:20261204\r\nEND:VEVENT\r\n";
        let far = "BEGIN:VEVENT\r\nUID:far\r\nSUMMARY:Far\r\nDTSTART:20261210T060000Z\r\nEND:VEVENT\r\n";
        let weekly = "BEGIN:VEVENT\r\nUID:gym\r\nSUMMARY:Gym\r\nDTSTART:20261124T190000\r\nDTEND:20261124T200000\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\n";
        let mut hidden = calendar("h", meet);
        hidden.shown = false;
        let mut reading = calendar("r", meet);
        reading.state = State::Reading;
        let snapshot = Snapshot { calendars: vec![calendar("a", &format!("{meet}{trip}{far}")), calendar("b", weekly), hidden, reading], generation: 1 };
        // Here +8: the review is 14:00 to 15:00 on the 1st.
        let here = zone::Changes::fixed(8 * 3600);
        let found = comings(&snapshot, day(2026, 12, 1), &here);
        let review = found.comings.iter().find(|c| c.title == "Review").unwrap();
        assert_eq!((review.start, review.end, review.all_day), (values::wall(day(2026, 12, 1), 14 * 3600), values::wall(day(2026, 12, 1), 15 * 3600), false));
        assert_eq!(review.meeting.as_ref().map(|m| m.service), Some(crate::calendar::meeting::Service::Meet));
        assert_eq!(review.key, crate::remind::event_key("a", "meet", review.start));
        let trip = found.comings.iter().find(|c| c.title == "Trip").unwrap();
        assert_eq!((trip.start, trip.end, trip.all_day), (values::wall(day(2026, 12, 2), 0), values::wall(day(2026, 12, 4), 0), true));
        // A floating one each day, from the day before today up to the day after tomorrow, at 19:00 wherever the PC is.
        let gyms: Vec<_> = found.comings.iter().filter(|c| c.title == "Gym").map(|c| c.start).collect();
        assert_eq!(gyms, (-1..3).map(|n| values::wall(day(2026, 12, 1).plus(n), 19 * 3600)).collect::<Vec<_>>());
        assert!(found.comings.iter().all(|c| c.title != "Far"));
        assert_eq!(found.comings.iter().filter(|c| c.title == "Review").count(), 1, "a hidden calendar's not told of");
        assert_eq!(found.unread, vec!["r".to_string()]);
    }

    #[test]
    fn a_calendar_hidden_shows_nothing_and_problems_are_told() {
        let mut hidden = calendar("a", "BEGIN:VEVENT\r\nUID:x\r\nDTSTART:20261201T010000Z\r\nEND:VEVENT\r\n");
        hidden.shown = false;
        let troubled = calendar("b", "BEGIN:VEVENT\r\nUID:z\r\nDTSTART;TZID=Nowhere/Never:20261201T090000\r\nEND:VEVENT\r\n");
        let snapshot = Snapshot { calendars: vec![hidden, troubled], generation: 1 };
        let here = zone::Changes::fixed(0);
        let days = project(&snapshot, day(2026, 12, 1), day(2026, 12, 2), &here);
        assert!(days.days[0].is_empty());
        assert_eq!(days.problems, vec![(1, events::Problem::Zone("Nowhere/Never".into()))]);
    }

    #[test]
    fn new_events_go_to_the_calendar_chosen_where_it_may_be_written_and_is_shown() {
        let own = |key: &str, writable: bool, shown: bool| Calendar { writable, shown, ..calendar(key, "") };
        let snapshot = |calendars| Snapshot { calendars, generation: 1 };
        let all = snapshot(vec![own("subscribed", false, true), own(LOCAL, true, true), own("google:a", true, true)]);
        assert_eq!(home_of(&all, None).unwrap().key, LOCAL);
        assert_eq!(home_of(&all, Some("google:a")).unwrap().key, "google:a");
        // One that may not be written, or is gone: the local one.
        assert_eq!(home_of(&all, Some("subscribed")).unwrap().key, LOCAL);
        assert_eq!(home_of(&all, Some("outlook:b")).unwrap().key, LOCAL);
        // Hidden: not chosen. The local one hidden: the first that may be written.
        let hidden = snapshot(vec![own(LOCAL, true, false), own("google:a", true, false), own("outlook:b", true, true)]);
        assert_eq!(home_of(&hidden, Some("google:a")).unwrap().key, "outlook:b");
        assert!(home_of(&snapshot(vec![own(LOCAL, true, false)]), None).is_none());
    }
}
