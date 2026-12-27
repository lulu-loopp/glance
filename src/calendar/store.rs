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
use super::values::{self, Moment};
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
    /// Whether, stale, it is as it was read last (else it is as it is now, the trouble another's of its account).
    pub as_last: bool,
    /// Whether it is its account's own (the one new events go to unless another is chosen).
    pub primary: bool,
    /// The region whose public holidays it is, where it is one of those its provider offers (see
    /// `google::holidays_of`).
    pub holidays_of: Option<String>,
}

impl Calendar {
    /// A calendar read from its iCalendar text (its VCALENDAR).
    pub fn of(key: &str, name: &str, colour: u32, kind: Kind, writable: bool, calendar: &Component, state: State) -> Calendar {
        Calendar { key: key.into(), name: name.into(), colour, kind, writable, shown: true, records: Arc::new(events::records(calendar)), zones: Arc::new(Zones::of(calendar)), state, as_last: true, primary: false, holidays_of: None }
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
    // (What was chosen before what is shown, as `follow_settings` takes them.)
    let chosen = CHOSEN.lock().unwrap();
    let mut shown = SNAPSHOT.lock().unwrap();
    let now = shown.get_or_insert_with(|| Arc::new(Snapshot::default()));
    let mut next = (**now).clone();
    let shown = !chosen.hidden.contains(&calendar.key);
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

/// A calendar as it would be with a change being chosen, which is not made yet (see `preview`): its key, the event it is
/// a change of (none: one being added), what it makes of it, and the calendars with that in its place, as last put
/// together.
struct Previewed {
    key: String,
    of: Option<String>,
    made: Vec<Record>,
    seen: Option<(u64, Arc<Snapshot>)>,
}

static PREVIEWED: Mutex<Option<Previewed>> = Mutex::new(None);
/// How many times what is previewed changed.
static PREVIEWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// What an event made anew by a change being chosen is known by, and one being added.
const PREVIEW: &str = "glance-preview";
pub const DRAFT: &str = "glance-draft";

/// The calendars as the user is to see them: as they are now, with what is being chosen for an event as it would be.
pub fn seen() -> Arc<Snapshot> {
    let now = snapshot();
    let mut previewed = PREVIEWED.lock().unwrap();
    let Some(previewed) = previewed.as_mut() else { return now };
    if let Some((_, seen)) = previewed.seen.as_ref().filter(|(of, _)| *of == now.generation) {
        return seen.clone();
    }
    let mut seen = (*now).clone();
    if let Some(calendar) = seen.calendars.iter_mut().find(|c| c.key == previewed.key) {
        let mut records: Vec<Record> = calendar.records.to_vec();
        let of = previewed.of.as_deref().map(|uid| known(&previewed.key, uid));
        match of.map(|uid| records.iter().position(|record| record.uid == uid)) {
            Some(Some(at)) => {
                records.splice(at..=at, previewed.made.iter().cloned());
            }
            // (Taken away meanwhile: there is nothing to change.)
            Some(None) => {}
            None => records.extend(previewed.made.iter().cloned()),
        }
        calendar.records = Arc::new(records);
    }
    // (Told from the calendars as they are, and from what was previewed before.)
    seen.generation = now.generation.wrapping_add(PREVIEWS.load(std::sync::atomic::Ordering::Relaxed) << 32);
    let seen = Arc::new(seen);
    previewed.seen = Some((now.generation, seen.clone()));
    seen
}

fn set_previewed(previewed: Option<(String, Option<String>, Vec<Record>)>) {
    PREVIEWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    *PREVIEWED.lock().unwrap() = previewed.map(|(key, of, made)| Previewed { key, of, made, seen: None });
}

/// Events known by another UID since they were made (each: its calendar's key, the UID it had, the one it has): an
/// event made in Glance goes by the id Outlook gives it, once it is sent.
static RENAMED: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());

/// The event `uid` of the calendar `key` known by `now` from now on.
pub(super) fn renamed(key: &str, uid: &str, now: &str) {
    RENAMED.lock().unwrap().push((key.to_string(), uid.to_string(), now.to_string()));
}

/// What the event `uid` of the calendar `key` is known by now.
pub fn known(key: &str, uid: &str) -> String {
    let renamed = RENAMED.lock().unwrap();
    renamed.iter().find(|(of, was, _)| of == key && was == uid).map_or_else(|| uid.to_string(), |(_, _, now)| now.clone())
}

/// `change` shown as it would be made (see `change`), and nothing made of it: what the event is known by from there
/// (its own, or that of the one gone on with from the time it is made from). None where it could not be.
pub fn preview(key: &str, uid: &str, slot: events::Slot, shown: When, scope: edit::Scope, change: &edit::Change) -> Option<String> {
    let uid = &known(key, uid);
    let snapshot = snapshot();
    let calendar = snapshot.calendars.iter().find(|c| c.key == key)?;
    let mut events = edit::alone(calendar.records.iter().find(|record| record.uid == *uid)?, &calendar.zones);
    edit::apply(&mut events, uid, slot, shown, scope, change, PREVIEW).then_some(())?;
    let made = events::records(&events);
    let known = if made.iter().any(|record| record.uid == PREVIEW) { PREVIEW } else { uid }.to_string();
    set_previewed(Some((key.to_string(), Some(uid.clone()), made)));
    Some(known)
}

/// `event`, being added to the calendar `key`, shown as it would be there (known by `DRAFT`).
pub fn preview_new(key: &str, event: Component) {
    set_previewed(Some((key.to_string(), None, vec![Record { uid: DRAFT.to_string(), master: Some(event), exceptions: Vec::new() }])));
}

/// Nothing being chosen any more: the calendars seen as they are.
pub fn preview_none() {
    if PREVIEWED.lock().unwrap().is_some() {
        set_previewed(None);
    }
}

/// How the event `uid` of the calendar `key` repeats, all of it or from its time at `slot` on (see `edit::series`).
pub fn series(key: &str, uid: &str, slot: events::Slot, later: bool) -> Option<edit::Series> {
    let uid = &known(key, uid);
    let snapshot = snapshot();
    let calendar = snapshot.calendars.iter().find(|c| c.key == key)?;
    edit::series(calendar.records.iter().find(|r| r.uid == *uid)?, &calendar.zones, slot, later)
}

/// The first time the event `uid` of the calendar `key` comes from `day` on, as it is seen (see `seen`), its days read
/// by `here`: its last before, where it comes no more.
pub fn nearest(key: &str, uid: &str, day: Day, here: &dyn Zone) -> Option<Occurrence> {
    /// Days enough for any rule to come again in (every 99 years).
    const FAR: i64 = 40_000;
    let uid = &known(key, uid);
    let snapshot = seen();
    let calendar = snapshot.calendars.iter().find(|c| c.key == key)?;
    let record = calendar.records.iter().find(|r| r.uid == *uid)?;
    let told = |from: Day, to: Day| events::expand(record, &calendar.zones, &Range { from, to, here }).occurrences;
    // (Not one of days begun before, on still.)
    let begins = |one: &Occurrence| begins_on(one.when, here) >= day;
    let after = [60, 800, FAR].into_iter().find_map(|days| told(day, day.plus(days)).into_iter().find(begins));
    after.or_else(|| [60, 800, FAR].into_iter().find_map(|days| told(day.plus(-days), day).into_iter().last()))
}

/// The day `when` begins on, read by `here`.
fn begins_on(when: When, here: &dyn Zone) -> Day {
    match when {
        When::Days { first, .. } => first,
        When::Timed { start, .. } => values::day_of(zone::wall_of(here, start)),
        When::Floating { start, .. } => values::day_of(start),
    }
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
    /// Events put back here (see `put_back`), as iCalendar has them, kept in a file of their own till the calendar's is
    /// written with them.
    back: Vec<String>,
    /// Those kept there are not read yet (none is written over them till they are).
    back_unread: bool,
    /// Whether that file holds some still that are written: nothing more is written in the calendar's till it is let go of, by
    /// which one taken away from the calendar since is known not to be put back.
    back_over: bool,
    /// Whether what waits is being written.
    writing: bool,
    /// Whether the calendar's file was read since Glance started, and whether it could not be as last looked at (see
    /// `Local::known`, `held`).
    known: bool,
    held: bool,
}

/// Where the events put back are kept meanwhile.
fn back_file() -> (std::path::PathBuf, &'static str) {
    (crate::settings::local_dir().join("calendars"), "back.json")
}

/// Those put back as Glance ran before, and not written with the calendar's file yet, read where they are not: put back
/// before those since, and shown. Whether they are read.
fn read_back(own: &mut Own) -> bool {
    if own.back_unread {
        let (folder, name) = back_file();
        let Ok(kept) = crate::kept::json::<Vec<String>>(&folder.join(name)) else { return false };
        let kept = kept.unwrap_or_default();
        // (One in the calendar is back already, as it was then or changed since.)
        let left: Vec<String> = kept.iter().filter(|text| !own.back.contains(text) && uid_in(text).is_some_and(|uid| of_uid(&own.shown, &uid).is_empty())).cloned().collect();
        left.iter().for_each(|text| again(text)(&mut own.shown));
        own.back.splice(0..0, left);
        own.back_unread = false;
        if own.back != kept {
            own.back_over = !keep_back(own);
        }
    }
    true
}

/// The events put back `own` has kept (none: their file let go of). Whether they are: not over some that could not be read
/// yet.
fn keep_back(own: &Own) -> bool {
    if own.back_unread {
        return false;
    }
    let back = &own.back;
    let (folder, name) = back_file();
    if back.is_empty() && matches!(std::fs::remove_file(folder.join(name)).map_err(|error| error.kind()), Ok(()) | Err(std::io::ErrorKind::NotFound)) {
        return true;
    }
    // (None left, and the file held by another: written as none.)
    let written = std::fs::create_dir_all(&folder).and_then(|()| crate::elevation::write_in_place(&folder, name, &serde_json::to_vec(back).unwrap_or_default()));
    if let Err(error) = &written {
        crate::journal::note(format!("calendar: an event put back is not kept ({error})"));
    }
    written.is_ok()
}

/// The UID of the event `text` holds.
fn uid_in(text: &str) -> Option<String> {
    crate::calendar::ics::read(text.as_bytes()).into_iter().flatten().find(|c| c.name == "VEVENT")?.text("UID")
}

/// The event `text` holds (its series and its times) in a calendar in place of what it has of it.
fn again(text: &str) -> Edit {
    let events: Vec<Component> = crate::calendar::ics::read(text.as_bytes()).into_iter().flatten().filter(|c| c.name == "VEVENT").collect();
    Arc::new(move |calendar: &mut Component| {
        if events.first().and_then(|event| event.text("UID")).is_some_and(|uid| of_uid(calendar, &uid).is_empty()) {
            events.iter().for_each(|event| edit::add(calendar, event.clone()));
        }
    })
}

static OWN: Mutex<Own> = Mutex::new(Own { local: None, shown: Component { name: String::new(), properties: Vec::new(), components: Vec::new() }, waiting: Vec::new(), apart: None, back: Vec::new(), back_unread: true, back_over: false, writing: false, known: false, held: false });
static WRITE: Condvar = Condvar::new();

fn local_name() -> &'static str {
    super::account::lang().pick("本机日历", "This PC")
}

