//! Google and Outlook accounts connected for their calendars: each read and kept up to date on a thread of its own, its
//! calendars shown as the others are (see `store`), and a change made to one of its events in Glance shown at once and
//! sent after, in the order made, kept on this PC till it is (an outbox, so a change made offline, or before Glance
//! quits, is not lost).
//!
//! The settings name each account (its key, whose it is, the address it is known by). What is kept of it is on this PC
//! alone, in Glance's local folder: its refresh token protected for this Windows user (see `secret`), and its calendars
//! as last read with the changes not sent yet. Disconnected, all of it goes, and Google is told to take its token back.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::events::{self, Zones};
use super::ics::{self, Component};
use super::oauth::{self, Provider, Tokens, Why};
use super::remote::Failure;
use super::store::{self, Calendar, Kind, State};
use super::{google, outlook, values};
use crate::settings::CalendarAccount;
use crate::todo::Day;

/// How often an account's calendars are read again, and how soon after a reading failed.
const EVERY: Duration = Duration::from_secs(5 * 60);
const RETRY: Duration = Duration::from_secs(60);
/// The window of days a calendar is kept of: from this many days before today up to this many after. Read whole again
/// once today has moved this far past where the window was read from.
const BEFORE: i64 = 60;
const AFTER: i64 = 400;
const MOVED: i64 = 30;
/// What a refresh token is protected with (see `secret`).
const ENTROPY: &[u8] = b"Glance calendar account";

/// The folder an account's files are kept in (with the calendars subscribed to), and the name there of its file of
/// `kind`.
fn folder() -> PathBuf {
    crate::settings::local_dir().join("calendars")
}

fn file(key: &str, kind: &str) -> String {
    format!("{}.{kind}", key.replace(':', "-"))
}

/// A calendar of an account as kept: its id with the provider, name and colour, whether it is the account's own and
/// may be written, the cursor its next reading goes on from, the day its window was read from, and its events as the
/// provider gave them (by their ids).
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
struct KeptCalendar {
    id: String,
    name: String,
    colour: u32,
    primary: bool,
    writable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    from: i64,
    events: BTreeMap<String, Value>,
}

/// A change made in Glance and not sent yet: to the calendar (its id with the provider) and the event `uid`, what the
/// event was (none: it is new) and what it is to be (none: taken away), each as iCalendar writes it, and when it was
/// made (seconds since 1970).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct Op {
    calendar: String,
    uid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<String>,
    #[serde(default)]
    at: u64,
}

/// How long an event taken away waits before it is taken away with the provider: as long as it may be put back (the
/// lane's undo lasts five seconds), and a second more.
const UNDO: u64 = 6;

fn now_seconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

impl Op {
    fn before(&self) -> Option<Component> {
        self.before.as_deref().and_then(event_of)
    }

    fn after(&self) -> Option<Component> {
        self.after.as_deref().and_then(event_of)
    }
}

/// The event `text` (one VEVENT as iCalendar writes it) holds.
fn event_of(text: &str) -> Option<Component> {
    ics::read(text.as_bytes()).ok()?.into_iter().find(|c| c.name == "VEVENT")
}

/// What is kept of an account: its calendars, the changes not sent yet (in the order made), and the colours chosen in
/// Glance for Outlook's events (by their ids: Outlook keeps none of its own per event).
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
struct Kept {
    calendars: Vec<KeptCalendar>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    outbox: Vec<Op>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    colours: BTreeMap<String, u8>,
}

