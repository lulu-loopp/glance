//! Reminders of to-dos and events: each to-do not done that has a day is told of once, by a notification of Windows'
//! (see `toast`), while Glance runs. One with a time of day is told of so many minutes before it (`Settings::todo_lead`),
//! one of the whole day at a time of its day (`Settings::todo_day_at`, 09:00 till the user chooses another). Each
//! event of the calendars shown is told of so many minutes before it begins (`Settings::event_lead`, none: not told),
//! one of whole days at that time of its first day where those are told of (`Settings::event_all_day`). A meeting's
//! notification joins it first.
//!
//! What is told of is kept by the to-do as written (its words and its day and time: see `key`), so that a to-do whose
//! time is changed is told of again at its new time, and one ticked has its notification taken back. A notification
//! may tick its to-do, or tell of it again later (in ten minutes, an hour, or the next day); a press on it opens the
//! workbench where the to-dos are.
//!
//! Glance may not have been watching as a to-do came due: the PC asleep, or Glance not running. What came due
//! meanwhile is told of as Glance watches again, that of today alone (not what came due days before), several together
//! in one notification, to-dos and events alike (an event over already is not told of). A to-do or an event whose time
//! had gone by already as it was written, Glance watching, is not told of as missed: where its time is still to come,
//! it is told of then (its reminder's time gone, its own not).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::calendar::meeting::Meeting;
use crate::todo::{Day, Due, Item, Standing};

/// A moment as this PC's clock has it: seconds from 1970-01-01 00:00 in its own time (its time zone's, whatever it
/// is): to-dos are written in the PC's own time, and so are compared with it.
pub type Local = i64;

const DAY: Local = 86_400;

/// How late a reminder may be told of and still be told as it comes (s): beyond that, it was missed.
const LATE: Local = 120;

/// When to-dos and events are told of, as the settings have it: how many minutes before its time a to-do with a time
/// of day, when on its day one of the whole day (and an event of whole days, where those are told of), how many
/// minutes before it begins an event with times (none: not told of).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rules {
    pub lead: u32,
    pub day_at: (u32, u32),
    pub event_lead: Option<u32>,
    pub event_all_day: bool,
}

impl Rules {
    /// When `due` is told of.
    pub fn told_at(self, due: Due) -> Local {
        match due.time {
            Some(time) => at(due.day, time) - Local::from(self.lead) * 60,
            None => at(due.day, self.day_at),
        }
    }

    /// When `event` is told of: none, where it is not.
    pub fn event_told_at(self, event: &Coming) -> Option<Local> {
        match event.all_day {
            true => self.event_all_day.then(|| at(day_of(event.start), self.day_at)),
            false => self.event_lead.map(|lead| event.start - Local::from(lead) * 60),
        }
    }
}

/// The moment `time` (hour, minute) of `day` begins.
pub fn at(day: Day, (hour, minute): (u32, u32)) -> Local {
    day.number() * DAY + Local::from(hour) * 3600 + Local::from(minute) * 60
}

/// The day of the moment `now`.
pub fn day_of(now: Local) -> Day {
    Day::from_number(now.div_euclid(DAY))
}

/// When a to-do is due: the beginning of its day, where it is of the whole day.
fn due_at(due: Due) -> Local {
    at(due.day, due.time.unwrap_or((0, 0)))
}

/// A to-do as it is told of, and what is kept of it: its words and when it is due, as the note writes them. None,
/// where it has no day.
pub fn key(item: &Item) -> Option<String> {
    item.due.map(|due| format!("{} @{}", item.text, due.written()))
}

/// An occurrence of an event as it is told of: what it is kept by (see `event_key`), its title, its place, its meeting,
/// when it begins and ends (as this PC's clock has it), and whether it is of whole days.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Coming {
    pub key: String,
    pub title: String,
    pub place: String,
    pub meeting: Option<Meeting>,
    pub start: Local,
    pub end: Local,
    pub all_day: bool,
}

/// What an occurrence of the event `uid` of the calendar `calendar` beginning at `start` is kept by: its calendar's key
/// first, its length before it (so that any key and UID are told apart), and its start last, so that one moved is told
/// of again at its new time.
pub fn event_key(calendar: &str, uid: &str, start: Local) -> String {
    format!("{}:{calendar}{uid}@{start}", calendar.len())
}

/// The calendar an occurrence kept by `key` (see `event_key`) is of.
fn calendar_of(key: &str) -> Option<&str> {
    let (length, rest) = key.split_once(':')?;
    rest.get(..length.parse::<usize>().ok()?)
}

/// Whether what is `unread` (see `Events::unread`) is, or holds, the calendar `calendar`.
fn covers(unread: &str, calendar: &str) -> bool {
    calendar.strip_prefix(unread).is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

/// The events to be told of: the occurrences of the calendars shown, from the day before today to the day after
/// tomorrow, and the calendars not read now (their occurrences told of no more are not taken as gone, nor are those
/// told of forgotten). An account not read is named for all its calendars, whose keys begin with its own and a colon.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Events {
    pub comings: Vec<Coming>,
    pub unread: Vec<String>,
    /// Those whose occurrences are as they were read last, for they cannot be read now: told of as any, and what else they have
    /// come due by the time they are read again told of then.
    pub was: Vec<String>,
}

/// What is kept between one look at the to-dos and events and the next, and from one run of Glance to the next: the
/// to-dos told of (by `key`), those to be told of again later and when, when Glance last looked, and those the
/// notification of several missed together tells of. The same of events (by `event_key`).
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub told: BTreeSet<String>,
    pub later: BTreeMap<String, Local>,
    pub last: Option<Local>,
    pub missed: Vec<String>,
    pub event_told: BTreeSet<String>,
    pub event_later: BTreeMap<String, Local>,
    pub missed_events: Vec<String>,
    /// When the to-dos were last read as Glance looked: what came due since is told of once they are again. None: they were
    /// whenever it looked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todos_read: Option<Local>,
    /// The same of the calendars not read now, by their keys (see `Events::unread` and `was`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub events_read: BTreeMap<String, Local>,
    /// Those of them that were not to be read at all, not even as they were read last.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub events_unread: BTreeSet<String>,
    /// The to-dos and events looked at as they were read last, by their keys, since they were read, and when each was last: what
    /// of them was not told of by then is not once they are read again.
    #[serde(skip)]
    pub looked: BTreeMap<String, Local>,
    #[serde(skip)]
    pub events_looked: BTreeMap<String, Local>,
}

impl Kept {
    /// Whether what is told, or is to be told later, is as it `was`, whenever Glance last looked.
    pub fn tells_as(&self, was: &Kept) -> bool {
        self == &Kept { last: self.last, todos_read: self.todos_read, looked: self.looked.clone(), events_looked: self.events_looked.clone(), ..was.clone() }
    }
}

/// The to-dos as they are looked at.
#[derive(Clone, Copy, Debug)]
pub enum Todos<'a> {
    /// The user has them not told of: what comes due meanwhile is not told of as missed once they are again.
    Off,
    /// They cannot be read now.
    Unread,
    /// The notes' folder is not there: its drive is taken out, or none is made yet.
    Away,
    Known(&'a [Item]),
    /// As they were read last (see `Standing::Was`).
    Was(&'a [Item]),
}

impl<'a> Todos<'a> {
    /// As they are known (`standing`), `items` those they are then, `on` where they are to be told of.
    pub fn of(on: bool, standing: &Standing, items: &'a [Item]) -> Todos<'a> {
        match standing {
            _ if !on => Todos::Off,
            Standing::Unread => Todos::Unread,
            Standing::Away => Todos::Away,
            Standing::Known(_) => Todos::Known(items),
            Standing::Was(_) => Todos::Was(items),
        }
    }
}

/// A to-do to be told of: by its `key`, as it is now.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Tell {
    pub key: String,
    pub item: Item,
}

/// A notification to be shown: of one to-do, of one event, or of several to-dos and events whose reminders were
/// missed together.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Notice {
    One(Tell),
    Event(Coming),
    Missed(Vec<Tell>, Vec<Coming>),
}

/// What looking at the to-dos and events at `now` found: the notifications to show. The keys of the to-dos told of
/// before that are told of no more (done, taken out, or changed), and of the events (taken out, moved, or put out of
/// sight), whose notifications are taken back. When to look next for something due (none: nothing is). And, where
/// some of those the notification of several missed together tells of are told of no more, those of them left (none
/// left: it is taken back).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Looked {
    pub notices: Vec<Notice>,
    pub gone: Vec<String>,
    pub gone_events: Vec<String>,
    pub next: Option<Local>,
    pub missed_left: Option<(Vec<Tell>, Vec<Coming>)>,
}

/// When a thing is told of: when its reminder is, when it is itself (a to-do's time or day, an event's start), whether
/// that is a time of day, and when it is over (a to-do never is).
struct Timing {
    reminder: Local,
    own: Local,
    timed: bool,
    over: Option<Local>,
}