fn publish_own(own: &Own) {
    let problem = own.local.as_ref().and_then(|l| l.problem.clone());
    let state = match problem {
        Some(local::Problem::Unreadable(_)) => State::Problem(super::account::lang().pick("文件无法读取", "The file cannot be read").into()),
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
/// (see `undo`), and what the change made of it.
#[derive(Clone, PartialEq, Debug)]
pub struct Before {
    calendar: String,
    uid: String,
    events: Vec<Component>,
    /// What it is known by from the time it was changed on, where it is two events since (see `edit::Scope::Later`).
    pub fresh: Option<String>,
    /// How many of its times changed on their own are no more, as it does not come at them any longer.
    pub lost: usize,
}

impl Before {
    /// Whether it is of the event `uid` of the calendar `key` (or of what the change made of it).
    pub fn is_of(&self, key: &str, uid: &str) -> bool {
        let uid = known(key, uid);
        self.calendar == key && (known(key, &self.uid) == uid || self.fresh.as_ref().is_some_and(|fresh| known(key, fresh) == uid))
    }

    fn of(calendar: &str, uid: &str, was: &Component, now: &Component, fresh: &str) -> Before {
        let own = |calendar: &Component, uid: &str| of_uid(calendar, uid).iter().filter(|c| c.property("RECURRENCE-ID").is_some() && !c.property("STATUS").is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED"))).count();
        let made = !of_uid(now, fresh).is_empty();
        let lost = own(was, uid).saturating_sub(own(now, uid) + if made { own(now, fresh) } else { 0 });
        Before { calendar: calendar.into(), uid: uid.into(), events: of_uid(was, uid), fresh: made.then(|| fresh.to_string()), lost }
    }
}

/// The event `uid`'s time at `slot` of the calendar `key`, shown `shown`, changed by `change` made to `scope` (see
/// `edit::apply`): shown at once, written after (to the local calendar's file, or sent to the account's calendar). What
/// it was before, to be put back so (see `undo`), none where the calendar may not be written, or the event is not in
/// it.
pub fn change(key: &str, uid: &str, slot: events::Slot, shown: When, scope: edit::Scope, change: edit::Change) -> Option<Before> {
    let fresh = super::account::new_uid_for(key);
    if key != LOCAL {
        // An account's: made there (see `account::change`).
        let mut before = None;
        let changed = super::account::change(key, |calendar| {
            let uid = &known(key, uid);
            let mut now = calendar.clone();
            if edit::apply(&mut now, uid, slot, shown, scope, &change, &fresh) {
                before = Some(Before::of(key, uid, calendar, &now, &fresh));
                *calendar = now;
            }
        });
        return before.filter(|_| changed);
    }
    let mut own = OWN.lock().unwrap();
    if own.local.as_ref().is_some_and(|l| matches!(l.problem, Some(local::Problem::Unreadable(_)))) {
        return None;
    }
    let mut changed = own.shown.clone();
    if !edit::apply(&mut changed, uid, slot, shown, scope, &change, &fresh) {
        return None;
    }
    let before = Before::of(key, uid, &own.shown, &changed, &fresh);
    own.shown = changed;
    let uid = uid.to_string();
    own.waiting.push(Arc::new(move |calendar: &mut Component| {
        // (Whole or not at all: one that cannot be made to the file as it is now leaves it.)
        let mut now = calendar.clone();
        if edit::apply(&mut now, &uid, slot, shown, scope, &change, &fresh) {
            *calendar = now;
        }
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

/// Why an event may not be moved to a calendar (see `movable`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unmovable {
    /// It is the calendar the event is in, or one that may not be written, or the event is not to be moved (it is not
    /// in a calendar that may be written, or only times of its series are written there).
    Closed,
    /// The calendar is hidden (the event would go out of sight).
    Hidden,
    /// Others are invited to it, or a meeting was made for it by its account: kept with them only by its provider's
    /// own move, within its account (`within`: Google's, which has one).
    Invited { within: bool },
    Meeting { within: bool },
    /// A time of a series of Outlook's (Graph gives each alone).
    OutlookSeries,
    /// A repeating event Outlook would not have as it is: by a rule it has not, or with times changed or taken out.
    SeriesToOutlook,
    /// A repeating event in a zone the calendar cannot name (its times would move with that zone's changes).
    Zone,
}

impl Unmovable {
    /// Why, said (none where it needs no telling).
    pub fn said(self, lang: crate::ui::text::Lang) -> Option<&'static str> {
        Some(match self {
            Unmovable::Closed => return None,
            Unmovable::Hidden => lang.pick("该日历已隐藏", "This calendar is hidden"),
            Unmovable::Invited { within: true } => lang.pick("此日程邀请了其他人，只能移到同一账号的日历", "This event has guests. It can move only to a calendar of the same account"),
            Unmovable::Invited { within: false } => lang.pick("此日程邀请了其他人，无法移到其他日历", "This event has guests and can't move to another calendar"),
            Unmovable::Meeting { within: true } => lang.pick("此日程带有在线会议，只能移到同一账号的日历", "This event has an online meeting. It can move only to a calendar of the same account"),
            Unmovable::Meeting { within: false } => lang.pick("此日程带有在线会议，无法移到其他日历", "This event has an online meeting and can't move to another calendar"),
            Unmovable::OutlookSeries => lang.pick("Outlook 中的重复日程无法移到其他日历", "A repeating Outlook event can't move to another calendar"),
            Unmovable::SeriesToOutlook => lang.pick("Outlook 日历无法保存此日程的重复规则", "An Outlook calendar can't hold how this event repeats"),
            Unmovable::Zone => lang.pick("此日程的时区无法写入该日历", "This calendar can't hold this event's time zone"),
        })
    }
}

/// Whether the calendars `a` and `b` are of one account.
fn same_account(a: &str, b: &str) -> bool {
    matches!((a.rsplit_once(':'), b.rsplit_once(':')), (Some((a, _)), Some((b, _))) if a == b)
}

/// Whether the event `uid` of the calendar `from` may be moved whole (its series and its times) to the calendar `to`,
/// as `snapshot` has them: else why not.
///
/// Within a Google account it is moved by Google (kept as it is, those invited with it). Else it is made anew in `to`
/// and taken away from `from`, as a phone's calendar moves one: what was made for it by its account (others invited, a
/// meeting) would not go with it, so it does not move.
pub fn movable(snapshot: &Snapshot, from: &str, uid: &str, to: &str) -> Result<(), Unmovable> {
    let uid = &known(from, uid);
    let find = |key: &str| snapshot.calendars.iter().find(|c| c.key == key);
    let (Some(source), Some(target)) = (find(from), find(to)) else { return Err(Unmovable::Closed) };
    if from == to || !source.writable || !target.writable {
        return Err(Unmovable::Closed);
    }
    if !target.shown {
        return Err(Unmovable::Hidden);
    }
    let Some(record) = source.records.iter().find(|r| r.uid == *uid) else { return Err(Unmovable::Closed) };
    let Some(master) = &record.master else { return Err(Unmovable::Closed) };
    let events: Vec<&Component> = std::iter::once(master).chain(&record.exceptions).collect();
    let marked = |name: &str| events.iter().any(|event| event.property(name).is_some());
    if marked("X-GLANCE-OTHERS") {
        return Err(Unmovable::Closed);
    }
    let google = source.kind == Kind::Google;
    if google && same_account(from, to) {
        return Ok(());
    }
    if marked("X-GLANCE-INVITED") {
        return Err(Unmovable::Invited { within: google });
    }
    if marked("X-GLANCE-MEETING") {
        return Err(Unmovable::Meeting { within: google });
    }
    if marked("X-GLANCE-SERIES") {
        return Err(Unmovable::OutlookSeries);
    }
    let repeats = master.properties.iter().any(|p| p.name == "RRULE" || p.name == "RDATE");
    if repeats && target.kind == Kind::Outlook {
        let whole = record.exceptions.is_empty() && master.property("EXDATE").is_none() && master.property("RDATE").is_none();
        if !whole || super::outlook::recurrence(master).is_none() {
            return Err(Unmovable::SeriesToOutlook);
        }
    }
    if target.kind != Kind::Local {
        portable(events.into_iter().cloned().collect(), &source.zones, repeats).ok_or(Unmovable::Zone)?;
    }
    Ok(())
}

/// The properties that tell an event's times.
const TIMES: [&str; 5] = ["DTSTART", "DTEND", "RECURRENCE-ID", "EXDATE", "RDATE"];

/// `events` with their times in zones an account names (by their IANA names): one in a zone of the calendar's own
/// (`zones`) that has none, as the instant it is. None where that cannot be: a series (`repeats`) in such a zone, or a
/// zone not known.
fn portable(mut events: Vec<Component>, zones: &Zones, repeats: bool) -> Option<Vec<Component>> {
    for event in &mut events {
        let mut properties = Vec::new();
        for property in std::mem::take(&mut event.properties) {
            let zoned = TIMES.contains(&property.name.as_str()) && property.parameter("TZID").is_some();
            if !zoned {
                properties.push(property);
                continue;
            }
            for moment in values::moments(&property) {
                let Moment::Zoned(wall, name) = &moment else {
                    properties.push(values::written(&property.name, &moment));
                    continue;
                };
                let moment = match iana(name) {
                    Some(id) => Moment::Zoned(*wall, id),
                    None if repeats => return None,
                    None => Moment::Utc(zone::instant(zones.zone(name)?.as_ref(), *wall)),
                };
                properties.push(values::written(&property.name, &moment));
            }
        }
        event.properties = properties;
    }
    Some(events)
}

#[cfg(windows)]
fn iana(name: &str) -> Option<String> {
    zone::windows_zones::iana(name)
}

#[cfg(not(windows))]
fn iana(_: &str) -> Option<String> {
    None
}

/// The event `uid` of the calendar `from` moved whole to the calendar `to` (see `movable`): shown at once, written
/// after. What it is known by there (made anew, a UID of its own), none where it may not be moved. Moved to this PC's, it is
/// taken away from where it is only once it is kept on the disk: where it cannot be, it is not moved.
pub fn move_to(from: &str, uid: &str, to: &str) -> Option<String> {
    let uid = &known(from, uid);
    let snapshot = snapshot();
    movable(&snapshot, from, uid, to).ok()?;
    // (Put back here and not written yet, it is kept for that alone: it moves on once it is.)
    if from == LOCAL && OWN.lock().unwrap().back.iter().any(|text| uid_in(text).as_deref() == Some(uid)) {
        return None;
    }
    let find = |key: &str| snapshot.calendars.iter().find(|c| c.key == key);
    let (source, target) = (find(from)?, find(to)?);
    if source.kind == Kind::Google && same_account(from, to) {
        return super::account::move_within(from, uid, to).then(|| uid.to_string());
    }
    let record = source.records.iter().find(|r| r.uid == *uid)?;
    let new_uid = match target.kind {
        Kind::Google => super::remote::new_id(16),
        _ => local::new_uid(),
    };
    let mut events = copied(record, &new_uid);
    if target.kind != Kind::Local {
        let repeats = events[0].properties.iter().any(|p| p.name == "RRULE" || p.name == "RDATE");
        events = portable(events, &source.zones, repeats)?;
    }
    let added = if to == LOCAL {
        let mut own = OWN.lock().unwrap();
        if own.local.as_ref().is_some_and(|l| matches!(l.problem, Some(local::Problem::Unreadable(_)))) {
            return None;
        }
        // (The calendar's file may be long in being written, or be held.)
        if !read_back(&mut own) {
            return None;
        }
        let text = crate::calendar::ics::written(&events);
        own.back.push(text.clone());
        if !keep_back(&own) {
            own.back.pop();
            return None;
        }
        let add = again(&text);
        add(&mut own.shown);
        own.waiting.push(add);
        publish_own(&own);
        WRITE.notify_one();
        true
    } else {
        // An account's: it may refuse it, so what it was moved from has it till it is made there, or takes it back (see
        // `account::Origin`).
        let was: Vec<Component> = std::iter::once(record.master.clone()?).chain(record.exceptions.iter().cloned()).collect();
        let moving = super::account::moving(from, uid, &was);
        let waits = moving.waited_for(from);
        if !super::account::move_in(to, &new_uid, events, moving) {
            return None;
        }
        if let Some(id) = waits {
            super::account::move_out(from, uid, &id);
        }
        from == LOCAL
    };
    if !added {
        return (to != LOCAL).then_some(new_uid);
    }
    let uid_taken = uid.to_string();
    if from == LOCAL {
        change_local(Arc::new(move |calendar: &mut Component| local::remove(calendar, &uid_taken)));
    } else {
        super::account::change(from, move |calendar| local::remove(calendar, &uid_taken));
    }
    Some(new_uid)
}

/// The event `events` (its series and its times) in the calendar `key` again, which it was moved from: on this PC where
/// that calendar is no more. Whether it is there for good: kept by its account, or here in a file of its own till the
/// local calendar's is written with it (see `start`), whatever comes of that.
pub(super) fn put_back(key: &str, events: Vec<Component>) -> bool {
    if events.is_empty() {
        return true;
    }
    let text = crate::calendar::ics::written(&events);
    let edit = again(&text);
    if key != LOCAL {
        if let Some(kept) = super::account::put_back(key, |calendar| edit(calendar)) {
            return kept;
        }
    }
    let mut own = OWN.lock().unwrap();
    if !read_back(&mut own) {
        return false;
    }
    if !own.back.contains(&text) {
        own.back.push(text);
        if !keep_back(&own) {
            own.back.pop();
            return false;
        }
    }
    edit(&mut own.shown);
    own.waiting.push(edit);
    publish_own(&own);
    WRITE.notify_one();
    true
}

/// The events of `record` (its series first, then its times) as they are made anew by `uid`: a time Google gave as
/// taken out of the series (cancelled) written as one (an EXDATE), what tells them with their provider left behind.
fn copied(record: &events::Record, uid: &str) -> Vec<Component> {
    let mut master = record.master.clone().expect("a series to move");
    let mut times = Vec::new();
    for exception in &record.exceptions {
        let cancelled = exception.property("STATUS").is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED"));
        match exception.property("RECURRENCE-ID").and_then(values::moment) {
            Some(at) if cancelled => master.properties.push(values::written("EXDATE", &at)),
            _ => times.push(exception.clone()),
        }
    }
    let mut events: Vec<Component> = std::iter::once(master).chain(times).collect();
    for event in &mut events {
        event.properties.retain(|p| p.name != "X-GLANCE-ID");
        local::set(event, "UID", Some(local::property("UID", uid)));
    }
    events
}

/// A time of an event found again as it is now: its calendar, the time, whether its event repeats, and how, and whether
/// it may be changed from that time on (see `edit::splits`).
pub struct Found {
    pub calendar: Calendar,
    pub occurrence: Occurrence,
    pub repeats: bool,
    pub series: Option<edit::Series>,
    pub splits: bool,
}

/// The time at `slot` of the event `uid` in the calendar `key`, last known to be `when` (where its exception moved it),
/// as it is seen (see `seen`), its days read by `here`.
pub fn find(key: &str, uid: &str, slot: events::Slot, when: When, here: &dyn Zone) -> Option<Found> {
    let uid = &known(key, uid);
    let snapshot = seen();
    let calendar = snapshot.calendars.iter().find(|c| c.key == key)?;
    let record = calendar.records.iter().find(|r| r.uid == *uid)?;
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
    let repeats = record.master.as_ref().is_some_and(edit::repeats);
    Some(Found { calendar: calendar.clone(), occurrence, repeats, series: edit::series(record, &calendar.zones, slot, false), splits: edit::splits(record) })
}

/// The event changed put back as it was `before` the change (its series and exceptions as they were written then).
pub fn undo(before: Before) {
    let calendar = before.calendar.clone();
    let put_back = move |calendar: &mut Component| {
        // (Known by another id since, as its provider made it.)
        let uid = known(&before.calendar, &before.uid);
        let made = before.fresh.as_ref().map(|fresh| known(&before.calendar, fresh));
        calendar.components.retain(|c| !(c.name == "VEVENT" && c.property("UID").is_some_and(|p| p.value.trim() == uid || Some(p.value.trim()) == made.as_deref())));
        calendar.components.extend(before.events.iter().cloned().map(|mut event| {
            local::set(&mut event, "UID", Some(local::property("UID", &uid)));
            event
        }));
    };
    if calendar != LOCAL {
        super::account::change(&calendar, put_back);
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
        let mut local = Local::open(Folder { path: crate::settings::config_dir(), apart: crate::update::language().pick("（冲突副本）", " (conflicted copy)") });
        own.shown = local.calendar().clone();
        (own.known, own.held) = (local.known, local.held);
        own.apart = local.apart.take();
        own.local = Some(local);
        // (Read again below, where it cannot be now.)
        read_back(&mut own);
        for text in own.back.clone() {
            again(&text)(&mut own.shown);
        }
        publish_own(&own);
    }
    told();
    let mut unwritten = false;
    let _ = std::thread::Builder::new().name("glance: calendar".into()).spawn(move || loop {
        // (Not written the last time, it is tried again in a while.)
        let own = match unwritten {
            true => WRITE.wait_timeout(OWN.lock().unwrap(), AGAIN).unwrap().0,
            false => WRITE.wait_timeout_while(OWN.lock().unwrap(), LOOK, |own| own.waiting.is_empty()).unwrap().0,
        };
        if turn(own, &mut unwritten) {
            told();
        }
    });
}

/// What waits written, or, nothing waiting, the file looked at again. Whether what is shown may be another, and whether what
/// waits is `unwritten` still, to be tried again in a while.
fn turn(mut own: std::sync::MutexGuard<Own>, unwritten: &mut bool) -> bool {
    // (Nothing before it is known what is to be put back, nor before what was is let go of: see `Own::back_over`.)
    let is_read = read_back(&mut own);
    own.back_over = own.back_over && !keep_back(&own);
    if !is_read || own.back_over {
        *unwritten = true;
        return false;
    }
    if own.waiting.is_empty() && own.back.is_empty() {
        *unwritten = false;
        // Looked at again: read where it changed outside (and nothing waits to be written over it).
        let changed = own.local.as_mut().is_some_and(Local::refresh);
        (own.known, own.held) = own.local.as_ref().map_or((false, false), |local| (local.known, local.held));
        if let Some(copy) = own.local.as_mut().and_then(|local| local.apart.take()) {
            own.apart = Some(copy);
        }
        if changed {
            own.shown = own.local.as_ref().unwrap().calendar().clone();
            publish_own(&own);
        }
        return changed;
    }
    // (Those put back first: what was changed here since is so of them.)
    let back = own.back.clone();
    let changes = std::mem::take(&mut own.waiting);
    let waiting: Vec<Edit> = back.iter().map(|text| again(text)).chain(changes.iter().cloned()).collect();
    let mut local = own.local.take().expect("opened by start");
    own.writing = true;
    drop(own);
    let written = local.change(|calendar| {
        for edit in &waiting {
            edit(calendar);
        }
    });
    let mut own = OWN.lock().unwrap();
    own.writing = false;
    if let Ok(Written::Apart(name, _)) = &written {
        own.apart = Some(name.clone());
    }
    if let Err(problem) = &written {
        if !*unwritten {
            crate::journal::note(format!("calendar: not written ({problem:?})"));
        }
    }
    // (Its file held, its disk full, or what is there no calendar now: what was changed here stays, before what was since, till
    // it is written.)
    *unwritten = written.is_err();
    if *unwritten {
        own.waiting.splice(0..0, changes);
    }
    // (Changed outside meanwhile, they are in the copy beside it alone: put back in it as it is now, next.)
    if matches!(written, Ok(Written::Done(_))) && !back.is_empty() {
        own.back.retain(|text| !back.contains(text));
        own.back_over = !keep_back(&own);
    }
    // Shown as written (or as the file is now, those put back tried again in a while), with what was changed here
    // since.
    own.shown = local.calendar().clone();
    for edit in own.back.iter().map(|text| again(text)).chain(own.waiting.clone()).collect::<Vec<_>>() {
        edit(&mut own.shown);
    }
    (own.known, own.held) = (local.known, local.held);
    own.local = Some(local);
    publish_own(&own);
    drop(own);
    WRITTEN.notify_all();
    true
}

/// Glance going: what was changed in the local calendar is waited for to be written, till `until`. Where it cannot be by then,
/// the calendar as it is shown is put beside Glance's settings, in "unsaved notes", not lost with it (and said so in the journal).
pub fn ends(until: std::time::Instant) {
    own_ends(until);
    super::account::ends(until);
}

fn own_ends(until: std::time::Instant) {
    let mut own = OWN.lock().unwrap();
    loop {
        if own.waiting.is_empty() && !own.writing {
            return;
        }
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break;
        }
        // (Tried at once, not in a while: see `start`.)
        WRITE.notify_one();
        own = WRITTEN.wait_timeout(own, left.min(ENDS_AGAIN)).unwrap().0;
    }
    let shown = crate::calendar::ics::written(std::slice::from_ref(&own.shown));
    drop(own);
    let (path, put) = crate::notes::store::put_aside(&crate::notes::aside(), local::FILE, &shown);
    crate::journal::note(match put {
        Ok(()) => format!("calendar: what was changed could not be written; the calendar is in {}", path.display()),
        Err(error) => format!("calendar: what was changed could not be written, nor put in {} ({error})", path.display()),
    });
}

/// Told as the local calendar was written, or could not be.
static WRITTEN: Condvar = Condvar::new();
/// How often it is tried again as Glance goes.
const ENDS_AGAIN: std::time::Duration = std::time::Duration::from_millis(200);

const LOOK: std::time::Duration = std::time::Duration::from_secs(20);
/// How long after the local calendar could not be written it is tried again (or as another change is made).
const AGAIN: std::time::Duration = std::time::Duration::from_secs(5);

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
        if matches!(calendar.state, State::Stale(_)) && calendar.as_last {
            found.was.push(calendar.key.clone());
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

/// The calendars, and those the reminders are to take as not read (see `awaited`) and as read last (see `as_before`), all of one
/// moment: what is asked after the calendars were published again is not of them.
pub fn standing() -> (Arc<Snapshot>, Vec<String>, Vec<String>) {
    loop {
        let shown = snapshot();
        let (unread, was) = (awaited(&shown), as_before());
        if snapshot().generation == shown.generation {
            return (shown, unread, was);
        }
    }
}

/// The calendars shown as they were read last though nothing says so where they are shown, those of an account by its key: this
/// PC's own, its file held by another program, and an account's not asked for since Glance started (see `remind::Events::was`).
pub fn as_before() -> Vec<String> {
    let held = OWN.lock().unwrap().held;
    held.then(|| LOCAL.to_string()).into_iter().chain(super::account::not_asked()).collect()
}

/// What the user has that `snapshot` does not hold yet, as Glance has not read it since it started: this PC's own calendar, a
/// calendar subscribed to, all those of an account (see `remind::Events::unread`).
pub fn awaited(snapshot: &Snapshot) -> Vec<String> {
    let known = OWN.lock().unwrap().known;
    let there = |key: &str| snapshot.calendars.iter().any(|calendar| calendar.key == key) && (key != LOCAL || known);
    let calendars = std::iter::once(LOCAL.to_string()).chain(super::subscribe::followed());
    calendars.filter(|key| !there(key)).chain(super::account::awaited()).collect()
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

/// In a test, the event `uid` put in the local calendar by it gone, and all that waits.
#[cfg(test)]
pub(super) fn forget_put_back(uid: &str) {
    let mut own = OWN.lock().unwrap();
    assert!(read_back(&mut own));
    own.waiting.clear();
    own.back.clear();
    assert!(keep_back(&own));
    local::remove(&mut own.shown, uid);
    publish_own(&own);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::ics;

    /// An event put back in the local calendar as an account is disconnected asks nothing of the settings, whose lock is
    /// held then, and is kept in a file of its own till the calendar's is written with it.
    #[test]
    fn an_event_put_back_is_kept_till_it_is_written() {
        let _one = crate::pretending();
        // (No app here to ask its settings of: asked, it would fail.)
        crate::calendar::account::follow_settings(&crate::settings::Settings::default());
        OWN.lock().unwrap().back.clear();
        let event = ics::read(b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:back-1\r\nSUMMARY:b\r\nDTSTART:20261207T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n").unwrap().remove(0).components;
        assert!(put_back(LOCAL, event));
        let (folder, name) = back_file();
        let kept: Vec<String> = serde_json::from_slice(&std::fs::read(folder.join(name)).unwrap()).unwrap();
        assert!(kept.len() == 1 && kept[0].contains("back-1"));
        let mut empty = Component { name: "VCALENDAR".into(), properties: Vec::new(), components: Vec::new() };
        again(&kept[0])(&mut empty);
        again(&kept[0])(&mut empty);
        assert_eq!(empty.components.len(), 1, "once, however often");
        let mut own = OWN.lock().unwrap();
        // Glance started again, one kept that cannot be read (another program holds the file) is not written over, and is
        // put back once it can be, before one put back meanwhile.
        (own.back, own.waiting, own.shown, own.back_unread) = (Vec::new(), Vec::new(), empty.clone(), true);
        own.shown.components.clear();
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::File::options().read(true).share_mode(0).open(folder.join(name)).unwrap();
        assert!(!read_back(&mut own));
        let meanwhile = kept[0].replace("back-1", "back-2");
        own.back.push(meanwhile.clone());
        assert!(!keep_back(&own));
        drop(held);
        assert!(!keep_back(&own) && read_back(&mut own));
        assert_eq!(own.back, [kept[0].clone(), meanwhile]);
        assert_eq!(own.shown.components.len(), 1);
        let now: Vec<String> = serde_json::from_slice(&std::fs::read(folder.join(name)).unwrap()).unwrap();
        assert_eq!(now, own.back);
        (own.back, own.waiting, own.shown) = Default::default();
        assert!(keep_back(&own) && !folder.join(name).exists());
    }

    /// An event put back is put back once, and never over what became of it since: the file it is kept in held as the calendar's is
    /// written, nothing more is written there till it is let go of. The calendar's own held as Glance starts, what is in it is
    /// known only as it is read.
    #[test]
    fn an_event_put_back_is_never_over_a_newer_one() {
        use std::os::windows::fs::OpenOptionsExt;
        let _one = crate::pretending();
        let path = crate::test_path("calendar-put-back");
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let open = || Local::open(Folder { path: path.clone(), apart: " (apart)" });
        let hold = |path: std::path::PathBuf| std::fs::File::options().read(true).share_mode(0).open(path).unwrap();
        let empty = || Component { name: "VCALENDAR".into(), properties: Vec::new(), components: Vec::new() };
        let begun = |local: Local| {
            let mut own = OWN.lock().unwrap();
            (own.back, own.waiting, own.shown, own.back_unread, own.back_over) = (Vec::new(), Vec::new(), local.calendar().clone(), true, false);
            own.local = Some(local);
        };
        let mut unwritten = false;
        let mut turns = |times: usize| {
            for _ in 0..times {
                turn(OWN.lock().unwrap(), &mut unwritten);
            }
        };
        let titled = |to: &'static str| -> Edit { Arc::new(move |calendar| calendar.components.iter_mut().filter(|c| c.name == "VEVENT").for_each(|c| local::set(c, "SUMMARY", Some(local::property("SUMMARY", to))))) };
        let written = || std::fs::read_to_string(path.join(local::FILE)).unwrap_or_default();
        let (folder, name) = back_file();
        let back = folder.join(name);
        let _ = std::fs::remove_file(&back);
        begun(open());
        let event = ics::read(b"BEGIN:VEVENT\r\nUID:back-3\r\nSUMMARY:before\r\nDTSTART:20261207T090000Z\r\nEND:VEVENT\r\n").unwrap().remove(0);
        assert!(put_back(LOCAL, vec![event]));
        let as_kept = std::fs::read(&back).unwrap();
        let held = hold(back.clone());
        turns(1);
        assert!(written().contains("SUMMARY:before"));
        change_local(titled("since"));
        turns(3);
        assert!(!written().contains("since"), "written with the one put back still kept");
        drop(held);
        turns(2);
        assert!(written().contains("SUMMARY:since") && !back.exists());
        // One an earlier run left kept, the calendar's file held as Glance starts.
        std::fs::write(&back, &as_kept).unwrap();
        let held = hold(path.join(local::FILE));
        begun(open());
        turns(2);
        drop(held);
        turns(2);
        assert!(written().contains("SUMMARY:since") && !written().contains("before") && !back.exists(), "{}", written());
        // Kept nowhere, it is not shown, and is put back once it can be.
        std::fs::write(&back, "[]").unwrap();
        let held = hold(back.clone());
        let another = || vec![ics::read(b"BEGIN:VEVENT\r\nUID:back-4\r\nSUMMARY:another\r\nDTSTART:20261207T090000Z\r\nEND:VEVENT\r\n").unwrap().remove(0)];
        assert!(!put_back(LOCAL, another()) && of_uid(&OWN.lock().unwrap().shown, "back-4").is_empty());
        drop(held);
        assert!(put_back(LOCAL, another()) && of_uid(&OWN.lock().unwrap().shown, "back-4").len() == 1);
        turns(2);
        assert!(written().contains("back-4") && !back.exists());
        let mut own = OWN.lock().unwrap();
        (own.local, own.shown) = (None, empty());
        publish_own(&own);
        drop(own);
        std::fs::remove_dir_all(&path).unwrap();
    }

    /// What waits to be written as Glance goes and cannot be is put aside, the calendar as it was shown.
    #[test]
    fn what_is_not_written_as_glance_goes_is_put_aside() {
        let _one = crate::pretending();
        let aside = || std::fs::read_dir(crate::notes::aside()).into_iter().flatten().flatten().filter_map(|entry| std::fs::read_to_string(entry.path()).ok()).filter(|text| text.contains("UID:goes-1")).count();
        let soon = || std::time::Instant::now() + std::time::Duration::from_millis(50);
        ends(soon());
        assert_eq!(aside(), 0);
        let event = ics::read(b"BEGIN:VEVENT\r\nUID:goes-1\r\nDTSTART:20261207T090000Z\r\nEND:VEVENT\r\n").unwrap().remove(0);
        assert!(add(LOCAL, event));
        ends(soon());
        assert_eq!(aside(), 1);
        let mut own = OWN.lock().unwrap();
        own.waiting.clear();
        local::remove(&mut own.shown, "goes-1");
        publish_own(&own);
    }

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
        let mut stale = calendar("b", weekly);
        stale.state = State::Stale("not reached".into());
        let snapshot = Snapshot { calendars: vec![calendar("a", &format!("{meet}{trip}{far}")), stale, hidden, reading], generation: 1 };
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
        assert_eq!((found.unread, found.was), (vec!["r".to_string()], vec!["b".to_string()]));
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

    /// An event moves to any calendar that may be written and is shown, its account's or another's: what its account
    /// made for it (others invited, a meeting) only within a Google account (Google moves it, they go with it), never
    /// out of Outlook, a series into Outlook where it can have it as it is, and none out of it.
    #[test]
    fn an_event_moves_where_what_it_holds_can_go_with_it() {
        let events = "BEGIN:VEVENT\r\nUID:plain\r\nSUMMARY:a\r\nDTSTART:20261205T160000Z\r\nDTEND:20261205T170000Z\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:guests\r\nDTSTART:20261205T160000Z\r\nX-GLANCE-INVITED:TRUE\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:meet\r\nDTSTART:20261205T160000Z\r\nX-GLANCE-MEETING:TRUE\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:weekly\r\nDTSTART:20261205T160000Z\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:some\r\nDTSTART:20261205T160000Z\r\nRRULE:FREQ=WEEKLY\r\nEXDATE:20261212T160000Z\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:hourly\r\nDTSTART:20261205T160000Z\r\nRRULE:FREQ=HOURLY\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:theirs\r\nDTSTART:20261205T160000Z\r\nX-GLANCE-OTHERS:TRUE\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:alone\r\nRECURRENCE-ID:20261205T160000Z\r\nDTSTART:20261205T170000Z\r\nEND:VEVENT\r\n";
        let of = |key: &str, kind: Kind, writable: bool, text: &str| {
            let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{text}END:VCALENDAR\r\n");
            Calendar::of(key, key, 0, kind, writable, &ics::read(text.as_bytes()).unwrap()[0], State::Ready)
        };
        let mut hidden = of("acc-c:1", Kind::Google, true, "");
        hidden.shown = false;
        let outlook = "BEGIN:VEVENT\r\nUID:o-guests\r\nDTSTART:20261205T160000Z\r\nX-GLANCE-INVITED:TRUE\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:o-time\r\nDTSTART:20261205T160000Z\r\nX-GLANCE-SERIES:TRUE\r\nEND:VEVENT\r\n";
        let snapshot = Snapshot {
            calendars: vec![
                of("acc-a:1", Kind::Google, true, events),
                of("acc-a:2", Kind::Google, true, ""),
                of("acc-b:1", Kind::Google, true, ""),
                of(LOCAL, Kind::Local, true, ""),
                of("acc-o:1", Kind::Outlook, true, outlook),
                of("acc-o:2", Kind::Outlook, true, ""),
                of("subscribed", Kind::Subscription, false, ""),
                hidden,
            ],
            generation: 1,
        };
        let to = |uid: &str, key: &str| movable(&snapshot, if uid.starts_with("o-") { "acc-o:1" } else { "acc-a:1" }, uid, key);
        for key in ["acc-a:2", "acc-b:1", LOCAL, "acc-o:1"] {
            assert_eq!(to("plain", key), Ok(()), "{key}");
        }
        assert_eq!(to("plain", "acc-a:1"), Err(Unmovable::Closed));
        assert_eq!(to("plain", "subscribed"), Err(Unmovable::Closed));
        assert_eq!(to("plain", "acc-c:1"), Err(Unmovable::Hidden));
        assert_eq!(to("theirs", "acc-a:2"), Err(Unmovable::Closed));
        assert_eq!(to("alone", "acc-b:1"), Err(Unmovable::Closed));
        assert_eq!(to("guests", "acc-a:2"), Ok(()));
        assert_eq!(to("meet", "acc-a:2"), Ok(()));
        assert_eq!(to("guests", "acc-b:1"), Err(Unmovable::Invited { within: true }));
        assert_eq!(to("guests", LOCAL), Err(Unmovable::Invited { within: true }));
        assert_eq!(to("meet", "acc-o:1"), Err(Unmovable::Meeting { within: true }));
        assert_eq!(to("o-guests", "acc-o:2"), Err(Unmovable::Invited { within: false }));
        assert_eq!(to("o-time", LOCAL), Err(Unmovable::OutlookSeries));
        assert_eq!(to("weekly", "acc-b:1"), Ok(()));
        // (Into Outlook where it has such a rule, with no time taken out of it.)
        assert_eq!(to("weekly", "acc-o:1"), Ok(()));
        assert_eq!(to("some", "acc-o:1"), Err(Unmovable::SeriesToOutlook));
        assert_eq!(to("hourly", "acc-o:1"), Err(Unmovable::SeriesToOutlook));
        assert_eq!(to("hourly", LOCAL), Ok(()));
        assert!(Unmovable::Invited { within: true }.said(crate::ui::text::Lang::Zh).is_some() && Unmovable::Closed.said(crate::ui::text::Lang::Zh).is_none());
    }

    /// An event made anew in another calendar is its series and its times by a UID of its own, a time its provider
    /// gave as taken out of the series written as one, its provider's id for a time left behind. Its times are in zones
    /// an account names: a Windows name by its IANA one, a zone of the calendar's own that has none as the instant it
    /// is, where it is no series (a series in one does not move to an account).
    #[test]
    fn an_event_made_anew_elsewhere_is_its_series_and_its_times_in_zones_named() {
        let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n\
            BEGIN:VTIMEZONE\r\nTZID:Own\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0300\r\nTZOFFSETTO:+0300\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
            BEGIN:VEVENT\r\nUID:s1\r\nDTSTART;TZID=China Standard Time:20261207T100000\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:s1\r\nRECURRENCE-ID;TZID=China Standard Time:20261214T100000\r\nDTSTART;TZID=China Standard Time:20261215T140000\r\nX-GLANCE-ID:s1_20261214T020000Z\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:s1\r\nRECURRENCE-ID;TZID=China Standard Time:20261221T100000\r\nDTSTART;TZID=China Standard Time:20261221T100000\r\nSTATUS:CANCELLED\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:own\r\nDTSTART;TZID=Own:20261207T100000\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:own-weekly\r\nDTSTART;TZID=Own:20261207T100000\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let calendar = Calendar::of(LOCAL, LOCAL, 0, Kind::Local, true, &ics::read(text.as_bytes()).unwrap()[0], State::Ready);
        let record = |uid: &str| calendar.records.iter().find(|r| r.uid == uid).unwrap();
        let events = copied(record("s1"), "n1");
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|e| e.text("UID").as_deref() == Some("n1") && e.property("X-GLANCE-ID").is_none()));
        let exdates: Vec<Moment> = events[0].properties.iter().filter(|p| p.name == "EXDATE").filter_map(values::moment).collect();
        assert_eq!(exdates, [Moment::Zoned(values::wall(day(2026, 12, 21), 10 * 3600), "China Standard Time".into())]);
        let named = portable(events, &calendar.zones, true).unwrap();
        let start = named[0].property("DTSTART").and_then(values::moment);
        assert_eq!(start, Some(Moment::Zoned(values::wall(day(2026, 12, 7), 10 * 3600), "Asia/Shanghai".into())));
        assert_eq!(named[1].property("RECURRENCE-ID").and_then(values::moment), Some(Moment::Zoned(values::wall(day(2026, 12, 14), 10 * 3600), "Asia/Shanghai".into())));
        let own = portable(copied(record("own"), "n2"), &calendar.zones, false).unwrap();
        assert_eq!(own[0].property("DTSTART").and_then(values::moment), Some(Moment::Utc(values::wall(day(2026, 12, 7), 7 * 3600))));
        assert!(portable(copied(record("own-weekly"), "n3"), &calendar.zones, true).is_none());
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