fn kept_of(key: &str) -> Kept {
    std::fs::read(folder().join(file(key, "json"))).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn keep(key: &str, kept: &Kept) {
    let dir = folder();
    let written = std::fs::create_dir_all(&dir).and_then(|()| crate::elevation::write_in_place(&dir, &file(key, "json"), &serde_json::to_vec(kept).unwrap_or_default()));
    if let Err(error) = written {
        crate::journal::note(format!("calendar: an account not kept ({error})"));
    }
}

/// The refresh token kept of the account `key`.
fn token_of(key: &str) -> Option<String> {
    crate::secret::unprotect_text(std::fs::read_to_string(folder().join(file(key, "token"))).ok()?.trim(), ENTROPY)
}

fn keep_token(key: &str, refresh: &str) -> bool {
    let dir = folder();
    let Some(protected) = crate::secret::protect_text(refresh, ENTROPY) else { return false };
    std::fs::create_dir_all(&dir).and_then(|()| crate::elevation::write_in_place(&dir, &file(key, "token"), protected.as_bytes())).is_ok()
}

/// All that is kept of the account `key` let go of.
fn forget(key: &str) {
    for kind in ["json", "token"] {
        let _ = std::fs::remove_file(folder().join(file(key, kind)));
    }
}

/// The key a calendar of the account `account` is known by in Glance: made of its id with the provider (which does not
/// change), never the id itself (an address, often).
fn calendar_key(account: &str, id: &str) -> String {
    let digest = crate::serif::sha256(id.as_bytes()).expect("SHA-256");
    format!("{account}:{}", &crate::secret::hex(&digest)[..16])
}

/// What an account is known by: whose it is, made one-way (the provider's own name for it is never written).
fn who_key(who: &oauth::Who) -> String {
    crate::secret::hex(&crate::serif::sha256(who.id.as_bytes()).expect("SHA-256")[..16])
}

fn provider_kind(provider: Provider) -> Kind {
    match provider {
        Provider::Google => Kind::Google,
        Provider::Microsoft => Kind::Outlook,
    }
}

/// How an account is: read, being read, waiting to be signed in to again, or failing to be read (why).
#[derive(Clone, PartialEq, Debug)]
enum Standing {
    Reading,
    Ready,
    SignInAgain,
    Failing(String),
}

/// An account as it runs: as the settings name it, what is kept of it, its calendars as shown (each with the changes
/// not sent yet), the token calls are made with now, and how it is.
struct Live {
    account: CalendarAccount,
    kept: Kept,
    shown: HashMap<String, Component>,
    access: Option<(String, Instant)>,
    standing: Standing,
    /// Whether it is to be read now (a change made, a sign-in done again), and whether it was disconnected.
    nudged: bool,
    gone: bool,
}

struct Account {
    live: Mutex<Live>,
    wake: Condvar,
}

static ACCOUNTS: Mutex<Vec<Arc<Account>>> = Mutex::new(Vec::new());
/// Told when what is shown changes (see `start`).
static TOLD: Mutex<Option<Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);

fn told() {
    let told = TOLD.lock().unwrap().clone();
    if let Some(told) = told {
        told();
    }
}

/// The accounts' calendars read from now on, `told` after each change to what is shown (see `follow_settings`, which
/// starts each account's thread).
pub fn start(told: impl Fn() + Send + Sync + 'static) {
    *TOLD.lock().unwrap() = Some(Arc::new(told));
    let settings = crate::app().settings.lock().unwrap().clone();
    follow_settings(&settings);
}

/// The accounts as `settings` have them: one added read (on a thread of its own), one taken away disconnected.
pub fn follow_settings(settings: &crate::settings::Settings) {
    if TOLD.lock().unwrap().is_none() {
        return;
    }
    let mut accounts = ACCOUNTS.lock().unwrap();
    accounts.retain(|account| {
        let mut live = account.live.lock().unwrap();
        let stays = settings.calendar_accounts.iter().any(|a| a.key == live.account.key);
        if !stays {
            live.gone = true;
            account.wake.notify_one();
        }
        stays
    });
    for wanted in &settings.calendar_accounts {
        let known = accounts.iter().any(|account| account.live.lock().unwrap().account.key == wanted.key);
        if known {
            continue;
        }
        let account = Arc::new(Account {
            live: Mutex::new(Live { account: wanted.clone(), kept: kept_of(&wanted.key), shown: HashMap::new(), access: None, standing: Standing::Reading, nudged: true, gone: false }),
            wake: Condvar::new(),
        });
        {
            let mut live = account.live.lock().unwrap();
            if !live.kept.calendars.is_empty() {
                live.standing = Standing::Ready;
            }
            publish(&mut live);
        }
        told();
        let running = account.clone();
        let _ = std::thread::Builder::new().name("glance: calendar account".into()).spawn(move || run(running));
        accounts.push(account);
    }
}