/// What looking at things of one kind found: those told of as they come and those whose reminders were missed (by
/// their keys), the keys of those told of before that are told of no more, when to look next, and those there now.
struct Found<T> {
    on_time: Vec<(String, T)>,
    missed: Vec<(String, T)>,
    gone: Vec<String>,
    next: Option<Local>,
    live: BTreeMap<String, T>,
}

/// Things of one kind (`things`, each by its key, as it is told of, and itself) looked at `now`, Glance having looked
/// at them last at `last` (by their keys), `told` those told of, `later` those to be told of again later: each told of once, as it comes (see
/// the module's words). Those told of that are not among them are gone but where `kept` keeps them.
fn found<T: Clone>(things: Vec<(String, Timing, T)>, told: &mut BTreeSet<String>, later: &mut BTreeMap<String, Local>, kept: impl Fn(&str) -> bool, last: impl Fn(&str) -> Local, now: Local) -> Found<T> {
    let today = now.div_euclid(DAY);
    let mut found = Found { on_time: Vec::new(), missed: Vec::new(), gone: Vec::new(), next: None, live: BTreeMap::new() };
    let sooner = |next: &mut Option<Local>, at: Local| *next = Some(next.map_or(at, |next: Local| next.min(at)));
    for (key, timing, thing) in things {
        if found.live.insert(key.clone(), thing.clone()).is_some() {
            continue;
        }
        if let Some(&again) = later.get(&key) {
            if again <= now {
                later.remove(&key);
                told.insert(key.clone());
                found.on_time.push((key, thing));
            } else {
                sooner(&mut found.next, again);
            }
            continue;
        }
        if told.contains(&key) {
            continue;
        }
        let last = last(&key);
        // Its reminder's time, where it came since Glance last looked; else its own, where that is still to come then.
        let when = if timing.reminder > last {
            Some(timing.reminder)
        } else if timing.timed && timing.own > last {
            Some(timing.own)
        } else {
            None
        };
        match when {
            // Both gone by while Glance looked (written after its time, or its reminder's time moved back past now):
            // not told of, nor kept as told, so that one moved on again past now is told of then.
            None => {}
            Some(when) if when > now => sooner(&mut found.next, when),
            Some(when) => {
                told.insert(key.clone());
                if now - when <= LATE {
                    found.on_time.push((key, thing));
                } else if (when.div_euclid(DAY) == today || timing.own.div_euclid(DAY) == today) && timing.over.is_none_or(|over| now < over) {
                    found.missed.push((key, thing));
                }
            }
        }
    }
    let live = |key: &String| found.live.contains_key(key) || kept(key);
    found.gone = told.iter().chain(later.keys()).filter(|key| !live(key)).cloned().collect::<BTreeSet<_>>().into_iter().collect();
    told.retain(|key| live(key));
    later.retain(|key, _| live(key));
    found
}

/// The to-dos `items` and the events `events` looked at `now`, as `rules` tell them, `kept` as told: each to-do not
/// done with a day, and each event, told of once, as it comes due (see the module's words). Those to be told of again
/// later, as that comes. What is kept is changed as they are told of. Those not to be read now, or not to be told of (events:
/// none): nothing of them told of, and nothing of what is kept of them forgotten, those to be told of again later told of
/// once they are read again, as they come then. What came due while they could not be read is told of then too, as what came
/// while Glance was not watching.
pub fn look(todos: Todos, events: Option<&Events>, kept: &mut Kept, now: Local, rules: Rules) -> Looked {
    let today = now.div_euclid(DAY);
    // (Never looked before: what came due today, from its beginning.)
    let last = kept.last.unwrap_or(today * DAY - 1);
    let todos_last = kept.todos_read.unwrap_or(last);
    kept.todos_read = match todos {
        Todos::Known(_) => Some(now),
        Todos::Off => kept.todos_read.map(|_| now),
        Todos::Unread | Todos::Was(_) => Some(todos_last),
        // (Never read, there are none: the first are told of as those written while Glance watches.)
        Todos::Away => kept.todos_read,
    };
    let is_off = matches!(todos, Todos::Off);
    let (items, was) = match todos {
        Todos::Known(items) => (Some(items), false),
        Todos::Was(items) => (Some(items), true),
        _ => (None, false),
    };
    let looked_at = std::mem::take(&mut kept.looked);
    let todos = items.map(|items| {
        let things = items.iter().filter(|item| !item.done).filter_map(|item| {
            let (key, due) = (key(item)?, item.due?);
            Some((key, Timing { reminder: rules.told_at(due), own: due_at(due), timed: due.time.is_some(), over: None }, item.clone()))
        });
        found(things.collect(), &mut kept.told, &mut kept.later, |_| false, |key| looked_at.get(key).copied().unwrap_or(if was { last } else { todos_last }), now)
    });
    kept.looked = match &todos {
        // (Not to be told of, they are not missed.)
        None if is_off => BTreeMap::new(),
        Some(todos) if was => looked_at.into_iter().chain(todos.live.keys().map(|key| (key.clone(), now))).collect(),
        Some(_) => BTreeMap::new(),
        None => looked_at,
    };
    let events = events.map(|events| {
        let things = events.comings.iter().filter_map(|coming| {
            let reminder = rules.event_told_at(coming)?;
            Some((coming.key.clone(), Timing { reminder, own: coming.start, timed: !coming.all_day, over: Some(coming.end) }, coming.clone()))
        });
        let unread = |key: &str| calendar_of(key).is_some_and(|calendar| events.unread.iter().any(|unread| covers(unread, calendar)));
        let read = std::mem::take(&mut kept.events_read);
        let read_last = |of: &dyn Fn(&str) -> bool| read.iter().filter(|(unread, _)| of(unread)).map(|(_, at)| *at).min().unwrap_or(last);
        kept.events_read = events.unread.iter().chain(&events.was).map(|one| (one.clone(), read_last(&|was| covers(was, one) || covers(one, was)))).collect();
        let looked_at = std::mem::take(&mut kept.events_looked);
        let of_was = |key: &str| calendar_of(key).is_some_and(|calendar| events.was.iter().any(|was| covers(was, calendar)));
        // (One as it was read last holds what it held as it was looked at last, and what was written here since. Not so where it was
        // not to be read at all then: all of it is looked at for the first time.)
        let unread_then = std::mem::take(&mut kept.events_unread);
        kept.events_unread = events.unread.iter().cloned().collect();
        let first = |key: &str| !of_was(key) || calendar_of(key).is_some_and(|calendar| unread_then.iter().any(|unread| covers(unread, calendar)));
        let last = |key: &str| looked_at.get(key).copied().unwrap_or_else(|| calendar_of(key).filter(|_| first(key)).map_or(last, |calendar| read_last(&|was| covers(was, calendar))));
        let found = found(things.collect(), &mut kept.event_told, &mut kept.event_later, unread, last, now);
        kept.events_looked = looked_at.iter().filter(|(key, _)| unread(key) || of_was(key)).map(|(key, at)| (key.clone(), *at)).chain(found.live.keys().filter(|key| of_was(key)).map(|key| (key.clone(), now))).collect();
        found
    });
    if events.is_none() {
        kept.events_read.clear();
        kept.events_unread.clear();
        kept.events_looked.clear();
    }
    kept.last = Some(now);
    let mut looked = Looked::default();
    let tell = |(key, item): (String, Item)| Tell { key, item };
    let (mut missed_todos, mut missed_events) = (Vec::new(), Vec::new());
    if let Some(todos) = &todos {
        looked.gone = todos.gone.clone();
        looked.next = todos.next;
        looked.notices.extend(todos.on_time.iter().cloned().map(tell).map(Notice::One));
        missed_todos = todos.missed.iter().cloned().map(tell).collect();
    }
    if let Some(events) = &events {
        looked.gone_events = events.gone.clone();
        looked.next = match (looked.next, events.next) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        looked.notices.extend(events.on_time.iter().map(|(_, coming)| Notice::Event(coming.clone())));
        missed_events = events.missed.iter().map(|(_, coming)| coming.clone()).collect();
    }
    // The notification of several missed together, some of them told of no more: of those left (where both kinds it
    // tells of are read now).
    let todos_gone = kept.missed.iter().any(|key| todos.as_ref().is_some_and(|todos| !todos.live.contains_key(key)));
    let events_gone = kept.missed_events.iter().any(|key| events.as_ref().is_some_and(|events| !events.live.contains_key(key)));
    let readable = (kept.missed.is_empty() || todos.is_some()) && (kept.missed_events.is_empty() || events.is_some());
    if (todos_gone || events_gone) && readable {
        let left_todos: Vec<Tell> = kept.missed.iter().filter_map(|key| Some(Tell { key: key.clone(), item: todos.as_ref()?.live.get(key)?.clone() })).collect();
        let left_events: Vec<Coming> = kept.missed_events.iter().filter_map(|key| events.as_ref()?.live.get(key).cloned()).collect();
        kept.missed = left_todos.iter().map(|tell| tell.key.clone()).collect();
        kept.missed_events = left_events.iter().map(|coming| coming.key.clone()).collect();
        looked.missed_left = Some((left_todos, left_events));
    }
    match (missed_todos.len(), missed_events.len()) {
        (0, 0) => {}
        (1, 0) => looked.notices.push(Notice::One(missed_todos.remove(0))),
        (0, 1) => looked.notices.push(Notice::Event(missed_events.remove(0))),
        _ => {
            // (In its place: as Windows shows one notification by its tag.)
            kept.missed = missed_todos.iter().map(|tell| tell.key.clone()).collect();
            kept.missed_events = missed_events.iter().map(|coming| coming.key.clone()).collect();
            looked.missed_left = None;
            looked.notices.push(Notice::Missed(missed_todos, missed_events));
        }
    }
    looked
}