/// The account of the calendar `key` (one of an account's: `account:…`).
fn account_of(key: &str) -> Option<Arc<Account>> {
    let account = key.rsplit_once(':')?.0;
    ACCOUNTS.lock().unwrap().iter().find(|a| a.live.lock().unwrap().account.key == account).cloned()
}

/// A calendar as shown: its events as last read, with the changes not sent yet made to them.
fn shown_of(kept: &Kept, calendar: &KeptCalendar, provider: Provider) -> Component {
    let mut shown = match provider {
        Provider::Google => google::calendar_of(&calendar.events),
        Provider::Microsoft => outlook::calendar_of(&calendar.events, &kept.colours),
    };
    for op in kept.outbox.iter().filter(|op| op.calendar == calendar.id) {
        let zones = Zones::of(&shown);
        let key = op.before().or_else(|| op.after()).map(|event| event_key(&event, &zones));
        if let Some(key) = key {
            shown.components.retain(|c| !(c.name == "VEVENT" && event_key(c, &zones) == key));
        }
        if let Some(after) = op.after() {
            shown.components.push(after);
        }
    }
    shown
}

/// What tells an event from others in a calendar: its UID, and the time of its series it is the exception for.
fn event_key(event: &Component, zones: &Zones) -> (String, Option<events::Slot>) {
    let uid = event.property("UID").map(|p| p.value.trim().to_string()).unwrap_or_default();
    let recurrence = event.property("RECURRENCE-ID").and_then(values::moment).and_then(|m| events::slot_of(&m, zones));
    (uid, recurrence)
}

/// The changes `after` makes to `before` (two of a calendar's states), event by event: what each was and is to be.
fn changes(before: &Component, after: &Component) -> Vec<(String, Option<Component>, Option<Component>)> {
    let (zones_before, zones_after) = (Zones::of(before), Zones::of(after));
    let events_of = |calendar: &Component, zones: &Zones| -> Vec<((String, Option<events::Slot>), Component)> {
        calendar.components.iter().filter(|c| c.name == "VEVENT").map(|c| (event_key(c, zones), c.clone())).collect()
    };
    let (was, now) = (events_of(before, &zones_before), events_of(after, &zones_after));
    let mut found = Vec::new();
    for (key, event) in &now {
        match was.iter().find(|(k, _)| k == key) {
            Some((_, old)) if old == event => {}
            Some((_, old)) => found.push((key.0.clone(), Some(old.clone()), Some(event.clone()))),
            None => found.push((key.0.clone(), None, Some(event.clone()))),
        }
    }
    for (key, event) in &was {
        if !now.iter().any(|(k, _)| k == key) {
            found.push((key.0.clone(), Some(event.clone()), None));
        }
    }
    found
}

/// The calendars of `live` published as they are shown.
fn publish(live: &mut Live) {
    let provider = live.account.provider;
    let state = match &live.standing {
        Standing::Ready => State::Ready,
        Standing::Reading => State::Reading,
        Standing::SignInAgain => State::Stale(Why::SignInAgain.said(crate::update::language())),
        Standing::Failing(why) => State::Stale(why.clone()),
    };
    let mut shown = HashMap::new();
    for calendar in &live.kept.calendars {
        let component = shown_of(&live.kept, calendar, provider);
        let key = calendar_key(&live.account.key, &calendar.id);
        let mut published = Calendar::of(&key, &calendar.name, calendar.colour, provider_kind(provider), calendar.writable, &component, state.clone());
        published.primary = calendar.primary;
        store::publish(published);
        shown.insert(key, component);
    }
    live.shown = shown;
}

/// `edit` made to the calendar `key` (an account's) as it is shown: shown at once, each event it changed sent after
/// (see `run`). Whether the calendar is one that may be written.
pub fn change(key: &str, edit: impl FnOnce(&mut Component)) -> bool {
    let Some(account) = account_of(key) else { return false };
    let mut live = account.live.lock().unwrap();
    let Some(calendar) = live.kept.calendars.iter().find(|c| calendar_key(&live.account.key, &c.id) == key).filter(|c| c.writable).map(|c| c.id.clone()) else { return false };
    let Some(before) = live.shown.get(key).cloned() else { return false };
    let mut after = before.clone();
    edit(&mut after);
    let provider = live.account.provider;
    let after_calendar = after.clone();
    for (uid, was, now) in changes(&before, &after) {
        // (Outlook's colours are Glance's own: kept here, never sent.)
        if provider == Provider::Microsoft {
            if let Some(now) = &now {
                match now.property("X-GLANCE-COLOR").and_then(|p| p.value.trim().parse().ok()) {
                    Some(colour) => live.kept.colours.insert(uid.clone(), colour),
                    None => live.kept.colours.remove(&uid),
                };
            }
        }
        let text = |event: &Component| ics::written(std::slice::from_ref(event));
        let (before, after) = (was.as_ref().map(text), now.as_ref().map(text));
        // An event put back that was taken away and is not yet with the provider: the two are one change (none,
        // where it is put back as it was).
        if before.is_none() {
            let zones = Zones::of(&after_calendar);
            let key = now.as_ref().map(|event| event_key(event, &zones));
            let waiting = live.kept.outbox.iter().position(|op| op.calendar == calendar && op.after.is_none() && op.before().map(|event| event_key(&event, &zones)) == key);
            if let Some(at) = waiting {
                let taken = live.kept.outbox.remove(at);
                if taken.before != after {
                    live.kept.outbox.push(Op { calendar: calendar.clone(), uid, before: taken.before, after, at: now_seconds() });
                }
                continue;
            }
        }
        live.kept.outbox.push(Op { calendar: calendar.clone(), uid, before, after, at: now_seconds() });
    }
    keep(&live.account.key, &live.kept);
    publish(&mut live);
    live.nudged = true;
    account.wake.notify_one();
    drop(live);
    true
}

/// `event` as it is added to a calendar of `provider`'s: Google's takes an id of its own kind (letters a to v and
/// digits), which is its UID too.
pub fn new_event_for(key: &str, mut event: Component) -> Component {
    let google = account_of(key).is_some_and(|account| account.live.lock().unwrap().account.provider == Provider::Google);
    if google {
        crate::calendar::local::set(&mut event, "UID", Some(ics::Property { name: "UID".into(), parameters: Vec::new(), value: super::remote::new_id(16) }));
    }
    event
}

/// A token for calls of `live`'s account: the one held while it lasts, else one had anew with its refresh token.
fn access(live: &Mutex<Live>) -> Result<String, Why> {
    let (key, provider, held) = {
        let live = live.lock().unwrap();
        (live.account.key.clone(), live.account.provider, live.access.clone())
    };
    if let Some((token, _)) = held.filter(|(_, until)| Instant::now() < *until) {
        return Ok(token);
    }
    let refresh = token_of(&key).ok_or(Why::SignInAgain)?;
    let tokens = oauth::refresh(provider, &refresh)?;
    // (A refresh token given anew in place of the one held: kept before the old is let go of.)
    if let Some(new) = tokens.refresh.as_deref().filter(|new| *new != refresh) {
        keep_token(&key, new);
    }
    live.lock().unwrap().access = Some((tokens.access.clone(), tokens.expires));
    Ok(tokens.access)
}