/// When a to-do is told of again, asked from its notification.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Later {
    Minutes(u32),
    /// The next day: at this time, or (one of the whole day) when its reminder is told.
    Tomorrow,
}

impl Later {
    /// As a notification's choice names it (see `toast`).
    pub fn named(name: &str) -> Option<Later> {
        match name {
            "tomorrow" => Some(Later::Tomorrow),
            minutes => minutes.parse().ok().filter(|minutes| (1..=24 * 60).contains(minutes)).map(Later::Minutes),
        }
    }
}

/// The to-do `key` (of `item`) told of again `later`, from `now`.
pub fn tell_later(kept: &mut Kept, key: &str, item: &Item, later: Later, now: Local, rules: Rules) {
    let again = match (later, item.due) {
        (Later::Minutes(minutes), _) => now + Local::from(minutes) * 60,
        (Later::Tomorrow, Some(Due { time: None, .. })) => at(day_of(now).plus(1), rules.day_at),
        (Later::Tomorrow, _) => now + DAY,
    };
    kept.later.insert(key.to_string(), again);
}

/// The event kept by `key` told of again in `minutes`, from `now`.
pub fn tell_event_later(kept: &mut Kept, key: &str, minutes: u32, now: Local) {
    kept.event_later.insert(key.to_string(), now + Local::from(minutes) * 60);
}

/// What a notification of `notice` says at `now`: its title, and the line under it.
pub fn says(notice: &Notice, now: Local, zh: bool) -> (String, String) {
    let today = day_of(now);
    let pick = |zh_said: String, en: String| if zh { zh_said } else { en };
    match notice {
        Notice::One(tell) => {
            let Some(due) = tell.item.due else { return (tell.item.text.clone(), String::new()) };
            let label = due.label(today, zh);
            let when = match due.time {
                None => pick("全天".into(), "All day".into()),
                Some(_) => {
                    let left = due_at(due) - now;
                    if left >= 60 {
                        let minutes = (left + 59) / 60;
                        let (hours, minutes) = (minutes / 60, minutes % 60);
                        match (hours, minutes) {
                            (0, minutes) => pick(format!("还有 {minutes} 分钟"), format!("In {minutes} min")),
                            (hours, 0) => pick(format!("还有 {hours} 小时"), format!("In {hours} h")),
                            (hours, minutes) => pick(format!("还有 {hours} 小时 {minutes} 分钟"), format!("In {hours} h {minutes} min")),
                        }
                    } else if left > -60 {
                        pick("现在".into(), "Now".into())
                    } else {
                        pick("已过时间".into(), "Overdue".into())
                    }
                }
            };
            (tell.item.text.clone(), format!("{label} · {when}"))
        }
        Notice::Event(coming) => {
            let when = match coming.all_day {
                true => pick("全天".into(), "All day".into()),
                false => {
                    let left = coming.start - now;
                    if left >= 60 {
                        let minutes = (left + 59) / 60;
                        let (hours, minutes) = (minutes / 60, minutes % 60);
                        match (hours, minutes) {
                            (0, minutes) => pick(format!("{minutes} 分钟后开始"), format!("Starts in {minutes} min")),
                            (hours, 0) => pick(format!("{hours} 小时后开始"), format!("Starts in {hours} h")),
                            (hours, minutes) => pick(format!("{hours} 小时 {minutes} 分钟后开始"), format!("Starts in {hours} h {minutes} min")),
                        }
                    } else if left > -60 {
                        pick("现在开始".into(), "Starting now".into())
                    } else {
                        pick("已开始".into(), "Started".into())
                    }
                }
            };
            // Where it is: the meeting's service, else its place.
            let place = coming.meeting.as_ref().map_or(coming.place.as_str(), |meeting| meeting.service.name(zh));
            let line = if place.is_empty() { when } else { format!("{when} · {place}") };
            (event_named(coming, zh), line)
        }
        Notice::Missed(tells, comings) => {
            let count = tells.len() + comings.len();
            let all_past = tells.iter().all(|tell| tell.item.due.is_some_and(|due| due.time.is_none() || due_at(due) <= now));
            let title = match (comings.is_empty(), tells.is_empty(), all_past) {
                (true, _, true) => pick(format!("今天有 {count} 项待办已过时间"), format!("{count} to-dos today are past their time")),
                (true, _, false) => pick(format!("错过了 {count} 项待办的提醒"), format!("{count} to-do reminders were missed")),
                (false, true, _) => pick(format!("错过了 {count} 项日程的提醒"), format!("{count} event reminders were missed")),
                (false, false, _) => pick(format!("错过了 {count} 项提醒"), format!("{count} reminders were missed")),
            };
            let names: Vec<String> = tells.iter().map(|tell| tell.item.text.clone()).chain(comings.iter().map(|coming| event_named(coming, zh))).collect();
            (title, names.join(if zh { "、" } else { ", " }))
        }
    }
}

/// An event as a notification names it: its title, after the time it begins where it begins at a time of day.
fn event_named(coming: &Coming, zh: bool) -> String {
    let title = if coming.title.is_empty() { if zh { "（无标题）" } else { "(No title)" } } else { coming.title.as_str() };
    match coming.all_day {
        true => title.to_string(),
        false => {
            let minutes = coming.start.rem_euclid(DAY) / 60;
            format!("{:02}:{:02} {title}", minutes / 60, minutes % 60)
        }
    }
}

/// Now, as this PC's clock has it (see `Local`).
#[cfg(windows)]
pub fn now() -> Local {
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let Some(day) = Day::of(now.wYear as i32, now.wMonth as u32, now.wDay as u32) else { return 0 };
    at(day, (now.wHour as u32, now.wMinute as u32)) + Local::from(now.wSecond)
}

/// The group Glance's notifications of to-dos are in, and the tag of the one of those whose reminders were missed (of
/// to-dos and events alike). The group those of events are in.
#[cfg(windows)]
const GROUP: &str = "todo";
#[cfg(windows)]
const MISSED: &str = "missed";
#[cfg(windows)]
const EVENTS: &str = "event";

/// How many minutes later an event's notification tells of it again, asked.
const EVENT_LATER: u32 = 10;