/// Each change not sent yet of `account`, sent in the order made, till one cannot be now: how long till the next may
/// be (an event taken away waits while it may be put back, see `UNDO`), none where all were sent.
fn send_outbox(account: &Account, token: &str) -> Result<Option<Duration>, Failure> {
    loop {
        let (op, provider) = {
            let live = account.live.lock().unwrap();
            if live.gone {
                return Ok(None);
            }
            match live.kept.outbox.first() {
                Some(op) => (op.clone(), live.account.provider),
                None => return Ok(None),
            }
        };
        let due = op.at + UNDO;
        if op.after.is_none() && now_seconds() < due {
            return Ok(Some(Duration::from_secs(due - now_seconds())));
        }
        let (before, after) = (op.before(), op.after());
        let sent = match provider {
            Provider::Google => google::send(token, &op.calendar, &op.uid, before.as_ref(), after.as_ref()),
            Provider::Microsoft => outlook::send(token, &op.calendar, &op.uid, before.as_ref(), after.as_ref()),
        };
        let mut live = account.live.lock().unwrap();
        match sent {
            Ok(answered) => {
                // The event as the provider has it now, kept (and what was sent for it no longer shown over it).
                if let Some(calendar) = live.kept.calendars.iter_mut().find(|c| c.id == op.calendar) {
                    match (answered, &after) {
                        (Some(event), _) => match provider {
                            Provider::Google => google::take(&mut calendar.events, vec![event]),
                            Provider::Microsoft => outlook::take(&mut calendar.events, vec![event], false),
                        },
                        (None, None) => {
                            calendar.events.remove(&op.uid);
                        }
                        (None, Some(_)) => {}
                    }
                }
            }
            Err(failure) if failure.passes() => return Err(failure),
            // Refused: let go of, the event shown as the provider has it (read again next).
            Err(failure) => {
                crate::journal::note(format!("calendar: a change was not taken by {} ({failure:?})", provider.name()));
                if let Some(calendar) = live.kept.calendars.iter_mut().find(|c| c.id == op.calendar) {
                    calendar.cursor = None;
                }
            }
        }
        if live.kept.outbox.first() == Some(&op) {
            live.kept.outbox.remove(0);
        }
        let key = live.account.key.clone();
        keep(&key, &live.kept);
        publish(&mut live);
        drop(live);
        told();
    }
}

/// The calendars of `account` read: their list, and each one's events (changed since its cursor, else whole within its
/// window).
fn read(account: &Account, token: &str) -> Result<(), Failure> {
    let provider = account.live.lock().unwrap().account.provider;
    let listed = match provider {
        Provider::Google => google::calendars(token)?,
        Provider::Microsoft => outlook::calendars(token)?,
    };
    let today = Day::today();
    let mut read: Vec<KeptCalendar> = Vec::new();
    for found in listed {
        let mut calendar = account.live.lock().unwrap().kept.calendars.iter().find(|c| c.id == found.id).cloned().unwrap_or_default();
        (calendar.id, calendar.name, calendar.colour, calendar.primary, calendar.writable) = (found.id.clone(), found.name, found.colour, found.primary, found.writable);
        let moved = today.plus(-BEFORE).number() - calendar.from > MOVED;
        if moved {
            calendar.cursor = None;
        }
        for _ in 0..2 {
            let whole = calendar.cursor.is_none();
            if whole {
                calendar.from = today.plus(-BEFORE).number();
            }
            let (from, to) = (Day::from_number(calendar.from), today.plus(AFTER));
            let result = match provider {
                Provider::Google => google::read(token, &calendar.id, calendar.cursor.as_deref(), from, to).map(|got| {
                    if whole {
                        calendar.events.clear();
                    }
                    google::take(&mut calendar.events, got.events);
                    Some(got.cursor)
                }),
                Provider::Microsoft => outlook::read(token, &calendar.id, calendar.cursor.as_deref(), from, to).map(|got| {
                    outlook::take(&mut calendar.events, got.events, got.whole);
                    got.cursor
                }),
            };
            match result {
                Ok(cursor) => {
                    calendar.cursor = cursor;
                    break;
                }
                // What the cursor stood for is gone: read whole.
                Err(Failure::Gone) if !whole => calendar.cursor = None,
                Err(failure) => return Err(failure),
            }
        }
        read.push(calendar);
    }
    let mut live = account.live.lock().unwrap();
    if live.gone {
        return Ok(());
    }
    // Those no longer listed: no longer shown.
    for gone in live.kept.calendars.iter().filter(|c| !read.iter().any(|r| r.id == c.id)) {
        store::unpublish(&calendar_key(&live.account.key, &gone.id));
    }
    live.kept.calendars = read;
    live.standing = Standing::Ready;
    let key = live.account.key.clone();
    keep(&key, &live.kept);
    publish(&mut live);
    Ok(())
}

/// `account` read and its changes sent, again and again, till it is disconnected.
fn run(account: Arc<Account>) {
    let mut next = Instant::now();
    loop {
        {
            let live = account.live.lock().unwrap();
            let (live, _) = account.wake.wait_timeout_while(live, next.saturating_duration_since(Instant::now()), |live| !live.gone && !live.nudged).unwrap();
            let mut live = live;
            if live.gone {
                disconnect(&mut live);
                drop(live);
                told();
                return;
            }
            if !live.nudged && Instant::now() < next {
                continue;
            }
            live.nudged = false;
            if live.standing == Standing::SignInAgain {
                // (Not tried again till it is signed in to again: see `connect`.)
                next = Instant::now() + Duration::from_secs(24 * 3600);
                continue;
            }
        }
        let token = access(&account.live);
        let round = match token {
            Ok(token) => send_outbox(&account, &token).and_then(|waiting| read(&account, &token).map(|()| waiting)).map_err(|failure| {
                if failure == Failure::Token {
                    // (The token was refused: had anew next time.)
                    account.live.lock().unwrap().access = None;
                }
                failure
            }),
            Err(Why::SignInAgain) => {
                let mut live = account.live.lock().unwrap();
                live.standing = Standing::SignInAgain;
                publish(&mut live);
                drop(live);
                told();
                continue;
            }
            Err(_) => Err(Failure::Unreached),
        };
        let mut live = account.live.lock().unwrap();
        next = match round {
            Ok(waiting) => Instant::now() + waiting.map_or(EVERY, |waiting| waiting.min(EVERY)),
            Err(failure) => {
                let lang = crate::update::language();
                let why = match failure {
                    Failure::Refused(status) | Failure::Server(status) => Why::Answer(status).said(lang),
                    Failure::Unreached | Failure::Limited | Failure::Token | Failure::Gone => Why::Unreached.said(lang),
                };
                live.standing = Standing::Failing(why);
                Instant::now() + RETRY
            }
        };
        if !live.gone {
            publish(&mut live);
        }
        drop(live);
        told();
    }
}

/// `live`'s account disconnected: its calendars no longer shown, Google told to take its token back, all that is kept
/// of it let go of.
fn disconnect(live: &mut Live) {
    for calendar in &live.kept.calendars {
        store::unpublish(&calendar_key(&live.account.key, &calendar.id));
    }
    if let Some(refresh) = token_of(&live.account.key) {
        oauth::revoke(live.account.provider, &refresh);
    }
    forget(&live.account.key);
}

/// What a sign-in came to, for the settings to show.
#[derive(Clone, PartialEq, Debug)]
pub enum Connected {
    /// An account newly connected: to be added to the settings.
    New(CalendarAccount),
    /// One connected already, signed in to again (its token now the one given).
    Again(String),
}

/// The account signed in to as `tokens` say, among those `accounts` has: a new one (its key made up, its token kept),
/// or one already there signed in to again.
pub fn connect(provider: Provider, tokens: Tokens, accounts: &[CalendarAccount]) -> Result<Connected, Why> {
    let who = tokens.who.as_ref().ok_or(Why::Answer(200))?;
    let refresh = tokens.refresh.as_deref().ok_or(Why::Answer(200))?;
    let who_key = who_key(who);
    if let Some(known) = accounts.iter().find(|a| a.who == who_key && a.provider == provider) {
        if !keep_token(&known.key, refresh) {
            return Err(Why::NoListener);
        }
        if let Some(account) = ACCOUNTS.lock().unwrap().iter().find(|a| a.live.lock().unwrap().account.key == known.key) {
            let mut live = account.live.lock().unwrap();
            live.access = Some((tokens.access.clone(), tokens.expires));
            live.standing = Standing::Reading;
            live.nudged = true;
            account.wake.notify_one();
        }
        return Ok(Connected::Again(known.key.clone()));
    }
    let key = format!("acc-{}", super::remote::new_id(8));
    if !keep_token(&key, refresh) {
        return Err(Why::NoListener);
    }
    Ok(Connected::New(CalendarAccount { key, provider, email: who.email.clone(), who: who_key }))
}

/// How the account `key` is, for its row in the settings: when it was last read, and why not where it was not (none:
/// it is being read).
pub fn standing(key: &str) -> Option<Result<(), String>> {
    let accounts = ACCOUNTS.lock().unwrap();
    let account = accounts.iter().find(|a| a.live.lock().unwrap().account.key == key)?;
    let live = account.live.lock().unwrap();
    match &live.standing {
        Standing::Reading => None,
        Standing::Ready => Some(Ok(())),
        Standing::SignInAgain => Some(Err(Why::SignInAgain.said(crate::update::language()))),
        Standing::Failing(why) => Some(Err(why.clone())),
    }
}