/// The tag of the notification of the to-do or event `key`: no longer than Windows takes.
#[cfg(windows)]
fn tag(key: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// The notification of `notice` at `now`, as XML: of one to-do, a choice of when to tell of it again, a button that
/// does, one that ticks it (the notification itself opening the to-dos), staying till it is answered. Of one event, a
/// meeting's button that joins it (its link opened as Windows opens links) first, one that tells of it again in ten
/// minutes, and one that puts it away where it is no meeting (the notification itself opening the calendar on its
/// day), staying till it is answered. Of several missed, a button that opens where they are.
#[cfg(windows)]
fn xml(notice: &Notice, now: Local, rules: Rules, zh: bool) -> String {
    use crate::toast::escaped;
    let (title, line) = says(notice, now, zh);
    let pick = |zh_said: &str, en: &str| escaped(if zh { zh_said } else { en });
    let text = format!(r#"<visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>"#, escaped(&title), escaped(&line));
    match notice {
        Notice::One(tell) => {
            let key = escaped(&tell.key);
            let tomorrow = match tell.item.due.and_then(|due| due.time) {
                Some(_) => pick("明天这个时间", "This time tomorrow"),
                None => {
                    let (hour, minute) = rules.day_at;
                    escaped(&format!("{} {hour:02}:{minute:02}", if zh { "明天" } else { "Tomorrow" }))
                }
            };
            format!(
                r#"<toast launch="open:{key}" activationType="foreground" scenario="reminder">{text}<actions><input id="later" type="selection" defaultInput="10"><selection id="10" content="{}"/><selection id="60" content="{}"/><selection id="tomorrow" content="{tomorrow}"/></input><action content="{}" arguments="later:{key}" activationType="background"/><action content="{}" arguments="done:{key}" activationType="background"/></actions></toast>"#,
                pick("10 分钟后", "In 10 minutes"),
                pick("1 小时后", "In 1 hour"),
                pick("稍后提醒", "Remind me later"),
                pick("完成", "Done"),
            )
        }
        Notice::Event(coming) => {
            let key = escaped(&coming.key);
            let later = format!(r#"<action content="{}" arguments="event-later:{key}" activationType="background"/>"#, pick("10 分钟后提醒", "Remind me in 10 minutes"));
            let actions = match &coming.meeting {
                Some(meeting) => format!(r#"<action content="{}" arguments="{}" activationType="protocol"/>{later}"#, pick("加入会议", "Join meeting"), escaped(&meeting.url)),
                None => format!(r#"{later}<action content="{}" arguments="dismiss" activationType="system"/>"#, pick("关闭", "Dismiss")),
            };
            format!(r#"<toast launch="day:{}" activationType="foreground" scenario="reminder">{text}<actions>{actions}</actions></toast>"#, day_written(day_of(coming.start)))
        }
        Notice::Missed(tells, comings) => {
            let (launch, button) = match (tells.is_empty(), comings.is_empty()) {
                (false, true) => ("open:".to_string(), pick("打开待办", "Open to-dos")),
                (true, false) => (format!("day:{}", day_written(day_of(now))), pick("打开日历", "Open calendar")),
                _ => ("open:".to_string(), pick("打开工作台", "Open workbench")),
            };
            format!(r#"<toast launch="{launch}" activationType="foreground">{text}<actions><action content="{button}" arguments="{launch}" activationType="foreground"/></actions></toast>"#)
        }
    }
}

/// `day` as a notification's arguments name it (see `act`).
#[cfg(windows)]
fn day_written(day: Day) -> String {
    Due { day, time: None }.written()
}

/// What was pressed on Glance's notifications, waiting to be done, and woken for as it is.
#[cfg(windows)]
static ASKED: std::sync::Mutex<Vec<crate::toast::Asked>> = std::sync::Mutex::new(Vec::new());
#[cfg(windows)]
static WAKE: std::sync::Condvar = std::sync::Condvar::new();

/// What is kept (see `Kept`) is in this file, where Glance keeps what it can make again.
#[cfg(windows)]
pub const KEPT: &str = "reminders.json";

/// The to-dos and events looked at as Glance runs, every ten seconds, and told of as they come due (see `look`). What
/// is pressed on their notifications done. On a thread of its own, which answers Windows for the notifications (see
/// `toast`).
#[cfg(windows)]
pub fn start() {
    let _ = std::thread::Builder::new().name("glance: reminders".into()).spawn(|| {
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        if let Err(error) = crate::toast::register(|asked| {
            ASKED.lock().unwrap().push(asked);
            WAKE.notify_one();
        }) {
            crate::journal::note(format!("reminders: not named to Windows for notifications ({error})"));
        }
        let folder = crate::settings::local_dir();
        // (Not to be read now, it is waited for: begun without it, what was put off would be lost, and what was told, told again.)
        let mut kept = crate::kept::waited(|| kept_in(&folder), |error| crate::journal::note(format!("reminders: what was kept cannot be read now ({error})")));
        let mut saved = (kept.clone(), std::time::Instant::now());
        // (The events to be told of, made again as the calendars or the day change.)
        let mut events: Option<((u64, Day), Events)> = None;
        // (Not written: told in the journal once, till it is written again.)
        let mut unwritten = false;
        loop {
            // (What was pressed on a to-do's is done once they are read: pressed as Windows started Glance for it, it came first.)
            let known = || crate::todo::standing() != Standing::Unread;
            let of_todo = |asked: &crate::toast::Asked| matches!(asked.args.split(':').next(), Some("done" | "later"));
            let asked = {
                let waiting = ASKED.lock().unwrap();
                let (mut waiting, _) = WAKE.wait_timeout_while(waiting, std::time::Duration::from_secs(10), |asked| asked.iter().all(of_todo) && (asked.is_empty() || !known())).unwrap();
                let known = known();
                let (now, later) = std::mem::take(&mut *waiting).into_iter().partition(|asked| known || !of_todo(asked));
                *waiting = later;
                let now: Vec<crate::toast::Asked> = now;
                now
            };
            let (on, rules, zh) = {
                let settings = crate::app().settings.lock().unwrap();
                let day_at = crate::todo::clock(&settings.todo_day_at).unwrap_or((9, 0));
                let rules = Rules { lead: settings.todo_lead, day_at, event_lead: settings.event_lead, event_all_day: settings.event_all_day };
                (settings.todo_remind, rules, crate::update::language_in(&settings.view) == crate::ui::text::Lang::Zh)
            };
            let now = now();
            for asked in asked {
                act(&asked, &mut kept, now, rules);
            }
            {
                let standing = crate::todo::standing();
                let items: Vec<Item> = if let Standing::Known(list) | Standing::Was(list) = &standing { list.items().into_iter().cloned().collect() } else { Vec::new() };
                let comings = (rules.event_lead.is_some() || rules.event_all_day).then(|| {
                    let (snapshot, unread, was) = crate::calendar::store::standing();
                    let today = day_of(now);
                    if events.as_ref().is_none_or(|(of, _)| *of != (snapshot.generation, today)) {
                        let here = crate::calendar::zone::windows_zones::this_pc();
                        events = Some(((snapshot.generation, today), crate::calendar::store::comings(&snapshot, today, &*here)));
                    }
                    let mut known = events.as_ref().unwrap().1.clone();
                    known.unread.extend(unread);
                    known.was.extend(was);
                    known
                });
                let looked = look(Todos::of(on, &standing, &items), comings.as_ref(), &mut kept, now, rules);
                for key in &looked.gone {
                    let _ = crate::toast::take_back(&tag(key), GROUP);
                }
                for key in &looked.gone_events {
                    let _ = crate::toast::take_back(&tag(key), EVENTS);
                }
                // Several missed told of together, some of them told of no more: told of those left, in its place and
                // without coming up again (where it is still among the notifications), else taken back.
                match &looked.missed_left {
                    Some((tells, comings)) if tells.is_empty() && comings.is_empty() => {
                        let _ = crate::toast::take_back(MISSED, GROUP);
                    }
                    Some((tells, comings)) if crate::toast::shown(MISSED, GROUP) => {
                        if let Err(error) = crate::toast::show(&xml(&Notice::Missed(tells.clone(), comings.clone()), now, rules, zh), MISSED, GROUP, true) {
                            crate::journal::note(format!("reminders: a notification not shown ({error})"));
                        }
                    }
                    _ => {}
                }
                for notice in &looked.notices {
                    let (tagged, group) = match notice {
                        Notice::One(tell) => (tag(&tell.key), GROUP),
                        Notice::Event(coming) => (tag(&coming.key), EVENTS),
                        Notice::Missed(..) => (MISSED.into(), GROUP),
                    };
                    if let Err(error) = crate::toast::show(&xml(notice, now, rules, zh), &tagged, group, false) {
                        crate::journal::note(format!("reminders: a notification not shown ({error})"));
                    }
                }
            }
            // Written as what is told changes, and now and then for when Glance last looked; not written, tried again at
            // the next look.
            let (was, at) = &saved;
            if kept != *was && (!kept.tells_as(was) || at.elapsed() >= std::time::Duration::from_secs(600)) {
                match keep(&folder, &kept) {
                    Ok(()) => (saved, unwritten) = ((kept.clone(), std::time::Instant::now()), false),
                    Err(error) if !unwritten => {
                        crate::journal::note(format!("reminders: not kept ({error})"));
                        unwritten = true;
                    }
                    Err(_) => {}
                }
            }
        }
    });
}

/// What was kept in `folder`. An error: it is there and cannot be read now.
#[cfg(windows)]
fn kept_in(folder: &std::path::Path) -> std::io::Result<Kept> {
    Ok(crate::kept::json(&folder.join(KEPT))?.unwrap_or_default())
}

/// `kept` written in `folder`, whole or not at all.
#[cfg(windows)]
fn keep(folder: &std::path::Path, kept: &Kept) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    crate::elevation::write_in_place(folder, KEPT, &serde_json::to_vec(kept)?)
}

/// What was pressed on a notification done: its to-do ticked, or told of again later, the to-dos opened. Its event told
/// of again later, the calendar opened on a day.
#[cfg(windows)]
fn act(asked: &crate::toast::Asked, kept: &mut Kept, now: Local, rules: Rules) {
    let (what, key) = asked.args.split_once(':').unwrap_or((asked.args.as_str(), ""));
    let list = crate::todo::list();
    let found = list.items().into_iter().enumerate().find(|(_, item)| !item.done && self::key(item).as_deref() == Some(key)).map(|(n, item)| (n, item.clone()));
    match what {
        "done" => {
            if let Some((n, item)) = found {
                crate::todo::tick(n, &item, true);
            }
        }
        "later" => {
            if let (Some((_, item)), Some(later)) = (found, asked.input("later").and_then(Later::named)) {
                tell_later(kept, key, &item, later, now, rules);
            }
        }
        "open" => crate::app().controller.open_todo((!key.is_empty()).then(|| key.to_string())),
        "event-later" => tell_event_later(kept, key, EVENT_LATER, now),
        "day" => {
            if let Some(due) = Due::read(key) {
                crate::app().controller.open_calendar(due.day);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What was put off, held by another program as Glance starts, is not taken for none: it is waited for.
    #[cfg(windows)]
    #[test]
    fn what_was_put_off_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = crate::test_path("remind-held");
        let mut kept = Kept::default();
        kept.told.insert("made-up".into());
        keep(&folder, &kept).unwrap();
        let held = std::fs::File::options().read(true).share_mode(0).open(folder.join(KEPT)).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(held);
        });
        assert_eq!(crate::kept::waited(|| kept_in(&folder), |_| ()), kept);
        release.join().unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    const RULES: Rules = Rules { lead: 10, day_at: (9, 0), event_lead: Some(5), event_all_day: false };

    fn day() -> Day {
        Day::of(2026, 11, 21).unwrap()
    }

    fn time(hour: u32, minute: u32) -> Local {
        at(day(), (hour, minute))
    }

    fn item(text: &str, due: Option<(i64, Option<(u32, u32)>)>) -> Item {
        Item { text: text.into(), done: false, due: due.map(|(days, time)| Due { day: day().plus(days), time }) }
    }

    fn told(notices: &[Notice]) -> Vec<Vec<&str>> {
        notices
            .iter()
            .map(|notice| match notice {
                Notice::One(tell) => vec![tell.item.text.as_str()],
                Notice::Missed(tells, comings) => tells.iter().map(|tell| tell.item.text.as_str()).chain(comings.iter().map(|coming| coming.title.as_str())).collect(),
                Notice::Event(coming) => vec![coming.title.as_str()],
            })
            .collect()
    }

    /// What came due while the to-dos could not be read, for their note was held or its drive taken out, is told of once they
    /// are: not while they were turned off, nor of the first written where there was no folder for them.
    #[test]
    fn what_comes_due_while_the_to_dos_cannot_be_read_is_told_of_once_they_can() {
        let items = [item("回复邮件", Some((0, Some((15, 0)))))];
        for away in [Todos::Unread, Todos::Away] {
            let mut kept = Kept::default();
            look(Todos::Known(&items), None, &mut kept, time(14, 0), RULES);
            look(away, None, &mut kept, time(14, 40), RULES);
            look(away, None, &mut kept, time(15, 10), RULES);
            assert_eq!(told(&look(Todos::Known(&items), None, &mut kept, time(15, 20), RULES).notices), vec![vec!["回复邮件"]], "{away:?}");
            assert!(look(Todos::Known(&items), None, &mut kept, time(15, 21), RULES).notices.is_empty());
        }
        // One written by another program while their note could not be read again, those read before told of meanwhile.
        let both = [item("取快递", Some((0, Some((14, 40))))), items[0].clone()];
        let mut kept = Kept::default();
        look(Todos::Known(&both[..1]), None, &mut kept, time(14, 0), RULES);
        assert_eq!(told(&look(Todos::Was(&both[..1]), None, &mut kept, time(14, 30), RULES).notices), vec![vec!["取快递"]]);
        // (And one written here after its time meanwhile, not told of now, nor later.)
        let late = [both[0].clone(), items[0].clone(), item("早该做", Some((0, Some((14, 35)))))];
        look(Todos::Was(&both[..1]), None, &mut kept, time(15, 9), RULES);
        assert!(look(Todos::Was(&[late[0].clone(), late[2].clone()]), None, &mut kept, time(15, 10), RULES).notices.is_empty());
        assert_eq!(told(&look(Todos::Known(&late), None, &mut kept, time(15, 11), RULES).notices), vec![vec!["回复邮件"]]);
        assert!(look(Todos::Known(&late), None, &mut kept, time(15, 12), RULES).notices.is_empty());
        // Glance begun with them not to be read, as an earlier version kept when it looked.
        let mut kept = Kept { last: Some(time(14, 0)), ..Kept::default() };
        look(Todos::Unread, None, &mut kept, time(15, 10), RULES);
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(15, 20), RULES).notices.len(), 1);
        for not in [Todos::Off, Todos::Away] {
            let mut kept = Kept { last: Some(time(14, 0)), ..Kept::default() };
            look(not, None, &mut kept, time(15, 10), RULES);
            assert!(look(Todos::Known(&items), None, &mut kept, time(15, 20), RULES).notices.is_empty(), "{not:?}");
        }
    }

    /// The same of the events of a calendar, or of all those of an account not read yet, those of the others told of as they
    /// come.
    #[test]
    fn what_begins_while_a_calendar_cannot_be_read_is_told_of_once_it_can() {
        let of = |calendar: &str, title: &str| Coming { key: event_key(calendar, title, time(14, 0)), ..coming(title, title, time(14, 0), 90, false) };
        let (own, account) = (of("local", "Own"), of("acc-1:home", "Account's"));
        let read = events(vec![own.clone(), account.clone()]);
        for unread in ["acc-1", "acc-1:home"] {
            let mut kept = Kept { last: Some(time(13, 0)), ..Kept::default() };
            let not = Events { comings: vec![own.clone()], unread: vec![unread.into()], ..Events::default() };
            look(Todos::Off, Some(&not), &mut kept, time(13, 30), RULES);
            assert_eq!(told(&look(Todos::Off, Some(&not), &mut kept, time(13, 55), RULES).notices), vec![vec!["Own"]]);
            // (Known by now, and being read.)
            let being = Events { unread: vec!["acc-1:home".into()], ..not };
            look(Todos::Off, Some(&being), &mut kept, time(14, 5), RULES);
            assert_eq!(told(&look(Todos::Off, Some(&read), &mut kept, time(14, 10), RULES).notices), vec![vec!["Account's"]], "{unread}");
            assert!(kept.events_read.is_empty() && look(Todos::Off, Some(&read), &mut kept, time(14, 11), RULES).notices.is_empty());
        }
        // Then as it was read last, not read anew: told of as well, by this Glance or the next, and once. (One written in it since,
        // after its time, is not.)
        for starts_again in [false, true] {
            let mut kept = Kept { last: Some(time(13, 0)), ..Kept::default() };
            let not = Events { unread: vec!["acc-1".into()], ..Events::default() };
            look(Todos::Off, Some(&not), &mut kept, time(13, 40), RULES);
            look(Todos::Off, Some(&not), &mut kept, time(14, 4), RULES);
            if starts_again {
                kept = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
            }
            let was = Events { was: vec!["acc-1:home".into()], ..events(vec![account.clone()]) };
            assert_eq!(told(&look(Todos::Off, Some(&was), &mut kept, time(14, 5), RULES).notices), vec![vec!["Account's"]]);
            let more = Events { was: was.was.clone(), ..events(vec![account.clone(), Coming { start: time(13, 59), ..of("acc-1:home", "Since") }]) };
            assert!(look(Todos::Off, Some(&more), &mut kept, time(14, 6), RULES).notices.is_empty());
            assert!(look(Todos::Off, Some(&events(more.comings)), &mut kept, time(14, 7), RULES).notices.is_empty() && kept.events_unread.is_empty());
        }
    }

    /// Looked at every ten seconds from `from` to `to`, as Glance looks: what was told, and when.
    fn watched(items: &[Item], kept: &mut Kept, from: Local, to: Local) -> Vec<(Local, Vec<Vec<String>>)> {
        let mut shown = Vec::new();
        let mut now = from;
        while now <= to {
            let looked = look(Todos::Known(items), None, kept, now, RULES);
            if !looked.notices.is_empty() {
                shown.push((now, told(&looked.notices).into_iter().map(|names| names.into_iter().map(String::from).collect()).collect()));
            }
            now += 10;
        }
        shown
    }

    #[test]
    fn a_to_do_is_told_of_once_before_its_time_and_one_of_the_whole_day_in_the_morning() {
        let items = [item("回复邮件", Some((0, Some((15, 0))))), item("交水电费", Some((0, None))), item("没有日期", None), Item { done: true, ..item("已完成", Some((0, Some((16, 0))))) }];
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        let shown = watched(&items, &mut kept, time(8, 0), time(17, 0));
        assert_eq!(shown, vec![(time(9, 0), vec![vec!["交水电费".to_string()]]), (time(14, 50), vec![vec!["回复邮件".to_string()]])]);
        // As the settings have it: 30 minutes before, and at 07:00.
        let mut kept = Kept { last: Some(time(6, 0)), ..Kept::default() };
        let rules = Rules { lead: 30, day_at: (7, 0), ..RULES };
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(7, 0), rules).notices.len(), 1);
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(14, 30), rules).notices.len(), 1);
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(14, 31), rules).notices.len(), 0);
    }

    #[test]
    fn the_next_look_is_when_the_soonest_comes_due() {
        let items = [item("a", Some((0, Some((15, 0))))), item("b", Some((1, None)))];
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(8, 0), RULES).next, Some(time(14, 50)));
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(14, 50), RULES).next, Some(at(day().plus(1), (9, 0))));
    }

    #[test]
    fn what_came_due_while_glance_was_not_watching_is_told_of_today_together() {
        let items = [
            item("整理周报", Some((0, Some((14, 0))))),
            item("预约体检", Some((0, Some((16, 30))))),
            item("交水电费", Some((0, None))),
            item("昨天的", Some((-1, Some((20, 0))))),
            item("明天的", Some((1, Some((9, 0))))),
        ];
        // Asleep from 13:00 to 16:42.
        let mut kept = Kept { last: Some(time(13, 0)), told: ["交水电费 @2026-11-21".to_string()].into(), ..Kept::default() };
        let looked = look(Todos::Known(&items), None, &mut kept, time(16, 42), RULES);
        assert_eq!(told(&looked.notices), vec![vec!["整理周报", "预约体检"]]);
        assert_eq!(says(&looked.notices[0], time(16, 42), true), ("今天有 2 项待办已过时间".into(), "整理周报、预约体检".into()));
        // Not again.
        assert!(look(Todos::Known(&items), None, &mut kept, time(16, 43), RULES).notices.is_empty());
        // Glance first run this morning: what came due today, and not what came due yesterday.
        let mut first = Kept::default();
        assert_eq!(told(&look(Todos::Known(&items), None, &mut first, time(10, 0), RULES).notices), vec![vec!["交水电费"]]);
        // One alone missed: told of alone, as it is.
        let mut kept = Kept { last: Some(time(14, 0)), told: ["整理周报 @2026-11-21 14:00".to_string(), "交水电费 @2026-11-21".to_string()].into(), ..Kept::default() };
        let looked = look(Todos::Known(&items), None, &mut kept, time(16, 25), RULES);
        assert_eq!(told(&looked.notices), vec![vec!["预约体检"]]);
        assert_eq!(says(&looked.notices[0], time(16, 25), true), ("预约体检".into(), "今天 16:30 · 还有 5 分钟".into()));
    }

    #[test]
    fn the_notification_of_those_missed_together_tells_of_those_left_as_they_are_done() {
        let mut items = vec![item("整理周报", Some((0, Some((14, 0))))), item("预约体检", Some((0, Some((15, 0))))), item("交水电费", Some((0, None)))];
        let mut kept = Kept { last: Some(time(13, 0)), told: ["交水电费 @2026-11-21".to_string()].into(), ..Kept::default() };
        assert_eq!(told(&look(Todos::Known(&items), None, &mut kept, time(16, 0), RULES).notices), vec![vec!["整理周报", "预约体检"]]);
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(16, 1), RULES).missed_left, None);
        // One ticked: of the other alone. Both: taken back. Then nothing more.
        items[0].done = true;
        let left = look(Todos::Known(&items), None, &mut kept, time(16, 2), RULES).missed_left.unwrap().0;
        assert_eq!(left.iter().map(|tell| tell.item.text.as_str()).collect::<Vec<_>>(), vec!["预约体检"]);
        items[1].due = Some(Due { day: day(), time: Some((18, 0)) });
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(16, 3), RULES).missed_left, Some((Vec::new(), Vec::new())));
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(16, 4), RULES).missed_left, None);
        // (Another ticked, not among them: nothing to change in it.)
        let mut kept = Kept { last: Some(time(13, 0)), ..Kept::default() };
        look(Todos::Known(&items[1..]), None, &mut kept, time(16, 0), RULES);
        items[2].done = true;
        assert_eq!(look(Todos::Known(&items[1..]), None, &mut kept, time(16, 1), RULES).missed_left, None);
    }

    #[test]
    fn nothing_is_forgotten_while_the_to_dos_are_not_to_be_read() {
        let items = [item("回复邮件", Some((0, Some((15, 0))))), item("交水电费", Some((0, None)))];
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(9, 0), RULES).notices.len(), 1);
        tell_later(&mut kept, &key(&items[1]).unwrap(), &items[1], Later::Minutes(60), time(9, 0), RULES);
        // The notes' drive taken out from 9:30 to 11:00: nothing told, nothing forgotten.
        let was = kept.clone();
        for now in [time(9, 30), time(10, 0), time(10, 30)] {
            assert_eq!(look(Todos::Unread, None, &mut kept, now, RULES), Looked::default());
        }
        assert_eq!((&kept.told, &kept.later), (&was.told, &was.later));
        // Back: what was to be told again told then, and the other at its time.
        assert_eq!(told(&look(Todos::Known(&items), None, &mut kept, time(11, 0), RULES).notices), vec![vec!["交水电费"]]);
        assert_eq!(told(&look(Todos::Known(&items), None, &mut kept, time(14, 50), RULES).notices), vec![vec!["回复邮件"]]);
    }

    #[test]
    fn a_to_do_written_after_its_reminder_is_told_of_at_its_own_time_and_one_written_after_that_not_at_all() {
        let mut kept = Kept { last: Some(time(14, 0)), ..Kept::default() };
        assert!(look(Todos::Known(&[]), None, &mut kept, time(14, 55), RULES).notices.is_empty());
        // Written at 14:55, due at 15:00: its reminder (14:50) gone by, it is told of at 15:00.
        let soon = [item("开会", Some((0, Some((15, 0))))), item("早就过了", Some((0, Some((11, 0))))), item("今天全天", Some((0, None)))];
        let shown = watched(&soon, &mut kept, time(14, 55) + 10, time(16, 0));
        assert_eq!(shown, vec![(time(15, 0), vec![vec!["开会".to_string()]])]);
        assert_eq!(says(&Notice::One(Tell { key: String::new(), item: soon[0].clone() }), time(15, 0), true).1, "今天 15:00 · 现在");
    }

    #[test]
    fn a_to_do_changed_is_told_of_at_its_new_time_and_its_notification_taken_back() {
        let mut items = vec![item("回复邮件", Some((0, Some((15, 0)))))];
        let mut kept = Kept { last: Some(time(14, 0)), ..Kept::default() };
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(14, 50), RULES).notices.len(), 1);
        // Moved to 17:00: the old one's notification taken back, the new told of at 16:50.
        items[0].due = Some(Due { day: day(), time: Some((17, 0)) });
        let looked = look(Todos::Known(&items), None, &mut kept, time(14, 51), RULES);
        assert_eq!(looked.gone, vec!["回复邮件 @2026-11-21 15:00".to_string()]);
        assert_eq!(looked.next, Some(time(16, 50)));
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(16, 50), RULES).notices.len(), 1);
        // Ticked: taken back. Unticked, its reminder's time gone by: told of at its own.
        items[0].done = true;
        assert_eq!(look(Todos::Known(&items), None, &mut kept, time(16, 51), RULES).gone, vec!["回复邮件 @2026-11-21 17:00".to_string()]);
        items[0].done = false;
        let looked = look(Todos::Known(&items), None, &mut kept, time(16, 52), RULES);
        assert_eq!((looked.notices.len(), looked.next), (0, Some(time(17, 0))));
    }

    /// The hour all-day to-dos are told at moved back past now and on again (07:00 to 08:00 at 08:30, then back to
    /// 09:00), a to-do of the whole day not yet told of is told of at 09:00: moved back, it was kept as told without
    /// being told, and never told of that day.
    #[test]
    fn an_all_day_to_do_is_told_of_at_the_hour_moved_back_and_on_again() {
        let items = [item("交水电费", Some((0, None)))];
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        let earlier = Rules { day_at: (8, 0), ..RULES };
        assert!(look(Todos::Known(&items), None, &mut kept, time(8, 30), RULES).notices.is_empty());
        assert!(look(Todos::Known(&items), None, &mut kept, time(8, 31), earlier).notices.is_empty());
        let shown = watched(&items, &mut kept, time(8, 32), time(10, 0));
        assert_eq!(shown, vec![(time(9, 0), vec![vec!["交水电费".to_string()]])]);
    }

    #[test]
    fn told_again_later_as_asked() {
        let items = [item("回复邮件", Some((0, Some((15, 0))))), item("交水电费", Some((0, None)))];
        let key = |n: usize| key(&items[n]).unwrap();
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        tell_later(&mut kept, &key(0), &items[0], Later::Minutes(10), time(14, 50), RULES);
        tell_later(&mut kept, &key(1), &items[1], Later::Tomorrow, time(9, 0), RULES);
        assert_eq!(kept.later[&key(1)], at(day().plus(1), (9, 0)));
        let shown = watched(&items, &mut kept, time(14, 50), time(15, 30));
        assert_eq!(shown, vec![(time(15, 0), vec![vec!["回复邮件".to_string()]])]);
        // An hour, and the next day at this time.
        tell_later(&mut kept, &key(0), &items[0], Later::Minutes(60), time(15, 0), RULES);
        assert_eq!(kept.later[&key(0)], time(16, 0));
        tell_later(&mut kept, &key(0), &items[0], Later::Tomorrow, time(15, 0), RULES);
        assert_eq!(kept.later[&key(0)], at(day().plus(1), (15, 0)));
        assert_eq!(Later::named("60"), Some(Later::Minutes(60)));
        assert_eq!(Later::named("tomorrow"), Some(Later::Tomorrow));
        assert_eq!(Later::named("0"), None);
        assert_eq!(Later::named("x"), None);
    }

    /// Behind for a while (a clock set back, or gone by summer time), the clock is gone by as it is: what is still to come
    /// then is told of as it comes, and what was told of is not again.
    #[test]
    fn a_clock_behind_when_glance_last_looked_tells_what_is_to_come() {
        let items = [item("早的", Some((0, Some((9, 0))))), item("晚的", Some((0, Some((11, 0)))))];
        // Last looked at 12:00, by a clock now at 8:00.
        let mut kept = Kept { last: Some(time(12, 0)), told: ["早的 @2026-11-21 09:00".to_string()].into(), ..Kept::default() };
        let shown = watched(&items, &mut kept, time(8, 0), time(12, 0));
        assert_eq!(shown, vec![(time(10, 50), vec![vec!["晚的".to_string()]])]);
    }

    /// The clock set while Glance runs: hours ahead as it began, it told what was not due, which is told again as it comes,
    /// and what was put off is told as long after as was asked. Set by a moment, nothing is told twice.
    #[test]
    fn kept_reads_back_as_written() {
        let kept = Kept { told: ["a @2026-11-21".into()].into(), later: [("b @2026-11-21 15:00".into(), time(15, 10))].into(), last: Some(time(14, 0)), missed: vec!["c @2026-11-21".into()], event_told: ["5:localx@1".into()].into(), ..Kept::default() };
        assert_eq!(serde_json::from_str::<Kept>(&serde_json::to_string(&kept).unwrap()).unwrap(), kept);
        assert_eq!(serde_json::from_str::<Kept>("{}").unwrap(), Kept::default());
    }

    #[test]
    fn what_a_notification_says() {
        let one = |due| Notice::One(Tell { key: String::new(), item: item("回复邮件", due) });
        assert_eq!(says(&one(Some((0, Some((15, 0))))), time(14, 50), true), ("回复邮件".into(), "今天 15:00 · 还有 10 分钟".into()));
        assert_eq!(says(&one(Some((0, Some((15, 0))))), time(13, 50), true).1, "今天 15:00 · 还有 1 小时 10 分钟");
        assert_eq!(says(&one(Some((0, Some((15, 0))))), time(13, 0), true).1, "今天 15:00 · 还有 2 小时");
        assert_eq!(says(&one(Some((0, Some((15, 0))))), time(16, 0), true).1, "今天 15:00 · 已过时间");
        assert_eq!(says(&one(Some((0, None))), time(9, 0), true).1, "今天 · 全天");
        assert_eq!(says(&one(Some((0, Some((15, 0))))), time(14, 50), false).1, "Today 15:00 · In 10 min");
        let missed = Notice::Missed(vec![Tell { key: String::new(), item: item("a", Some((0, Some((17, 0))))) }, Tell { key: String::new(), item: item("b", Some((0, None))) }], Vec::new());
        assert_eq!(says(&missed, time(16, 55), true).0, "错过了 2 项待办的提醒");
    }

    /// An event of the calendar "local", `uid`, from `start` for `minutes` (of whole days: from the beginning of its day,
    /// for `minutes` days).
    fn coming(uid: &str, title: &str, start: Local, minutes: i64, all_day: bool) -> Coming {
        let end = if all_day { start + minutes * DAY } else { start + minutes * 60 };
        Coming { key: event_key("local", uid, start), title: title.into(), place: String::new(), meeting: None, start, end, all_day }
    }

    fn events(comings: Vec<Coming>) -> Events {
        Events { comings, ..Events::default() }
    }

    #[test]
    fn an_event_is_told_of_so_many_minutes_before_it_begins_and_again_where_it_is_moved() {
        let review = coming("r", "Review", time(14, 0), 60, false);
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        let looked = look(Todos::Unread, Some(&events(vec![review.clone()])), &mut kept, time(13, 50), RULES);
        assert!(looked.notices.is_empty());
        assert_eq!(looked.next, Some(time(13, 55)));
        assert_eq!(told(&look(Todos::Unread, Some(&events(vec![review.clone()])), &mut kept, time(13, 55), RULES).notices), vec![vec!["Review"]]);
        assert!(look(Todos::Unread, Some(&events(vec![review.clone()])), &mut kept, time(13, 56), RULES).notices.is_empty());
        // Moved to 16:00: the one told of taken back, the new one told of 5 minutes before it.
        let moved = coming("r", "Review", time(16, 0), 60, false);
        let looked = look(Todos::Unread, Some(&events(vec![moved.clone()])), &mut kept, time(14, 0), RULES);
        assert_eq!(looked.gone_events, vec![review.key.clone()]);
        assert_eq!(looked.next, Some(time(15, 55)));
        assert_eq!(told(&look(Todos::Unread, Some(&events(vec![moved])), &mut kept, time(15, 55), RULES).notices), vec![vec!["Review"]]);
        // As it begins, where that is asked. Not at all, where none is.
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        let at_start = Rules { event_lead: Some(0), ..RULES };
        assert!(look(Todos::Unread, Some(&events(vec![review.clone()])), &mut kept, time(13, 59), at_start).notices.is_empty());
        assert_eq!(look(Todos::Unread, Some(&events(vec![review.clone()])), &mut kept, time(14, 0), at_start).notices.len(), 1);
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        let never = Rules { event_lead: None, ..RULES };
        assert_eq!(look(Todos::Unread, Some(&events(vec![review])), &mut kept, time(13, 55), never), Looked::default());
    }

    #[test]
    fn an_event_of_whole_days_is_told_of_on_its_first_day_only_where_those_are_told_of() {
        let trip = coming("t", "Trip", at(day(), (0, 0)), 3, true);
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        assert!(look(Todos::Unread, Some(&events(vec![trip.clone()])), &mut kept, time(9, 0), RULES).notices.is_empty());
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        let all_day = Rules { event_all_day: true, ..RULES };
        assert!(look(Todos::Unread, Some(&events(vec![trip.clone()])), &mut kept, time(8, 59), all_day).notices.is_empty());
        assert_eq!(told(&look(Todos::Unread, Some(&events(vec![trip.clone()])), &mut kept, time(9, 0), all_day).notices), vec![vec!["Trip"]]);
        // Its next days: not again.
        assert!(look(Todos::Unread, Some(&events(vec![trip])), &mut kept, at(day().plus(1), (9, 0)), all_day).notices.is_empty());
    }

    #[test]
    fn missed_events_are_told_of_with_the_to_dos_missed_where_they_are_not_over() {
        let items = [item("交水电费", Some((0, Some((13, 0)))))];
        let comings = vec![coming("m", "Review", time(14, 0), 60, false), coming("o", "Standup", time(10, 0), 15, false)];
        // Glance not watching from 8:00: at 14:10, the review going on and the to-do told of together, the standup over.
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        let looked = look(Todos::Known(&items), Some(&events(comings.clone())), &mut kept, time(14, 10), RULES);
        assert_eq!(told(&looked.notices), vec![vec!["交水电费", "Review"]]);
        assert!(matches!(&looked.notices[0], Notice::Missed(tells, comings) if tells.len() == 1 && comings.len() == 1));
        assert_eq!(says(&looked.notices[0], time(14, 10), true).0, "错过了 2 项提醒");
        // The review moved away: of the to-do alone.
        let left = look(Todos::Known(&items), Some(&events(comings[1..].to_vec())), &mut kept, time(14, 11), RULES).missed_left.unwrap();
        assert_eq!((left.0.len(), left.1.len()), (1, 0));
        // The review alone missed: its own notification, which joins it.
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        let looked = look(Todos::Unread, Some(&events(comings.clone())), &mut kept, time(14, 10), RULES);
        assert_eq!(looked.notices, vec![Notice::Event(comings[0].clone())]);
        assert_eq!(says(&looked.notices[0], time(14, 10), true).1, "已开始");
        // Over by 15:00: not told of at all.
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        assert!(look(Todos::Unread, Some(&events(comings)), &mut kept, time(15, 0), RULES).notices.is_empty());
    }

    #[test]
    fn a_calendar_not_read_keeps_what_was_told_of_it() {
        let review = coming("r", "Review", time(14, 0), 60, false);
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        look(Todos::Unread, Some(&events(vec![review.clone()])), &mut kept, time(13, 55), RULES);
        assert!(kept.event_told.contains(&review.key));
        let unread = Events { unread: vec!["local".into()], ..Events::default() };
        assert!(look(Todos::Unread, Some(&unread), &mut kept, time(13, 56), RULES).gone_events.is_empty());
        assert!(look(Todos::Unread, None, &mut kept, time(13, 57), RULES).gone_events.is_empty());
        assert!(kept.event_told.contains(&review.key));
        // Read again without it: gone.
        assert_eq!(look(Todos::Unread, Some(&events(Vec::new())), &mut kept, time(13, 58), RULES).gone_events, vec![review.key]);
    }

    #[test]
    fn an_event_is_told_of_again_later_as_asked() {
        let review = coming("r", "Review", time(14, 0), 60, false);
        let mut kept = Kept { last: Some(time(8, 0)), ..Kept::default() };
        look(Todos::Unread, Some(&events(vec![review.clone()])), &mut kept, time(13, 55), RULES);
        tell_event_later(&mut kept, &review.key, EVENT_LATER, time(13, 56));
        let looked = look(Todos::Unread, Some(&events(vec![review.clone()])), &mut kept, time(14, 0), RULES);
        assert_eq!(looked.next, Some(time(14, 6)));
        assert_eq!(told(&look(Todos::Unread, Some(&events(vec![review])), &mut kept, time(14, 6), RULES).notices), vec![vec!["Review"]]);
    }

    /// To-dos and a calendar as they were read last, then not there at all: what came due meanwhile is told of once they are again,
    /// for they were looked at no later than they were there.
    #[test]
    fn what_came_due_after_it_was_looked_at_as_it_was_is_told_of() {
        let items = [item("Call", Some((0, Some((15, 0)))))];
        let review = Coming { key: event_key("local", "a", time(15, 0)), ..coming("a", "Review", time(15, 0), 60, false) };
        let mut kept = Kept::default();
        look(Todos::Known(&items), Some(&events(vec![review.clone()])), &mut kept, time(14, 0), RULES);
        let was = Events { was: vec!["local".into()], ..events(vec![review.clone()]) };
        look(Todos::Was(&items), Some(&was), &mut kept, time(14, 10), RULES);
        let away = Events { unread: vec!["local".into()], ..Events::default() };
        for minute in [20, 59] {
            assert!(look(Todos::Away, Some(&away), &mut kept, time(14, minute), RULES).notices.is_empty());
        }
        look(Todos::Away, Some(&away), &mut kept, time(15, 9), RULES);
        let looked = look(Todos::Known(&items), Some(&events(vec![review.clone()])), &mut kept, time(15, 10), RULES);
        let mut names = told(&looked.notices).concat();
        names.sort_unstable();
        assert_eq!(names, ["Call", "Review"]);
        assert!(look(Todos::Known(&items), Some(&events(vec![review])), &mut kept, time(15, 11), RULES).notices.is_empty());
        // Not to be told of as it came due: not missed.
        let mut kept = Kept::default();
        look(Todos::Known(&items), None, &mut kept, time(14, 0), RULES);
        look(Todos::Was(&items), None, &mut kept, time(14, 10), RULES);
        look(Todos::Off, None, &mut kept, time(14, 20), RULES);
        look(Todos::Off, None, &mut kept, time(15, 9), RULES);
        assert!(look(Todos::Known(&items), None, &mut kept, time(15, 10), RULES).notices.is_empty());
    }

    #[test]
    fn events_are_kept_by_their_calendar_uid_and_start_told_apart() {
        assert_ne!(event_key("ab", "c", 1), event_key("a", "bc", 1));
        assert_ne!(event_key("a", "b@1", 2), event_key("a", "b", 1));
        assert_eq!(calendar_of(&event_key("google:x@y.com", "u", 5)), Some("google:x@y.com"));
    }

    /// A calendar as it was read last (its account not to be reached, its file held): its events are told of, and those it had
    /// more once it is read again, each once.
    #[test]
    fn what_a_calendar_had_more_while_it_could_not_be_read_is_told_of_then() {
        let own = |uid: &str, title: &str, start| Coming { key: event_key("local", uid, start), ..coming(uid, title, start, 60, false) };
        let (known, more) = (own("a", "Known", time(14, 30)), own("b", "More", time(15, 0)));
        let mut kept = Kept::default();
        look(Todos::Off, Some(&events(vec![known.clone()])), &mut kept, time(14, 0), RULES);
        let was = Events { was: vec!["local".into()], ..events(vec![known.clone()]) };
        assert_eq!(told(&look(Todos::Off, Some(&was), &mut kept, time(14, 25), RULES).notices), vec![vec!["Known"]]);
        assert!(look(Todos::Off, Some(&was), &mut kept, time(15, 4), RULES).notices.is_empty());
        let read = events(vec![known, more]);
        assert_eq!(told(&look(Todos::Off, Some(&read), &mut kept, time(15, 5), RULES).notices), vec![vec!["More"]]);
        assert!(look(Todos::Off, Some(&read), &mut kept, time(15, 6), RULES).notices.is_empty() && kept.events_read.is_empty() && kept.events_looked.is_empty());
    }

    #[test]
    fn what_an_event_s_notification_says() {
        let mut review = coming("r", "Review", time(14, 0), 60, false);
        assert_eq!(says(&Notice::Event(review.clone()), time(13, 55), true), ("14:00 Review".into(), "5 分钟后开始".into()));
        review.place = "体育馆 2 号场".into();
        assert_eq!(says(&Notice::Event(review.clone()), time(12, 30), true).1, "1 小时 30 分钟后开始 · 体育馆 2 号场");
        review.meeting = crate::calendar::meeting::meeting_of("https://meeting.tencent.com/dm/abc123");
        assert_eq!(says(&Notice::Event(review.clone()), time(13, 55), true).1, "5 分钟后开始 · 腾讯会议");
        assert_eq!(says(&Notice::Event(review.clone()), time(14, 0), false), ("14:00 Review".into(), "Starting now · Tencent Meeting".into()));
        let trip = coming("t", "", at(day(), (0, 0)), 2, true);
        assert_eq!(says(&Notice::Event(trip.clone()), time(9, 0), true), ("（无标题）".into(), "全天".into()));
        let missed = Notice::Missed(Vec::new(), vec![review, trip]);
        assert_eq!(says(&missed, time(14, 10), true), ("错过了 2 项日程的提醒".into(), "14:00 Review、（无标题）".into()));
    }

    /// Each notification's XML read as Windows reads it, its buttons as asked: a meeting joined by its link first, an
    /// event told of again or put away, the calendar opened on its day.
    #[cfg(windows)]
    #[test]
    fn each_notification_is_written_as_windows_reads_it() {
        use windows::core::HSTRING;
        use windows::Data::Xml::Dom::XmlDocument;
        let mut review = coming("r", "Review & <plan>", time(14, 0), 60, false);
        let todo = Tell { key: "交水电费 @2026-11-21".into(), item: item("交水电费", Some((0, None))) };
        let read = |notice: &Notice| {
            let document = XmlDocument::new().unwrap();
            document.LoadXml(&HSTRING::from(xml(notice, time(13, 55), RULES, true))).unwrap();
            let toast = document.DocumentElement().unwrap();
            let launch = toast.GetAttribute(&HSTRING::from("launch")).unwrap().to_string();
            let actions = document.GetElementsByTagName(&HSTRING::from("action")).unwrap();
            let buttons: Vec<(String, String, String)> = (0..actions.Length().unwrap())
                .map(|n| {
                    let action = actions.Item(n).unwrap();
                    let attribute = |name: &str| action.Attributes().unwrap().GetNamedItem(&HSTRING::from(name)).unwrap().InnerText().unwrap().to_string();
                    (attribute("content"), attribute("arguments"), attribute("activationType"))
                })
                .collect();
            (launch, buttons)
        };
        let (launch, buttons) = read(&Notice::Event(review.clone()));
        assert_eq!(launch, "day:2026-11-21");
        assert_eq!(buttons, vec![("10 分钟后提醒".into(), format!("event-later:{}", review.key), "background".into()), ("关闭".into(), "dismiss".into(), "system".into())]);
        review.meeting = crate::calendar::meeting::meeting_of("https://meeting.tencent.com/dm/abc123?a=1&b=2");
        let (_, buttons) = read(&Notice::Event(review.clone()));
        assert_eq!(buttons[0], ("加入会议".into(), "https://meeting.tencent.com/dm/abc123?a=1&b=2".into(), "protocol".into()));
        assert_eq!(buttons[1].0, "10 分钟后提醒");
        assert_eq!(read(&Notice::Missed(Vec::new(), vec![review.clone(), review.clone()])).1[0], ("打开日历".into(), "day:2026-11-21".into(), "foreground".into()));
        assert_eq!(read(&Notice::Missed(vec![todo.clone()], vec![review])).1[0], ("打开工作台".into(), "open:".into(), "foreground".into()));
        assert_eq!(read(&Notice::One(todo)).1.len(), 2);
    }
}