/// Whether the account `key` must be signed in to again.
pub fn signs_in_again(key: &str) -> bool {
    ACCOUNTS.lock().unwrap().iter().any(|a| {
        let live = a.live.lock().unwrap();
        live.account.key == key && live.standing == Standing::SignInAgain
    })
}

/// The keys of the calendars of the account `key`, as shown.
pub fn calendars_of(key: &str) -> Vec<String> {
    store::snapshot().calendars.iter().filter(|c| c.key.rsplit_once(':').is_some_and(|(account, _)| account == key)).map(|c| c.key.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calendar(events: &str) -> Component {
        ics::read(format!("BEGIN:VCALENDAR\r\n{events}END:VCALENDAR\r\n").as_bytes()).unwrap().remove(0)
    }

    /// A change made to a calendar is found event by event: one changed, one added, one taken away, an exception of a
    /// series added (by the time it is for, however it is written), nothing for those as they were.
    #[test]
    fn a_change_is_found_event_by_event() {
        let before = calendar(
            "BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261207T020000Z\r\nSUMMARY:a\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:b\r\nDTSTART:20261207T020000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s\r\nDTSTART;TZID=Asia/Shanghai:20261207T100000\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID:20261208T020000Z\r\nDTSTART:20261208T030000Z\r\nEND:VEVENT\r\n",
        );
        let after = calendar(
            "BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261207T020000Z\r\nSUMMARY:a2\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s\r\nDTSTART;TZID=Asia/Shanghai:20261207T100000\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID;TZID=Asia/Shanghai:20261208T100000\r\nDTSTART:20261208T030000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID;TZID=Asia/Shanghai:20261209T100000\r\nDTSTART:20261209T040000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:c\r\nDTSTART:20261207T020000Z\r\nEND:VEVENT\r\n",
        );
        let found: Vec<(String, bool, bool)> = changes(&before, &after).into_iter().map(|(uid, was, now)| (uid, was.is_some(), now.is_some())).collect();
        // (The exception of the 8th, written in another way and otherwise the same, is a change of its text alone:
        // sent, and nothing of it changes with the provider.)
        assert_eq!(found, [("a".into(), true, true), ("s".into(), true, true), ("s".into(), false, true), ("c".into(), false, true), ("b".into(), true, false)]);
    }

    /// A change not sent yet is shown over the event as last read, kept across a restart as the account's file holds it.
    #[test]
    fn a_change_not_sent_is_shown_over_the_event_as_read() {
        let read = serde_json::json!({ "id": "e1", "summary": "旧", "start": { "dateTime": "2026-12-07T02:00:00Z" }, "end": { "dateTime": "2026-12-07T03:00:00Z" } });
        let mut events = BTreeMap::new();
        events.insert("e1".to_string(), read.clone());
        let mut kept = Kept { calendars: vec![KeptCalendar { id: "primary".into(), events, ..KeptCalendar::default() }], ..Kept::default() };
        let before = google::vevent(&read).unwrap();
        let mut after = before.clone();
        crate::calendar::local::set(&mut after, "SUMMARY", Some(ics::Property { name: "SUMMARY".into(), parameters: Vec::new(), value: "新".into() }));
        let text = |event: &Component| ics::written(std::slice::from_ref(event));
        kept.outbox.push(Op { calendar: "primary".into(), uid: "e1".into(), before: Some(text(&before)), after: Some(text(&after)), at: 0 });
        kept.outbox.push(Op { calendar: "primary".into(), uid: "n1".into(), before: None, after: Some(text(&google::vevent(&serde_json::json!({ "id": "n1", "summary": "加", "start": { "date": "2026-12-08" } })).unwrap())), at: 0 });
        let kept: Kept = serde_json::from_slice(&serde_json::to_vec(&kept).unwrap()).unwrap();
        let shown = shown_of(&kept, &kept.calendars[0], Provider::Google);
        let titles: Vec<String> = shown.components.iter().filter_map(|c| c.text("SUMMARY")).collect();
        assert_eq!(titles, ["新", "加"]);
        // Taken away, it is not shown.
        let mut gone = kept.clone();
        gone.outbox = vec![Op { calendar: "primary".into(), uid: "e1".into(), before: Some(text(&before)), after: None, at: 0 }];
        assert!(shown_of(&gone, &gone.calendars[0], Provider::Google).components.is_empty());
    }

    /// An event taken away waits while it may be put back: put back in time, nothing is sent. A change made to an
    /// event is sent at once.
    #[test]
    fn an_event_taken_away_and_put_back_in_time_is_not_sent() {
        let _one = crate::pretending();
        let read = serde_json::json!({ "id": "e1", "summary": "a", "start": { "dateTime": "2026-12-07T02:00:00Z" }, "end": { "dateTime": "2026-12-07T03:00:00Z" }, "organizer": { "self": true } });
        let mut events = BTreeMap::new();
        events.insert("e1".to_string(), read);
        let kept = Kept { calendars: vec![KeptCalendar { id: "primary".into(), writable: true, events, ..KeptCalendar::default() }], ..Kept::default() };
        let account = CalendarAccount { key: format!("acc-undo{}", super::super::remote::new_id(4)), provider: Provider::Google, email: String::new(), who: String::new() };
        let key = calendar_key(&account.key, "primary");
        let live = Live { account: account.clone(), kept, shown: HashMap::new(), access: None, standing: Standing::Ready, nudged: false, gone: false };
        let running = Arc::new(Account { live: Mutex::new(live), wake: Condvar::new() });
        publish(&mut running.live.lock().unwrap());
        ACCOUNTS.lock().unwrap().push(running.clone());
        let mut taken = Vec::new();
        assert!(change(&key, |calendar| {
            taken = calendar.components.clone();
            calendar.components.clear();
        }));
        assert_eq!(running.live.lock().unwrap().kept.outbox.len(), 1);
        assert!(matches!(send_outbox(&running, "no token"), Ok(Some(wait)) if wait <= Duration::from_secs(UNDO)));
        assert!(change(&key, |calendar| calendar.components = taken.clone()));
        assert!(running.live.lock().unwrap().kept.outbox.is_empty());
        assert!(change(&key, |calendar| crate::calendar::local::set(&mut calendar.components[0], "SUMMARY", Some(ics::Property { name: "SUMMARY".into(), parameters: Vec::new(), value: "b".into() }))));
        let outbox = running.live.lock().unwrap().kept.outbox.clone();
        assert!(outbox.len() == 1 && outbox[0].before.is_some() && outbox[0].after.as_deref().is_some_and(|after| after.contains("SUMMARY:b")));
        ACCOUNTS.lock().unwrap().retain(|a| !Arc::ptr_eq(a, &running));
        store::unpublish(&key);
        forget(&account.key);
    }

    /// A calendar's key is its account's and its id's, the id itself nowhere in it. Whose an account is is kept one
    /// way only.
    #[test]
    fn keys_tell_nothing_of_the_account() {
        let key = calendar_key("acc-1", "someone@gmail.com");
        assert!(key.starts_with("acc-1:") && key.len() == "acc-1:".len() + 16 && !key.contains("gmail"));
        assert_eq!(key, calendar_key("acc-1", "someone@gmail.com"));
        assert_ne!(key, calendar_key("acc-1", "another@gmail.com"));
        let who = oauth::Who { id: "google:1077".into(), email: "a@gmail.com".into() };
        assert!(!who_key(&who).contains("1077") && who_key(&who).len() == 32);
    }

    /// A refresh token is kept protected, read back, and let go of with its account.
    #[test]
    fn a_refresh_token_is_kept_protected_and_let_go_of() {
        let key = format!("acc-test{}", super::super::remote::new_id(4));
        assert!(keep_token(&key, "1//0made-up-refresh-token"));
        let written = std::fs::read_to_string(folder().join(file(&key, "token"))).unwrap();
        assert!(!written.contains("made-up"));
        assert_eq!(token_of(&key).as_deref(), Some("1//0made-up-refresh-token"));
        keep(&key, &Kept::default());
        forget(&key);
        assert!(token_of(&key).is_none() && !folder().join(file(&key, "json")).exists());
    }
}
