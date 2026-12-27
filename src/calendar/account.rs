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
use crate::ui::text::Lang;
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
/// provider gave them (by their ids, Outlook's series among them, see `outlook::read_series`).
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
    /// The day its window was read up to (none kept: before Glance kept it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<i64>,
    events: BTreeMap<String, Value>,
}

/// A change made in Glance and not sent yet: to the calendar (its id with the provider) and the event `uid`, what the
/// event was (none: it is new) and what it is to be (none: taken away), each as iCalendar writes it, when it was last
/// made (seconds since 1970), and whether what it was is a time of its series as the series has it (`series_time`: the
/// first change made to one time alone, which has no event of its own yet). Or the event moved whole to another of the
/// account's calendars (`to`, its id with the provider): what it was then (its series and its times, as shown) in
/// `before`, nothing in `after`.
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    series_time: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ties: Vec<Tie>,
    /// The event is taken away for it was moved to another account's calendar: not sent before it is made there (the
    /// tie of that name is over, see `MoveOver`), and let go of where it is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    waits: Option<String>,
}

/// Changes made as one (an event made two from one of its times on: the later one made, the earlier ended): each of
/// them holds it. One refused, the others are not to be sent, or the events made for it (`made`) to be taken away again
/// (see `let_go_together`): half of it would lose the times of the other half, or have them twice.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct Tie {
    id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    made: Vec<String>,
    /// Where the event made was moved from, where it was moved here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<Origin>,
}

/// The calendar (its key) an event was moved from to an account's, and the event as it was there, where nothing but
/// Glance had it (the local calendar's, or one not sent yet): put back from here where the account does not take it.
/// Else its own account has it still, till it is made here (see `Op::waits`).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Origin {
    calendar: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    events: Option<String>,
}

/// An event moved to a calendar of the account (the tie `id`), `made` there or not to be: kept till the calendar it was
/// moved from is told (see `tell_moves`).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct MoveOver {
    id: String,
    made: bool,
    from: Origin,
}

/// A change found (see `changes`): the event's UID, what it was and what it is to be.
type Found = (String, Option<Component>, Option<Component>);

/// How long a change waits before it is sent: as long as it may be undone (the lane's undo lasts five seconds), and a
/// second more. Another change to the same event meanwhile makes the two one (none, where it comes back as it was).
const UNDO: u64 = 6;

/// Whether a change made at `at` may be sent at `now` (a clock set back: at once).
fn due(at: u64, now: u64) -> bool {
    now < at || now >= at + UNDO
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

impl Op {
    /// The event it is a change of, by what tells it from others (see `event_key`).
    fn key(&self, zones: &Zones) -> Option<(String, Option<events::Slot>)> {
        let event = self.after().or_else(|| self.before());
        // (One made and taken away again, see `merge`: an event whole.)
        event.map(|event| event_key(&event, zones)).or_else(|| self.is_nothing().then(|| (self.uid.clone(), None)))
    }

    /// Whether nothing is to be sent for it: an event moved here and taken away before it was made (see `merge`).
    fn is_nothing(&self) -> bool {
        self.before.is_none() && self.after.is_none()
    }

    fn before(&self) -> Option<Component> {
        self.before.as_deref().and_then(event_of)
    }

    fn after(&self) -> Option<Component> {
        self.after.as_deref().and_then(event_of)
    }

    /// Whether it makes an event (whole, not a time of a series).
    fn makes(&self) -> bool {
        self.to.is_none() && self.before.is_none() && self.after().is_some_and(|event| event.property("RECURRENCE-ID").is_none())
    }

    /// Whether it is a change of an event whole, not of a time of its series.
    fn of_the_whole(&self) -> bool {
        self.to.is_none() && self.after().or_else(|| self.before()).is_some_and(|event| event.property("RECURRENCE-ID").is_none())
    }

    /// The events a move carries (its series and its times).
    fn moved(&self) -> Vec<Component> {
        self.before.as_deref().map(events_in).unwrap_or_default()
    }
}

/// The events `text` holds.
fn events_in(text: &str) -> Vec<Component> {
    ics::read(text.as_bytes()).into_iter().flatten().filter(|c| c.name == "VEVENT").collect()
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    settled: Vec<MoveOver>,
    /// Whose account it is (see `who_key`), to be known by should the settings lose it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    who: String,
}

/// What is kept of the account `key`. An error where it is there and cannot be read now (see `crate::kept`).
fn kept_of(key: &str) -> std::io::Result<Kept> {
    Ok(crate::kept::json(&folder().join(file(key, "json")))?.unwrap_or_default())
}

fn keep(key: &str, kept: &Kept) -> bool {
    let dir = folder();
    let written = std::fs::create_dir_all(&dir).and_then(|()| crate::elevation::write_in_place(&dir, &file(key, "json"), &serde_json::to_vec(kept).unwrap_or_default()));
    if let Err(error) = &written {
        crate::journal::note(format!("calendar: an account not kept ({error})"));
    }
    written.is_ok()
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

/// The account `key` is disconnected: marked so beside its files, which are let go of once what is to be told of it is, now
/// or as Glance next starts.
fn mark_gone(key: &str) {
    let dir = folder();
    if let Err(error) = std::fs::create_dir_all(&dir).and_then(|()| crate::elevation::write_in_place(&dir, &file(key, "gone"), b"")) {
        crate::journal::note(format!("calendar: an account disconnected is not marked so ({error})"));
    }
}

/// All that is kept of the account `key` let go of, its mark last: where a file cannot be taken away now, it is as Glance next
/// starts.
fn forget(key: &str) {
    let gone = |kind| match std::fs::remove_file(folder().join(file(key, kind))) {
        Ok(()) => true,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    };
    if gone("json") & gone("token") {
        gone("gone");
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
    Failing(Why),
}

/// The language the user reads Glance in, as the settings last said (see `follow_settings`): kept here, so that what
/// an account says is written without the settings' lock (which is held while an account's is taken).
static LANG: Mutex<Option<Lang>> = Mutex::new(None);

/// That language, for all the calendars say (the local one's too: an event put back in it as an account is disconnected
/// is so with the settings' lock held). Before the settings were followed first, as they have it.
pub(super) fn lang() -> Lang {
    let told = *LANG.lock().unwrap();
    told.unwrap_or_else(crate::update::language)
}

/// An account as it runs: as the settings name it, what is kept of it, its calendars as shown (each with the changes
/// not sent yet), the token calls are made with now, and how it is.
struct Live {
    account: CalendarAccount,
    kept: Kept,
    /// What is kept of it cannot be read yet: nothing is written over it, and nothing is asked of its provider, till it is.
    unread: bool,
    /// Whether its provider was asked what it has since Glance started: till then it is as it was as Glance ran last.
    asked: bool,
    /// The calendars its provider refused as all were read last, the others as they are now (none: it could not be read since).
    refused_of: Option<Vec<String>>,
    /// The changes of an event being moved from here to another's calendar, not sent yet: no longer to be, and kept still, till
    /// it is kept there (see `moving`).
    leaving: Vec<Op>,
    /// Whether it could not be written as last changed: tried again in a while (see `run`).
    unkept: bool,
    /// The moves settled that were told of, and are kept as not (see `tell_moves`).
    told: Vec<String>,
    shown: HashMap<String, Component>,
    access: Option<(String, Instant)>,
    standing: Standing,
    /// The status the provider refused the last change sent with (none: it took it), till one is taken.
    refused: Option<u32>,
    /// Whether the first change waiting is being sent (not to be made one with another meanwhile).
    sending: bool,
    /// Whether it is to be read now (a change made, a sign-in done again), and whether it was disconnected (with the
    /// refresh token Google is to be told to take back).
    nudged: bool,
    gone: bool,
    revoke: Option<String>,
}

impl Live {
    fn new(account: CalendarAccount, kept: Kept) -> Live {
        Live { account, kept, unread: false, asked: false, refused_of: None, leaving: Vec::new(), unkept: false, told: Vec::new(), shown: HashMap::new(), access: None, standing: Standing::Reading, refused: None, sending: false, nudged: true, gone: false, revoke: None }
    }

    /// `account` as it was last kept.
    fn begun(account: CalendarAccount) -> Live {
        let mut live = Live { unread: true, ..Live::new(account, Kept::default()) };
        if let Err(error) = live.read() {
            crate::journal::note(format!("calendar: what is kept of an account cannot be read now ({error})"));
        }
        live
    }

    /// What is kept of it read, where it is not yet.
    fn read(&mut self) -> std::io::Result<()> {
        if self.unread {
            self.kept = kept_of(&self.account.key)?;
            self.unread = false;
            if self.kept.who != self.account.who {
                self.kept.who.clone_from(&self.account.who);
                self.keep();
            }
            if !self.kept.calendars.is_empty() {
                self.standing = Standing::Ready;
            }
        }
        Ok(())
    }

    /// What is kept of it written, unless it was disconnected (its files let go of), or was not read yet: whether it is.
    fn keep(&mut self) -> bool {
        if self.gone || self.unread {
            return false;
        }
        let is_kept = if self.leaving.is_empty() {
            keep(&self.account.key, &self.kept)
        } else {
            let outbox = self.leaving.iter().chain(&self.kept.outbox).cloned().collect();
            keep(&self.account.key, &Kept { outbox, ..self.kept.clone() })
        };
        self.unkept = !is_kept;
        is_kept
    }

    /// What is wrong with it, said: none where it is well (read, or being read).
    fn trouble(&self, lang: Lang) -> Option<String> {
        match &self.standing {
            Standing::SignInAgain => Some(Why::SignInAgain.said(lang)),
            Standing::Failing(why) => Some(why.said(lang)),
            Standing::Reading | Standing::Ready => self.refused.map(|status| match lang {
                Lang::Zh => format!("最近一项修改未能保存到 {}：服务器返回错误 {status}", self.account.provider.name()),
                Lang::En => format!("The last change couldn't be saved to {}: the server returned error {status}", self.account.provider.name()),
            }),
        }
    }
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
    let unmade = disconnected(&settings.calendar_accounts);
    follow_settings(&settings);
    unmade.into_iter().for_each(|(key, unmade)| tell_all(key, unmade));
    // What was not told before Glance ended last.
    let running = ACCOUNTS.lock().unwrap().clone();
    running.iter().for_each(tell_moves);
    // An event moved to an account no longer there, or let go of with what was kept of it: it stays where it was.
    let waits: Vec<String> = running.iter().flat_map(|account| account.live.lock().unwrap().kept.outbox.iter().filter_map(|op| op.waits.clone()).collect::<Vec<_>>()).collect();
    for id in waits {
        let known = |kept: &Kept| kept.outbox.iter().any(|op| op.ties.iter().any(|tie| tie.id == id)) || kept.settled.iter().any(|one| one.id == id);
        if !running.iter().any(|account| known(&account.live.lock().unwrap().kept)) {
            running.iter().for_each(|account| _ = released(account, &id, false));
        }
    }
}

/// The accounts disconnected (marked so: see `mark_gone`) whose files are not let go of yet, as Glance quit first or could not
/// read them, each with the events moved to it and not made there, to be told of before it is. The files of an account that
/// is only not among `accounts` are nobody's to take away: the settings may have been lost or read in part, and are found again
/// as it is signed in to again (see `left_of`).
fn disconnected(accounts: &[CalendarAccount]) -> Vec<(String, Vec<MoveOver>)> {
    let entries = std::fs::read_dir(folder()).into_iter().flatten().flatten();
    let marked = entries.filter_map(|entry| Some(entry.file_name().to_str()?.strip_suffix(".gone")?.to_string()));
    marked
        .filter(|key| {
            let connected = accounts.iter().any(|account| account.key == *key);
            if connected {
                // (Disconnected, and Glance ended before that was among its settings: it is connected still.)
                let _ = std::fs::remove_file(folder().join(file(key, "gone")));
            }
            !connected
        })
        // (Its moves not to be told now, it is kept till they are.)
        .filter_map(|key| Some((unmade_in(&kept_of(&key).ok()?), key)))
        .map(|(unmade, key)| (key, unmade))
        .collect()
}

/// The account `who` is of (see `who_key`) that is kept here and not among `accounts`, nor disconnected: its key.
fn left_of(who: &str, accounts: &[CalendarAccount]) -> Option<String> {
    std::fs::read_dir(folder()).into_iter().flatten().flatten().find_map(|entry| {
        let key = entry.file_name().to_str()?.strip_suffix(".json").filter(|key| key.starts_with("acc-"))?.to_string();
        if accounts.iter().any(|account| account.key == key) || folder().join(file(&key, "gone")).exists() {
            return None;
        }
        let kept: Kept = serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
        (kept.who == who).then_some(key)
    })
}

/// Each of `unmade` told of (see `tell`), and what was kept of its account `key` let go of then. One that cannot be now is told
/// again in a while, or as Glance starts next (see `disconnected`).
fn tell_all(key: String, mut unmade: Vec<MoveOver>) {
    let mut told_now = move || {
        unmade.retain(|one| !tell(one.clone()));
        let is_told = unmade.is_empty();
        if is_told {
            forget(&key);
        }
        is_told
    };
    if !told_now() {
        let again = move || {
            while !told_now() {
                std::thread::sleep(READ_AGAIN);
            }
            told();
        };
        let _ = std::thread::Builder::new().name("glance: calendar moves".into()).spawn(again);
    }
}

/// The events moved to the account `kept` is of, no longer to be made there for it is let go of (those made or refused
/// and not told of yet as they were).
fn unmade_in(kept: &Kept) -> Vec<MoveOver> {
    let mut settled = kept.settled.clone();
    for tie in kept.outbox.iter().flat_map(|op| &op.ties) {
        if let Some(from) = tie.from.clone().filter(|_| !settled.iter().any(|one| one.id == tie.id)) {
            settled.push(MoveOver { id: tie.id.clone(), made: false, from });
        }
    }
    settled
}

/// The ties `ties` of changes sent or let go of: each event moved here by one of them with nothing left to send is
/// settled, `made` or not.
fn settle_moves(kept: &mut Kept, ties: &[Tie], made: bool) {
    for tie in ties {
        let Some(from) = &tie.from else { continue };
        let left = kept.outbox.iter().any(|op| op.ties.iter().any(|one| one.id == tie.id));
        if !left && !kept.settled.iter().any(|one| one.id == tie.id) {
            kept.settled.push(MoveOver { id: tie.id.clone(), made, from: from.clone() });
        }
    }
}

/// The calendars events were moved from to `account` told what became of them there (with no account's lock held).
fn tell_moves(account: &Arc<Account>) {
    // (Each on its own: one that cannot be yet holds back none after it.)
    let settled = account.live.lock().unwrap().kept.settled.clone();
    for settled in settled {
        // (Told, and that not kept: told no more, for what it was told of may be changed since.)
        let is_told = account.live.lock().unwrap().told.contains(&settled.id);
        // (Not taken back safely yet: kept, and told again next.)
        if !is_told && !tell(settled.clone()) {
            continue;
        }
        let mut live = account.live.lock().unwrap();
        live.kept.settled.retain(|one| one.id != settled.id);
        live.told.retain(|id| *id != settled.id);
        if !live.keep() && !live.gone {
            live.told.push(settled.id.clone());
            live.kept.settled.push(settled);
        }
    }
}

/// The calendar an event was moved from told what became of it: made where it went, it is taken away from its account
/// now, else it is there again. Whether that is so for good (written, or kept to be), so that what was kept of it here
/// may be let go of.
fn tell(settled: MoveOver) -> bool {
    let MoveOver { id, made, from } = settled;
    match from.events {
        Some(events) if !made => store::put_back(&from.calendar, events_in(&events)),
        Some(_) => true,
        None => account_of(&from.calendar).is_none_or(|account| released(&account, &id, made)),
    }
}

/// The events of `account` taken away for they were moved by the tie `id` (see `Op::waits`): to be sent now where they
/// are `made` there, else let go of, the events there again. Whether that is kept (not, where it is not read yet).
fn released(account: &Arc<Account>, id: &str, made: bool) -> bool {
    let mut live = account.live.lock().unwrap();
    if live.unread {
        return false;
    }
    let kept = &mut live.kept;
    let of = |op: &Op| op.waits.as_deref() == Some(id);
    if !kept.outbox.iter().any(of) {
        return !live.unkept || live.keep();
    }
    if made {
        for op in kept.outbox.iter_mut().filter(|op| of(op)) {
            op.waits = None;
            op.at = 0;
            let times = format!("{}@", op.uid);
            kept.colours.retain(|key, _| *key != op.uid && !key.starts_with(&times));
        }
    } else {
        kept.outbox.retain(|op| !of(op));
    }
    let is_kept = live.keep();
    publish(&mut live);
    live.nudged = true;
    account.wake.notify_one();
    drop(live);
    told();
    is_kept
}

/// The accounts' keys in the settings' order.
static ORDER: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The accounts the settings have whose calendars are not shown yet: not begun, not to be read now, or with none read of them
/// before.
pub(super) fn awaited() -> Vec<String> {
    let accounts = ACCOUNTS.lock().unwrap().clone();
    let shown = |key: &str| {
        accounts.iter().any(|account| {
            let live = account.live.lock().unwrap();
            live.account.key == key && !live.unread && !live.kept.calendars.is_empty()
        })
    };
    ORDER.lock().unwrap().iter().filter(|key| !shown(key)).cloned().collect()
}

/// Glance going: what is kept of each account and could not be written is tried again, till `until`. Where it cannot be by then,
/// the events changed and not sent are put beside Glance's settings, in "unsaved notes", not lost with it (and said so in the
/// journal).
pub(super) fn ends(until: Instant) {
    let accounts = ACCOUNTS.lock().unwrap().clone();
    for account in accounts {
        loop {
            let mut live = account.live.lock().unwrap();
            // (With nothing changed waiting to be sent, what is not kept of it is read again of its provider: not waited for.)
            if !live.unkept || live.gone || live.keep() || live.kept.outbox.is_empty() {
                break;
            }
            let left = until.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                drop(live);
                std::thread::sleep(left.min(ENDS_AGAIN));
                continue;
            }
            let mut unsent = crate::calendar::local::empty();
            // (Each as it was changed last.)
            for op in live.kept.outbox.iter().filter(|op| op.to.is_none()) {
                match op.after() {
                    Some(event) => crate::calendar::local::put(&mut unsent, event),
                    None if op.of_the_whole() => crate::calendar::local::remove(&mut unsent, &op.uid),
                    None => {}
                }
            }
            let name = file(&live.account.key, "ics");
            drop(live);
            if !unsent.components.iter().any(|one| one.name == "VEVENT") {
                break;
            }
            let (path, put) = crate::notes::store::put_aside(&crate::notes::aside(), &name, &ics::written(std::slice::from_ref(&unsent)));
            crate::journal::note(match put {
                Ok(()) => format!("calendar: what was changed in an account could not be written; it is in {}", path.display()),
                Err(error) => format!("calendar: what was changed in an account could not be written, nor put in {} ({error})", path.display()),
            });
            break;
        }
    }
}

/// How often it is tried again as Glance goes.
const ENDS_AGAIN: Duration = Duration::from_millis(200);

/// The accounts whose calendars are shown as they were as Glance ran last, their providers not asked since.
pub(super) fn not_asked() -> Vec<String> {
    let accounts = ACCOUNTS.lock().unwrap().clone();
    let asked = |account: &Arc<Account>| {
        let live = account.live.lock().unwrap();
        (!live.asked).then(|| live.account.key.clone())
    };
    accounts.iter().filter_map(asked).collect()
}

/// The place of the account of the calendar `key` in the settings' order (none where it is no account's).
pub fn rank(key: &str) -> Option<usize> {
    let account = key.rsplit_once(':')?.0;
    ORDER.lock().unwrap().iter().position(|k| k == account)
}

/// The accounts as `settings` have them: one added read (on a thread of its own), one taken away disconnected.
pub fn follow_settings(settings: &crate::settings::Settings) {
    *LANG.lock().unwrap() = Some(crate::update::language_in(&settings.view));
    *ORDER.lock().unwrap() = settings.calendar_accounts.iter().map(|account| account.key.clone()).collect();
    if TOLD.lock().unwrap().is_none() {
        return;
    }
    let mut accounts = ACCOUNTS.lock().unwrap();
    let mut gone = false;
    let mut unmade: Vec<(String, Vec<MoveOver>)> = Vec::new();
    // (What is kept of one not read, its files are left, for the next start to tell: see `disconnected`.)
    accounts.retain(|account| {
        let mut live = account.live.lock().unwrap();
        let stays = settings.calendar_accounts.iter().any(|a| a.key == live.account.key);
        if !stays {
            // Disconnected: its calendars no longer shown and all kept of it let go of at once, Google told to take
            // its token back by its thread (which ends then).
            live.gone = true;
            mark_gone(&live.account.key);
            for calendar in &live.kept.calendars {
                store::unpublish(&calendar_key(&live.account.key, &calendar.id));
            }
            live.revoke = token_of(&live.account.key);
            if live.read().is_ok() {
                unmade.push((live.account.key.clone(), unmade_in(&live.kept)));
            }
            account.wake.notify_one();
            gone = true;
        }
        stays
    });
    if gone {
        told();
    }
    for wanted in &settings.calendar_accounts {
        let known = accounts.iter().any(|account| account.live.lock().unwrap().account.key == wanted.key);
        if known {
            continue;
        }
        let account = Arc::new(Account {
            live: Mutex::new(Live::begun(wanted.clone())),
            wake: Condvar::new(),
        });
        publish(&mut account.live.lock().unwrap());
        told();
        let running = account.clone();
        let _ = std::thread::Builder::new().name("glance: calendar account".into()).spawn(move || run(running));
        accounts.push(account);
    }
    drop(accounts);
    // (Moved to an account disconnected before they were made there: they stay where they were. What was kept of the
    // account is let go of once they do, else the next start tells them again: see `disconnected`.)
    for (key, unmade) in unmade {
        tell_all(key, unmade);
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
        Provider::Microsoft => outlook::calendar_of(&calendar.events, &kept.colours, (Day::from_number(calendar.from), Day::from_number(calendar.to.unwrap_or(calendar.from)))),
    };
    for op in &kept.outbox {
        // A move: the event gone from the calendar it was in, in the one it went to.
        if let Some(to) = &op.to {
            if op.calendar == calendar.id || *to == calendar.id {
                shown.components.retain(|c| !(c.name == "VEVENT" && c.property("UID").is_some_and(|p| p.value.trim() == op.uid)));
            }
            if *to == calendar.id {
                shown.components.extend(op.moved());
            }
            continue;
        }
        if op.calendar != calendar.id {
            continue;
        }
        let zones = Zones::of(&shown);
        // (A series taken away, or its times made anew: those of its times as they were are no more, those that still are
        // told by the changes after.)
        let anew = match (op.before(), op.after()) {
            (Some(before), None) => before.property("RECURRENCE-ID").is_none(),
            (Some(before), Some(after)) => provider == Provider::Microsoft && before.property("RRULE").is_some() && before.property("RECURRENCE-ID").is_none() && outlook::made_anew(&before, &after),
            _ => false,
        };
        if anew {
            shown.components.retain(|c| !(c.name == "VEVENT" && c.property("RECURRENCE-ID").is_some() && c.property("UID").is_some_and(|p| p.value.trim() == op.uid)));
        }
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
fn changes(before: &Component, after: &Component) -> Vec<Found> {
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
    let state = match (live.trouble(lang()), &live.standing) {
        (Some(why), _) => State::Stale(why),
        (None, Standing::Reading) => State::Reading,
        (None, _) => State::Ready,
    };
    let mut shown = HashMap::new();
    for calendar in &live.kept.calendars {
        let component = shown_of(&live.kept, calendar, provider);
        let key = calendar_key(&live.account.key, &calendar.id);
        let mut published = Calendar::of(&key, &calendar.name, calendar.colour, provider_kind(provider), calendar.writable, &component, state.clone());
        published.primary = calendar.primary;
        // (Another's trouble, or a change not taken, says nothing of what this one was read as.)
        published.as_last = !live.refused_of.as_ref().is_some_and(|refused| !refused.contains(&calendar.id));
        published.holidays_of = match provider {
            Provider::Google => super::google::holidays_of(&calendar.id).map(String::from),
            Provider::Microsoft => None,
        };
        store::publish(published);
        shown.insert(key, component);
    }
    live.shown = shown;
}

/// `edit` made to the calendar `key` (an account's) as it is shown: shown at once, each event it changed sent after
/// (see `run`). Whether the calendar is one that may be written.
pub fn change(key: &str, edit: impl FnOnce(&mut Component)) -> bool {
    make(key, Making::Change, edit).is_some()
}

/// `edit` made to the calendar `key` to put an event back in it: whether it is kept there on the disk, and shown and sent only
/// then (none: there is no such calendar, or it may not be written).
pub(super) fn put_back(key: &str, edit: impl FnOnce(&mut Component)) -> Option<bool> {
    // (Not read yet, it is not known what it has.)
    if account_of(key)?.live.lock().unwrap().unread {
        return Some(false);
    }
    make(key, Making::Back, edit)
}

/// An event being moved between calendars of two accounts (or from the local one): the tie its making and its taking
/// away are held together by, and where it is from.
pub struct Moving {
    id: String,
    from: Origin,
    /// The calendar it is moved from now.
    source: String,
}

/// The event `uid` of the calendar `from`, `events` as it is there, about to be moved to another account's calendar.
/// One nothing but Glance has (the local calendar's, one made and not sent yet) is taken along by it, and one moved to
/// `from` and not made there yet moves from where it was first: there is nothing to be taken away from `from` later
/// then, only the change waiting to be let go of (which it is once the event is kept where it goes: see `move_in`).
pub fn moving(from: &str, uid: &str, events: &[Component]) -> Moving {
    let id = super::remote::new_id(8);
    let whole = || Some(ics::written(events));
    let source = from.to_string();
    let Some(account) = account_of(from) else { return Moving { id, from: Origin { calendar: from.into(), events: whole() }, source } };
    let mut live = account.live.lock().unwrap();
    let skip = usize::from(live.sending);
    let calendar = live.kept.calendars.iter().find(|c| calendar_key(&live.account.key, &c.id) == from).map(|c| c.id.clone());
    let of = |op: &Op| Some(&op.calendar) == calendar.as_ref() && op.uid == uid;
    let Some(made) = live.kept.outbox.iter().skip(skip).find(|op| of(op) && op.makes()).cloned() else {
        return Moving { id, from: Origin { calendar: from.into(), events: None }, source };
    };
    live.leaving = live.kept.outbox.extract_if(skip.., |op| of(op)).collect();
    publish(&mut live);
    match made.ties.into_iter().find_map(|tie| tie.from.map(|from| (tie.id, from))) {
        Some((id, from)) => Moving { id, from, source },
        None => Moving { id, from: Origin { calendar: from.into(), events: whole() }, source },
    }
}

/// The event `uid` (`events`: its series and its times) made in the calendar `key` for `moving`, and taken away from
/// where it was once it is made. Whether it is to be, which is kept on the disk (else it is as it was).
pub fn move_in(key: &str, uid: &str, events: Vec<Component>, moving: Moving) -> bool {
    let Moving { id, from, source } = moving;
    let tie = Tie { id, made: vec![uid.to_string()], from: Some(from) };
    let added = make(key, Making::In(tie), |calendar| events.into_iter().for_each(|event| crate::calendar::edit::add(calendar, event))) == Some(true);
    if let Some(account) = account_of(&source) {
        let mut live = account.live.lock().unwrap();
        let leaving = std::mem::take(&mut live.leaving);
        if !leaving.is_empty() {
            if !added {
                let at = usize::from(live.sending);
                live.kept.outbox.splice(at..at, leaving);
                publish(&mut live);
            }
            live.keep();
        }
    }
    added
}

/// The event `uid` of the calendar `key` shown no more, and taken away once it is made where `id` moved it.
pub fn move_out(key: &str, uid: &str, id: &str) {
    make(key, Making::Out(id.to_string()), |calendar| crate::calendar::local::remove(calendar, uid));
}

impl Moving {
    /// The tie the calendar it is from waits for before it takes the event away (none: it has it no more).
    pub fn waited_for(&self, from: &str) -> Option<String> {
        (self.from.calendar == from && self.from.events.is_none()).then(|| self.id.clone())
    }
}

/// What an edit of a calendar is made for: a change to it, an event moved into it (what ties it to where it was), or
/// one moved out of it (the tie waited for), or put back in it.
enum Making {
    Change,
    Back,
    In(Tie),
    Out(String),
}

/// `edit` made to the calendar `key` for `making`: whether that is kept on the disk (none: the calendar may not be written). An
/// event moved into it, or put back, that is not is not in it.
fn make(key: &str, making: Making, edit: impl FnOnce(&mut Component)) -> Option<bool> {
    let account = account_of(key)?;
    let mut live = account.live.lock().unwrap();
    if live.gone {
        return None;
    }
    let Some(calendar) = live.kept.calendars.iter().find(|c| calendar_key(&live.account.key, &c.id) == key).filter(|c| c.writable).map(|c| c.id.clone()) else { return None };
    let before = live.shown.get(key).cloned()?;
    let was = matches!(making, Making::In(_) | Making::Back).then(|| (live.kept.clone(), live.unkept));
    // (Moved within one account, what is let go of there is so as what is made is kept, by one writing.)
    let leaving = if matches!(making, Making::In(_)) { std::mem::take(&mut live.leaving) } else { Vec::new() };
    let mut after = before.clone();
    edit(&mut after);
    let provider = live.account.provider;
    let zones = Zones::of(&after);
    if provider == Provider::Microsoft {
        after.components.iter_mut().filter(|c| c.name == "VEVENT").for_each(outlook::as_held);
    }
    let mut found = changes(&before, &after);
    if let Making::Out(id) = &making {
        // (After what waits to be sent of it, which stays so where the event does.)
        for (uid, was, _) in found {
            let before = was.map(|event| ics::written(&[event]));
            live.kept.outbox.push(Op { calendar: calendar.clone(), uid, before, after: None, at: now_seconds(), series_time: false, to: None, ties: Vec::new(), waits: Some(id.clone()) });
        }
        let kept = live.keep();
        publish(&mut live);
        return Some(kept);
    }
    if provider == Provider::Microsoft {
        // (Outlook's colours are Glance's own: kept here, never sent. First those gone, then those there are.)
        for (uid, was, now) in found.iter().filter(|(_, _, now)| now.is_none()).chain(found.iter().filter(|(_, _, now)| now.is_some())) {
            let Some(event) = now.as_ref().or(was.as_ref()) else { continue };
            let key = event.property("RECURRENCE-ID").and_then(values::moment).map_or_else(|| uid.clone(), |at| outlook::colour_key(uid, &at));
            match now.as_ref().and_then(|now| now.property("X-GLANCE-COLOR")).and_then(|p| p.value.trim().parse().ok()) {
                Some(colour) => live.kept.colours.insert(key, colour),
                None => live.kept.colours.remove(&key),
            };
        }
        times_again(&mut live, &calendar, &mut found, &after);
    }
    // (An event made for the change is made first: what it was made of is not to lose its times before.)
    let made: Vec<String> = found.iter().filter(|(_, was, now)| was.is_none() && now.as_ref().is_some_and(|now| now.property("RECURRENCE-ID").is_none())).map(|(uid, ..)| uid.clone()).collect();
    let ties = match making {
        Making::In(tie) => vec![tie],
        _ if found.iter().any(|(uid, ..)| *uid != found[0].0) => vec![Tie { id: super::remote::new_id(8), made, from: None }],
        _ => Vec::new(),
    };
    for (uid, was, now) in found {
        // The first change made to one time of a series alone: what it was is that time as the series has it, as it is
        // now (so that only what was changed of it is sent).
        let series_time = match (&was, &now) {
            (None, Some(event)) if event.property("RECURRENCE-ID").is_some() => series_time_of(&after, event),
            _ => None,
        };
        let text = |event: &Component| ics::written(std::slice::from_ref(event));
        let op = Op { calendar: calendar.clone(), uid, before: was.as_ref().or(series_time.as_ref()).map(text), after: now.as_ref().map(text), at: now_seconds(), series_time: series_time.is_some(), to: None, ties: ties.clone(), waits: None };
        merge(&mut live, op, &zones);
    }
    if !ties.is_empty() {
        let skip = usize::from(live.sending);
        in_turn(&mut live.kept.outbox[skip..], &ties);
    }
    let kept = live.keep();
    if let Some(was) = was.as_ref().filter(|_| !kept) {
        live.kept = was.0.clone();
        live.unkept = was.1;
        live.leaving = leaving;
        return Some(false);
    }
    publish(&mut live);
    live.nudged = true;
    account.wake.notify_one();
    drop(live);
    // (Put back as a move is told of, what else is to be told is by whoever tells it: it may be of this very account.)
    if was.is_none() {
        tell_moves(&account);
    }
    Some(kept)
}

/// The changes of `ops` tied by `ties`, and those tied to them in turn (an event made of two already), put in the order
/// they are safe in, in the places they have among the others: what is made for them first, its times next, then the
/// event it was made of (which gives up nothing before all of the new ones are there), then that one's times.
fn in_turn(ops: &mut [Op], ties: &[Tie]) {
    let mut of: Vec<String> = ties.iter().map(|tie| tie.id.clone()).collect();
    let mut tied: Vec<usize> = Vec::new();
    loop {
        let more: Vec<usize> = (0..ops.len()).filter(|at| !tied.contains(at) && ops[*at].ties.iter().any(|tie| of.contains(&tie.id))).collect();
        if more.is_empty() {
            break;
        }
        of.extend(more.iter().flat_map(|at| ops[*at].ties.iter().map(|tie| tie.id.clone())));
        tied.extend(more);
    }
    // (Never over a move of one of them to another calendar: what was changed before it is told of where it was.)
    let from = ops.iter().rposition(|op| op.to.is_some() && tied.iter().any(|at| ops[*at].uid == op.uid)).map_or(0, |at| at + 1);
    tied.retain(|at| *at >= from);
    tied.sort_unstable();
    let made: Vec<String> = tied.iter().flat_map(|at| &ops[*at].ties).flat_map(|tie| tie.made.iter().cloned()).collect();
    let mut turns: Vec<Op> = tied.iter().map(|at| ops[*at].clone()).collect();
    turns.sort_by_key(|op| match () {
        _ if op.makes() => 0,
        _ if made.contains(&op.uid) => 1,
        _ if op.of_the_whole() => 2,
        _ => 3,
    });
    for (at, op) in tied.into_iter().zip(turns) {
        ops[at] = op;
    }
}

/// `op` sent: where it was the event others were made of, what it was made for is done, and no change after it is let go
/// of undoes it (the new event taken away again then, what the first gave up to it would be nowhere).
fn done_together(kept: &mut Kept, op: &Op) {
    if !op.of_the_whole() || op.makes() {
        return;
    }
    let done: Vec<&str> = op.ties.iter().filter(|tie| tie.from.is_none() && !tie.made.contains(&op.uid)).map(|tie| tie.id.as_str()).collect();
    for one in &mut kept.outbox {
        one.ties.retain(|tie| !done.contains(&tie.id.as_str()));
    }
}

/// The changes `found` to the calendar `id` of Outlook's, now `after`, as they are to be sent: of a series whose times
/// Outlook makes anew (see `outlook::made_anew`), each time still changed on its own sent as a change of the time it is
/// now (its id no longer what it was), after the series, those no longer there gone by themselves. What waited to be
/// sent of those times is so in what is sent now.
fn times_again(live: &mut Live, id: &str, found: &mut Vec<Found>, after: &Component) {
    let is_time = |event: &Component| event.property("RECURRENCE-ID").is_some();
    let anew: Vec<String> = found
        .iter()
        .filter(|(_, was, now)| matches!((was, now), (Some(was), Some(now)) if !is_time(now) && was.property("RRULE").is_some() && outlook::made_anew(was, now)))
        .map(|(uid, ..)| uid.clone())
        .collect();
    if anew.is_empty() {
        return;
    }
    let mut at = usize::from(live.sending);
    while let Some(op) = live.kept.outbox.get(at) {
        if op.to.is_none() && op.calendar == id && anew.contains(&op.uid) && op.after().or_else(|| op.before()).as_ref().is_some_and(is_time) {
            live.kept.outbox.remove(at);
        } else {
            at += 1;
        }
    }
    found.retain(|(uid, was, now)| !(anew.contains(uid) && now.as_ref().or(was.as_ref()).is_some_and(is_time)));
    for event in after.components.iter().filter(|c| c.name == "VEVENT" && is_time(c)) {
        let Some(uid) = event.property("UID").map(|p| p.value.trim().to_string()).filter(|uid| anew.contains(uid)) else { continue };
        let mut event = event.clone();
        crate::calendar::local::set(&mut event, "X-GLANCE-ID", None);
        found.push((uid, None, Some(event)));
    }
}

/// `op` among the changes waiting of `live`: made one with a change waiting to the same event (not one being sent),
/// else after them. Made one, nothing is left where the event comes back as it was.
fn merge(live: &mut Live, op: Op, zones: &Zones) {
    let skip = usize::from(live.sending);
    let key = op.key(zones);
    let waiting = live.kept.outbox.iter().skip(skip).position(|o| o.to.is_none() && o.waits.is_none() && o.calendar == op.calendar && o.key(zones) == key).map(|at| at + skip);
    let Some(at) = waiting else {
        if op.before != op.after {
            live.kept.outbox.push(op);
        }
        return;
    };
    let earlier = &live.kept.outbox[at];
    let mut merged = Op { before: earlier.before.clone(), series_time: earlier.series_time, ..op };
    merged.ties.extend(earlier.ties.iter().cloned());
    // (Back as it was: an event taken away and put back, one made and taken away, a time changed alone and changed
    // back to its series'.)
    let undone = merged.before == merged.after || (merged.series_time && merged.after.is_none());
    let moved_here = merged.ties.iter().any(|tie| tie.from.is_some());
    if undone && moved_here && !merged.series_time {
        // (An event moved here and taken away: nothing to send, but where it was is to be told once this may not be
        // undone any more.)
        live.kept.outbox[at] = merged;
    } else if undone {
        live.kept.outbox.remove(at);
        settle_moves(&mut live.kept, &merged.ties, true);
    } else {
        live.kept.outbox[at] = merged;
    }
}

/// The change `op`, let go of for the provider refused it, and those made with it (see `Tie`): those waiting let go of,
/// the events made for it that were sent taken away again, so that what it was made of stays whole.
fn let_go_together(kept: &mut Kept, op: &Op) {
    let mut together = op.ties.clone();
    let mut gone = vec![op.clone()];
    while let Some(at) = kept.outbox.iter().position(|one| one.ties.iter().any(|tie| together.iter().any(|of| of.id == tie.id))) {
        let one = kept.outbox.remove(at);
        together.extend(one.ties.iter().cloned());
        gone.push(one);
    }
    settle_moves(kept, &together, false);
    let mut made: Vec<String> = together.into_iter().flat_map(|tie| tie.made).collect();
    made.sort_unstable();
    made.dedup();
    for uid in made.into_iter().filter(|uid| !gone.iter().any(|op| op.uid == *uid && op.makes())) {
        let event = Component { name: "VEVENT".into(), properties: vec![crate::calendar::local::property("UID", &uid)], components: Vec::new() };
        kept.outbox.push(Op { calendar: op.calendar.clone(), uid, before: Some(ics::written(&[event])), after: None, at: 0, series_time: false, to: None, ties: Vec::new(), waits: None });
    }
}

/// The event `uid` of the calendar `from` (an account's) moved whole to the calendar `to` of the same account, by the
/// provider's own move (its id and those invited kept): shown at once, sent after (see `run`). Whether it was (both
/// calendars may be written, the event is in `from`, and the provider moves events: Google).
pub fn move_within(from: &str, uid: &str, to: &str) -> bool {
    let Some(account) = account_of(from) else { return false };
    let mut live = account.live.lock().unwrap();
    if live.gone || live.account.provider != Provider::Google {
        return false;
    }
    let id_of = |key: &str| live.kept.calendars.iter().find(|c| c.writable && calendar_key(&live.account.key, &c.id) == key).map(|c| c.id.clone());
    let (Some(source), Some(destination)) = (id_of(from), id_of(to)) else { return false };
    if source == destination {
        return false;
    }
    let events: Vec<Component> = live.shown.get(from).into_iter().flat_map(|shown| shown.components.iter()).filter(|c| c.name == "VEVENT" && c.property("UID").is_some_and(|p| p.value.trim() == uid)).cloned().collect();
    if events.is_empty() {
        return false;
    }
    let op = Op { calendar: source, uid: uid.to_string(), before: Some(ics::written(&events)), after: None, at: now_seconds(), series_time: false, to: Some(destination), ties: Vec::new(), waits: None };
    merge_move(&mut live, op);
    live.keep();
    publish(&mut live);
    live.nudged = true;
    account.wake.notify_one();
    true
}

/// The move `op` among the changes waiting of `live`: after them, unless it takes the event back where a move waiting
/// (not being sent, nothing waiting to the event after it) took it from: then neither is left.
fn merge_move(live: &mut Live, op: Op) {
    let skip = usize::from(live.sending);
    let outbox = &mut live.kept.outbox;
    let last = outbox.iter().rposition(|o| o.uid == op.uid).filter(|&at| at >= skip);
    let back = last.filter(|&at| outbox[at].to.as_deref() == Some(op.calendar.as_str()) && outbox[at].calendar == *op.to.as_ref().expect("a move"));
    match back {
        Some(at) => {
            outbox.remove(at);
        }
        None => outbox.push(op),
    }
}

/// The events of the series `uid` (its own, and its times': `recurringEventId`) moved from the calendar `from` kept to
/// `to`, as Google moved them (`answered`: the series as it is now).
fn moved_kept(kept: &mut Kept, from: &str, to: &str, uid: &str, answered: Option<Value>) {
    let Some(source) = kept.calendars.iter_mut().find(|c| c.id == from) else { return };
    let ids: Vec<String> = source.events.iter().filter(|(id, event)| *id == uid || super::remote::text(event, "recurringEventId") == Some(uid)).map(|(id, _)| id.clone()).collect();
    let events: Vec<(String, Value)> = ids.into_iter().filter_map(|id| source.events.remove(&id).map(|event| (id, event))).collect();
    let Some(destination) = kept.calendars.iter_mut().find(|c| c.id == to) else { return };
    destination.events.extend(events);
    if let Some(event) = answered {
        google::take(&mut destination.events, vec![event]);
    }
}

/// The time of its series an exception `exception` (an event with a RECURRENCE-ID) is for, as the series in `calendar`
/// has it: the series' own but its rules, at that time, as long (none where `calendar` has no such series).
fn series_time_of(calendar: &Component, exception: &Component) -> Option<Component> {
    let uid = exception.property("UID")?.value.trim();
    let series = calendar.components.iter().find(|c| c.name == "VEVENT" && c.property("RECURRENCE-ID").is_none() && c.property("UID").is_some_and(|p| p.value.trim() == uid))?;
    crate::calendar::edit::series_time(series, &values::moment(exception.property("RECURRENCE-ID")?)?)
}

/// A UID for an event made anew in the calendar `key`: Google's takes an id of its own kind (letters a to v and digits),
/// which is its UID too.
pub fn new_uid_for(key: &str) -> String {
    match account_of(key).map(|account| account.live.lock().unwrap().account.provider) {
        Some(Provider::Google) => super::remote::new_id(16),
        _ => crate::calendar::local::new_uid(),
    }
}

/// `event` as it is added to the calendar `key` (see `new_uid_for`).
pub fn new_event_for(key: &str, mut event: Component) -> Component {
    crate::calendar::local::set(&mut event, "UID", Some(crate::calendar::local::property("UID", &new_uid_for(key))));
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
    let mut live = live.lock().unwrap();
    if live.gone {
        return Err(Why::Cancelled);
    }
    // (A refresh token given anew in place of the one held: kept before the old is let go of.)
    if let Some(new) = tokens.refresh.as_deref().filter(|new| *new != refresh) {
        keep_token(&key, new);
    }
    live.access = Some((tokens.access.clone(), tokens.expires));
    Ok(tokens.access)
}

/// Each change not sent yet of `account`, sent in the order made, till one cannot be now: how long till the next may
/// be (a change waits while it may be undone, see `UNDO`), none where all were sent.
fn send_outbox(account: &Arc<Account>, token: &str) -> Result<Option<Duration>, Failure> {
    loop {
        let (op, provider) = {
            let mut live = account.live.lock().unwrap();
            if live.gone {
                return Ok(None);
            }
            // (The first not waiting for an event to be made elsewhere, at the front while it is sent.)
            let Some(at) = live.kept.outbox.iter().position(|op| op.waits.is_none()) else { return Ok(None) };
            let op = live.kept.outbox.remove(at);
            live.kept.outbox.insert(0, op.clone());
            let now = now_seconds();
            if !due(op.at, now) {
                return Ok(Some(Duration::from_secs(op.at + UNDO - now)));
            }
            live.sending = true;
            (op, live.account.provider)
        };
        let (before, after) = (op.before(), op.after());
        let sent = match (provider, &op.to) {
            _ if op.is_nothing() => Ok(None),
            (Provider::Google, Some(to)) => google::move_event(token, &op.calendar, &op.uid, to),
            (Provider::Google, None) => google::send(token, &op.calendar, &op.uid, before.as_ref(), after.as_ref()),
            (Provider::Microsoft, _) => outlook::send(token, &op.calendar, &op.uid, before.as_ref(), after.as_ref()),
        };
        let mut live = account.live.lock().unwrap();
        live.sending = false;
        if live.gone {
            return Ok(None);
        }
        let (mut then, mut refused) = (Vec::new(), false);
        match sent {
            Ok(answered) => {
                live.refused = None;
                if let Some(to) = &op.to {
                    moved_kept(&mut live.kept, &op.calendar, to, &op.uid, answered);
                    if live.kept.outbox.first() == Some(&op) {
                        live.kept.outbox.remove(0);
                    }
                    live.keep();
                    publish(&mut live);
                    drop(live);
                    told();
                    continue;
                }
                // (An event Outlook made is known by the id it gave it, not the one Glance made.)
                let made_as = answered.as_ref().filter(|_| provider == Provider::Microsoft && before.is_none()).and_then(|event| super::remote::text(event, "id")).filter(|id| *id != op.uid).map(str::to_string);
                if let Some(calendar) = live.kept.calendars.iter_mut().find(|c| c.id == op.calendar) {
                    took(calendar, provider, &op, before.as_ref(), after.is_some(), answered);
                    if provider == Provider::Microsoft {
                        then = series_sent(calendar, made_as.as_deref().unwrap_or(&op.uid), before.as_ref(), after.as_ref());
                    }
                }
                if let Some(id) = made_as {
                    renamed(&mut live.kept, &op, &id);
                    store::renamed(&calendar_key(&live.account.key, &op.calendar), &op.uid, &id);
                }
            }
            Err(failure) if failure.passes() => return Err(failure),
            // Refused: let go of, said on the account (see `Live::trouble`), the event shown as the provider has it
            // (read whole again next).
            Err(failure) => {
                crate::journal::note(format!("calendar: a change was not taken by {} ({failure:?})", provider.name()));
                live.refused = Some(match failure {
                    Failure::Refused(status) | Failure::Server(status) => status,
                    _ => 410,
                });
                if let Some(calendar) = live.kept.calendars.iter_mut().find(|c| c.id == op.calendar) {
                    calendar.cursor = None;
                }
                refused = true;
            }
        }
        if live.kept.outbox.first() == Some(&op) {
            live.kept.outbox.remove(0);
        }
        // (The times taken out of a series sent, before anything else of it.)
        live.kept.outbox.splice(0..0, then);
        if refused {
            let_go_together(&mut live.kept, &op);
        } else {
            settle_moves(&mut live.kept, &op.ties, true);
            done_together(&mut live.kept, &op);
        }
        live.keep();
        publish(&mut live);
        drop(live);
        tell_moves(account);
        told();
    }
}

/// The event `op` sent to `calendar` as the provider has it now, kept (and what was sent for it no longer shown over
/// it): as it `answered`, else taken away where it was (`before`, none `kept`).
fn took(calendar: &mut KeptCalendar, provider: Provider, op: &Op, before: Option<&Component>, kept: bool, answered: Option<Value>) {
    match (answered, kept) {
        (Some(event), _) => match provider {
            Provider::Google => google::take(&mut calendar.events, vec![event]),
            Provider::Microsoft => outlook::take(&mut calendar.events, vec![event], false),
        },
        (None, false) => {
            // (A time of a Google series taken away is an event of its own, by its own id: the series stays.)
            let exception = before.filter(|event| event.property("RECURRENCE-ID").is_some());
            let id = exception.map_or(Some(op.uid.clone()), |event| event.text("X-GLANCE-ID"));
            if let Some(id) = id {
                calendar.events.remove(&id);
                // (The times of a series taken away go with it.)
                if exception.is_none() {
                    calendar.events.retain(|_, event| !["recurringEventId", "seriesMasterId"].iter().any(|of| super::remote::text(event, of) == Some(id.as_str())));
                }
            }
        }
        (None, true) => {}
    }
}

/// The event `uid` of a calendar of Outlook's, changed from `before` to `after` and sent: where it repeats or did, and
/// comes at other times now, its times as they were read are let go of, and it is read again next (see `outlook::OUT`).
/// The times taken out of it since, each to be sent after it.
fn series_sent(calendar: &mut KeptCalendar, uid: &str, before: Option<&Component>, after: Option<&Component>) -> Vec<Op> {
    let repeats = |event: &Component| event.property("RRULE").is_some();
    if after.or(before).is_none_or(|event| event.property("RECURRENCE-ID").is_some()) || ![before, after].into_iter().flatten().any(repeats) {
        return Vec::new();
    }
    let out = after.filter(|after| repeats(after)).map(|after| outlook::taken_since(before, after)).unwrap_or_default();
    let same = before.zip(after).is_some_and(|(before, after)| repeats(before) && repeats(after) && !outlook::made_anew(before, after));
    if same {
        // (Its title or place changed, or times taken out: the others are when they were.)
        outlook::let_go(&mut calendar.events, uid, &out);
    } else {
        calendar.events.retain(|_, event| super::remote::text(event, "seriesMasterId") != Some(uid));
        if let (Some(event), Some(Value::Object(series))) = (after.filter(|after| repeats(after)), calendar.events.get_mut(uid)) {
            series.insert(outlook::OUT.into(), outlook::taken_out(event).into());
            series.remove(outlook::OWN_TIMES);
            series.remove(outlook::CANCELLED);
        }
        calendar.cursor = None;
    }
    let mut ops = Vec::new();
    for mut time in after.into_iter().flat_map(|after| out.iter().filter_map(|at| crate::calendar::edit::series_time(after, at))) {
        crate::calendar::local::set(&mut time, "UID", Some(crate::calendar::local::property("UID", uid)));
        ops.push(Op { calendar: calendar.id.clone(), uid: uid.to_string(), before: Some(ics::written(&[time])), after: None, at: 0, series_time: false, to: None, ties: Vec::new(), waits: None });
    }
    ops
}

/// The event `op` made known from now on by `id`, the one the provider gave it: the changes waiting to it, and its
/// colour, by that id (`op` itself is the first waiting).
fn renamed(kept: &mut Kept, op: &Op, id: &str) {
    let rename = |text: &mut Option<String>| {
        if let Some(mut event) = text.as_deref().and_then(event_of) {
            crate::calendar::local::set(&mut event, "UID", Some(ics::Property { name: "UID".into(), parameters: Vec::new(), value: id.to_string() }));
            *text = Some(ics::written(std::slice::from_ref(&event)));
        }
    };
    for waiting in kept.outbox.iter_mut().skip(1).filter(|waiting| waiting.calendar == op.calendar && waiting.uid == op.uid) {
        waiting.uid = id.to_string();
        rename(&mut waiting.before);
        rename(&mut waiting.after);
    }
    for made in kept.outbox.iter_mut().skip(1).filter(|waiting| waiting.calendar == op.calendar).flat_map(|waiting| &mut waiting.ties).flat_map(|tie| &mut tie.made).filter(|made| **made == op.uid) {
        *made = id.to_string();
    }
    // (Its own, and those of its times: see `outlook::colour_key`.)
    let of = format!("{}@", op.uid);
    let named: Vec<String> = kept.colours.keys().filter(|key| **key == op.uid || key.starts_with(&of)).cloned().collect();
    for key in named {
        if let Some(colour) = kept.colours.remove(&key) {
            kept.colours.insert(key.replacen(&op.uid, id, 1), colour);
        }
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
    let (mut refused, mut refused_of) = (None, Vec::new());
    for found in listed {
        let mut calendar = account.live.lock().unwrap().kept.calendars.iter().find(|c| c.id == found.id).cloned().unwrap_or_default();
        (calendar.id, calendar.name, calendar.colour, calendar.primary, calendar.writable) = (found.id.clone(), found.name, found.colour, found.primary, found.writable);
        let moved = today.plus(-BEFORE).number() - calendar.from > MOVED;
        // (Read before its window's end was kept: read whole once more, for what a series lacks in it to be told.)
        if moved || calendar.to.is_none() {
            calendar.cursor = None;
        }
        for _ in 0..2 {
            let whole = calendar.cursor.is_none();
            if whole {
                calendar.from = today.plus(-BEFORE).number();
                calendar.to = Some(today.plus(AFTER).number());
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
                Provider::Microsoft => outlook::read(token, &calendar.id, calendar.cursor.as_deref(), from, to).and_then(|got| {
                    let mut changed: std::collections::BTreeSet<String> = got.events.iter().filter_map(|event| super::remote::text(event, "id")).map(str::to_string).collect();
                    outlook::with_series(&mut changed, &calendar.events);
                    outlook::take(&mut calendar.events, got.events, got.whole);
                    outlook::read_series(token, &mut calendar.events, &changed)?;
                    Ok(got.cursor)
                }),
            };
            match result {
                Ok(cursor) => {
                    calendar.cursor = cursor;
                    break;
                }
                // What the cursor stood for is gone: read whole.
                Err(Failure::Gone) if !whole => calendar.cursor = None,
                // A calendar that cannot be read (one shared, its sharing changed): kept as it was, read whole next,
                // the others read still.
                Err(Failure::Refused(status)) => {
                    refused = Some(status);
                    refused_of.push(calendar.id.clone());
                    calendar.cursor = None;
                    break;
                }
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
    live.refused_of = Some(refused_of);
    live.standing = refused.map_or(Standing::Ready, |status| Standing::Failing(Why::Answer(status)));
    live.keep();
    publish(&mut live);
    Ok(())
}

/// How long after `tries` rounds failed in a row the next is made: a minute, twice that each time, at most 15 minutes,
/// and never sooner than the server asked.
fn backoff(tries: u32, asked: Option<u64>) -> Duration {
    let doubled = RETRY * 2u32.pow(tries.saturating_sub(1).min(4));
    doubled.min(Duration::from_secs(15 * 60)).max(Duration::from_secs(asked.unwrap_or(0)))
}

/// What comes of a round of an account's: read, the next made in the time given, the token it was made with refused
/// for the first time (a new one had, and the round made again at once), or failed, said as why, the next made no
/// sooner than the time given.
#[derive(Debug, PartialEq)]
enum Settled {
    Read(Duration),
    Anew,
    Failed(Why, Duration),
}

/// What comes of a round that came to `round`, after `tries` failed in a row before it, the one before it made again
/// for its token refused where `anew` says so. A token refused is not a connection failing: the provider let go of it
/// before its time (its owner signed out, for one), and a new one is had at once. Only a new one refused as well is a
/// failure (the refresh token given up on is said as "sign in again", see `run`).
fn settle(round: Result<Option<Duration>, Failure>, tries: u32, anew: bool) -> Settled {
    match round {
        Ok(waiting) => Settled::Read(waiting.map_or(EVERY, |waiting| waiting.min(EVERY))),
        Err(Failure::Token) if !anew => Settled::Anew,
        Err(failure) => {
            let (why, asked) = match failure {
                Failure::Refused(status) | Failure::Server(status) => (Why::Answer(status), None),
                Failure::Token => (Why::Answer(401), None),
                Failure::Limited(asked) => (Why::Unreached, asked),
                Failure::Unreached | Failure::Gone => (Why::Unreached, None),
            };
            Settled::Failed(why, backoff(tries + 1, asked))
        }
    }
}

/// `account` read and its changes sent, again and again, till it is disconnected.
/// How long what is kept of an account that could not be read is left before it is read again.
const READ_AGAIN: Duration = Duration::from_secs(1);

fn run(account: Arc<Account>) {
    let mut next = Instant::now();
    // (After a round failed: no call before then, not even for a change made.)
    let mut hold: Option<Instant> = None;
    let mut tries = 0;
    // (The round before made again for its token refused.)
    let mut anew = false;
    // (How long what could not be kept is left before it is tried again: longer each time, for it may never be.)
    let mut kept_again = READ_AGAIN;
    loop {
        {
            let mut live = account.live.lock().unwrap();
            // (What could not be kept, or told of where it was moved from, tried again: signed in or not.)
            if live.unkept {
                kept_again = if live.keep() { READ_AGAIN } else { (kept_again * 2).min(RETRY) };
            }
            if !live.kept.settled.is_empty() && !live.gone {
                drop(live);
                tell_moves(&account);
                live = account.live.lock().unwrap();
            }
            let now = Instant::now();
            let held = hold.filter(|until| now < *until);
            let most = if live.unkept || !live.kept.settled.is_empty() { kept_again } else { Duration::MAX };
            // (One that could not be kept since is tried again in a moment, whatever is waited for.)
            let was_kept = !live.unkept;
            let calm = |live: &Live| !live.gone && !(was_kept && live.unkept);
            let (mut live, _) = match held {
                Some(until) => account.wake.wait_timeout_while(live, (until - now).min(most), |live| calm(live)).unwrap(),
                None => account.wake.wait_timeout_while(live, next.saturating_duration_since(now).min(most), |live| calm(live) && !live.nudged).unwrap(),
            };
            if live.gone {
                // (Its calendars and files went as it was disconnected: see `follow_settings`.)
                let (provider, revoke) = (live.account.provider, live.revoke.take());
                drop(live);
                if let Some(refresh) = revoke {
                    oauth::revoke(provider, &refresh);
                }
                return;
            }
            match held {
                Some(until) if Instant::now() < until => continue,
                Some(_) => hold = None,
                None if !live.nudged && Instant::now() < next => continue,
                None => {}
            }
            live.nudged = false;
            if live.unread {
                if live.read().is_err() {
                    next = Instant::now() + READ_AGAIN;
                    continue;
                }
                publish(&mut live);
                drop(live);
                told();
                live = account.live.lock().unwrap();
            }
            if live.standing == Standing::SignInAgain {
                // (Not tried again till it is signed in to again: see `connect`.)
                next = Instant::now() + Duration::from_secs(24 * 3600);
                continue;
            }
        }
        let token = access(&account.live);
        let round = match token {
            Ok(token) => send_outbox(&account, &token).and_then(|waiting| read(&account, &token).map(|()| waiting)),
            Err(Why::SignInAgain) => {
                let mut live = account.live.lock().unwrap();
                live.refused_of = None;
                live.standing = Standing::SignInAgain;
                publish(&mut live);
                drop(live);
                told();
                continue;
            }
            Err(Why::Cancelled) => continue,
            Err(Why::NotBuiltIn) => {
                // (A build without the provider's registration reads none of its accounts: nothing to try again.)
                let mut live = account.live.lock().unwrap();
                live.standing = Standing::Failing(Why::NotBuiltIn);
                publish(&mut live);
                drop(live);
                told();
                next = Instant::now() + Duration::from_secs(24 * 3600);
                continue;
            }
            Err(Why::Answer(status)) => Err(Failure::Server(status)),
            Err(_) => Err(Failure::Unreached),
        };
        let mut live = account.live.lock().unwrap();
        live.asked = true;
        let settled = settle(round, tries, anew);
        anew = settled == Settled::Anew;
        next = match settled {
            Settled::Read(wait) => {
                tries = 0;
                Instant::now() + wait
            }
            Settled::Anew => {
                // (Nothing said of it: the round is made again at once, with a new token, see `access`.)
                live.access = None;
                Instant::now()
            }
            Settled::Failed(why, wait) => {
                tries += 1;
                live.standing = Standing::Failing(why);
                live.refused_of = None;
                let until = Instant::now() + wait;
                hold = Some(until);
                until
            }
        };
        if !live.gone {
            publish(&mut live);
        }
        drop(live);
        told();
    }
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
            return Err(Why::Unkept);
        }
        if let Some(account) = ACCOUNTS.lock().unwrap().iter().find(|a| a.live.lock().unwrap().account.key == known.key) {
            let mut live = account.live.lock().unwrap();
            live.access = Some((tokens.access.clone(), tokens.expires));
            live.standing = Standing::Reading;
            live.refused = None;
            live.nudged = true;
            account.wake.notify_one();
        }
        return Ok(Connected::Again(known.key.clone()));
    }
    // (One of this address kept here that the settings lost goes on as it was, with its changes not sent yet.)
    let key = left_of(&who_key, accounts).unwrap_or_else(|| format!("acc-{}", super::remote::new_id(8)));
    if !keep_token(&key, refresh) {
        return Err(Why::Unkept);
    }
    Ok(Connected::New(CalendarAccount { key, provider, email: who.email.clone(), who: who_key, open: None }))
}

/// How the account `key` is, for its row in the settings: when it was last read, and why not where it was not (none:
/// it is being read).
pub fn standing(key: &str) -> Option<Result<(), String>> {
    #[cfg(test)]
    if let Some((_, standing)) = PRETENDED.lock().unwrap().iter().find(|(of, _)| of == key) {
        return Some(standing.clone());
    }
    let accounts = ACCOUNTS.lock().unwrap();
    let account = accounts.iter().find(|a| a.live.lock().unwrap().account.key == key)?;
    let live = account.live.lock().unwrap();
    match (live.trouble(lang()), &live.standing) {
        (Some(why), _) => Some(Err(why)),
        (None, Standing::Reading) => None,
        (None, _) => Some(Ok(())),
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
/// How the accounts of these keys are said to stand, for a test (see `standing`).
#[cfg(test)]
static PRETENDED: Mutex<Vec<(String, Result<(), String>)>> = Mutex::new(Vec::new());

#[cfg(test)]
pub fn pretend_standing(standing: Vec<(String, Result<(), String>)>) {
    *PRETENDED.lock().unwrap() = standing;
}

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
        kept.outbox.push(Op { calendar: "primary".into(), uid: "e1".into(), before: Some(text(&before)), after: Some(text(&after)), at: 0, series_time: false, to: None, ties: Vec::new(), waits: None });
        kept.outbox.push(Op { calendar: "primary".into(), uid: "n1".into(), before: None, after: Some(text(&google::vevent(&serde_json::json!({ "id": "n1", "summary": "加", "start": { "date": "2026-12-08" } })).unwrap())), at: 0, series_time: false, to: None, ties: Vec::new(), waits: None });
        let kept: Kept = serde_json::from_slice(&serde_json::to_vec(&kept).unwrap()).unwrap();
        let shown = shown_of(&kept, &kept.calendars[0], Provider::Google);
        let titles: Vec<String> = shown.components.iter().filter_map(|c| c.text("SUMMARY")).collect();
        assert_eq!(titles, ["新", "加"]);
        // Taken away, it is not shown.
        let mut gone = kept.clone();
        gone.outbox = vec![Op { calendar: "primary".into(), uid: "e1".into(), before: Some(text(&before)), after: None, at: 0, series_time: false, to: None, ties: Vec::new(), waits: None }];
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
        let account = CalendarAccount { key: format!("acc-undo{}", super::super::remote::new_id(4)), provider: Provider::Google, email: String::new(), who: String::new(), open: None };
        let key = calendar_key(&account.key, "primary");
        let live = Live { standing: Standing::Ready, nudged: false, ..Live::new(account.clone(), kept) };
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
        // (A change waits as a deletion does, and changed back meanwhile, nothing is left to send.)
        assert!(matches!(send_outbox(&running, "no token"), Ok(Some(_))));
        assert!(change(&key, |calendar| crate::calendar::local::set(&mut calendar.components[0], "SUMMARY", Some(ics::Property { name: "SUMMARY".into(), parameters: Vec::new(), value: "a".into() }))));
        assert!(running.live.lock().unwrap().kept.outbox.is_empty());
        let_go(&running, &key);
    }

    /// A running Google account of one calendar ("primary") holding `events`, published: its calendar's key.
    fn running_google(events: Vec<Value>) -> (Arc<Account>, String) {
        let kept = Kept { calendars: vec![KeptCalendar { id: "primary".into(), writable: true, events: events.into_iter().map(|e| (e["id"].as_str().unwrap().to_string(), e)).collect(), ..KeptCalendar::default() }], ..Kept::default() };
        let account = CalendarAccount { key: format!("acc-t{}", super::super::remote::new_id(6)), provider: Provider::Google, email: String::new(), who: String::new(), open: None };
        let key = calendar_key(&account.key, "primary");
        let running = Arc::new(Account { live: Mutex::new(Live { standing: Standing::Ready, nudged: false, ..Live::new(account, kept) }), wake: Condvar::new() });
        publish(&mut running.live.lock().unwrap());
        ACCOUNTS.lock().unwrap().push(running.clone());
        (running, key)
    }

    /// An event moved from an account to another's calendar is shown there at once, and taken away from where it was once
    /// it is made there. Refused there, or its account disconnected, it is where it was again, with what was changed of
    /// it before. Taken away before it was made, it is taken away from both.
    #[test]
    fn an_event_moved_to_another_account_is_never_lost() {
        let _one = crate::pretending();
        let event = serde_json::json!({ "id": "e1", "summary": "a", "start": { "date": "2026-12-07" }, "end": { "date": "2026-12-08" }, "organizer": { "self": true } });
        let titles = |key: &str| -> Vec<String> { store::snapshot().calendars.iter().find(|c| c.key == key).map(|c| c.records.iter().filter_map(|r| r.master.as_ref()?.text("SUMMARY")).collect()).unwrap_or_default() };
        let outbox = |of: &Arc<Account>| of.live.lock().unwrap().kept.outbox.clone();
        let titled = |to: &'static str| move |calendar: &mut Component| crate::calendar::local::set(&mut calendar.components[0], "SUMMARY", Some(crate::calendar::local::property("SUMMARY", to)));
        let (from, was) = running_google(vec![event]);
        let (to, there) = running_google(Vec::new());
        // What became of the first change waiting to `to`, as `send_outbox` has it.
        let answered = |taken: bool| {
            let mut live = to.live.lock().unwrap();
            let op = live.kept.outbox.remove(0);
            if taken { settle_moves(&mut live.kept, &op.ties, true) } else { let_go_together(&mut live.kept, &op) }
            publish(&mut live);
            drop(live);
            tell_moves(&to);
        };
        assert!(change(&was, titled("b")));
        store::move_to(&was, "e1", &there).expect("moved");
        assert_eq!((titles(&was), titles(&there)), (vec![], vec!["b".to_string()]));
        assert_eq!(outbox(&from).iter().map(|op| op.waits.is_some()).collect::<Vec<_>>(), [false, true]);
        // Refused: it is where it was, what was changed of it still to be sent.
        answered(false);
        assert_eq!((titles(&was), titles(&there)), (vec!["b".to_string()], vec![]));
        assert_eq!(outbox(&from).iter().map(|op| op.waits.is_some()).collect::<Vec<_>>(), [false]);
        // Made there: taken away here only now.
        store::move_to(&was, "e1", &there).unwrap();
        assert!(outbox(&from)[1].waits.is_some());
        answered(true);
        assert!(outbox(&from)[1].waits.is_none() && outbox(&from)[1].after.is_none() && outbox(&from)[1].at == 0);
        assert!(to.live.lock().unwrap().kept.settled.is_empty() && titles(&was).is_empty());
        // Moved on before it is made: it is still where it was first that waits, for the last.
        from.live.lock().unwrap().kept.outbox.clear();
        publish(&mut from.live.lock().unwrap());
        let uid = store::move_to(&was, "e1", &there).unwrap();
        let (third, last) = running_google(Vec::new());
        store::move_to(&there, &uid, &last).unwrap();
        assert!(outbox(&to).is_empty() && titles(&there).is_empty());
        assert_eq!(outbox(&from)[0].waits.as_ref(), Some(&outbox(&third)[0].ties[0].id));
        // That account disconnected: it is where it was.
        let unmade = unmade_in(&third.live.lock().unwrap().kept);
        assert_eq!(unmade.len(), 1);
        unmade.into_iter().for_each(|one| assert!(tell(one)));
        assert!(outbox(&from).is_empty() && titles(&was) == ["a"]);
        let_go(&third, &last);
        // Taken away there while it waits: may be undone, then it is taken away from both.
        store::move_to(&was, "e1", &there).unwrap();
        assert!(change(&there, |calendar| calendar.components.clear()));
        assert!(outbox(&to)[0].is_nothing() && titles(&there).is_empty() && outbox(&from)[0].waits.is_some());
        to.live.lock().unwrap().kept.outbox[0].at = 0;
        assert!(matches!(send_outbox(&to, "no token"), Ok(None)));
        assert!(outbox(&to).is_empty() && outbox(&from)[0].waits.is_none());
        // One waiting for another account's holds up nothing else.
        from.live.lock().unwrap().kept.outbox[0].waits = Some("x".into());
        assert!(matches!(send_outbox(&from, "no token"), Ok(None)));
        released(&from, "x", false);
        // One made here and not sent yet is taken along whole: refused there, it is to be made here again.
        let new = calendar("BEGIN:VEVENT\r\nUID:n1\r\nDTSTART;VALUE=DATE:20261209\r\nSUMMARY:new\r\nEND:VEVENT\r\n").components;
        assert!(change(&was, |calendar| calendar.components.extend(new)));
        store::move_to(&was, "n1", &there).unwrap();
        assert!(outbox(&from).is_empty() && titles(&there) == ["new"]);
        answered(false);
        assert!(titles(&there).is_empty() && titles(&was).contains(&"new".to_string()) && outbox(&from)[0].makes());
        let_go(&from, &was);
        let_go(&to, &there);
    }

    /// An event is taken away from where it is only once it is kept on the disk for where it goes: into this PC's calendar in
    /// the file of those put back, into an account's in what is kept of it. Where that cannot be written, it is not moved.
    #[test]
    fn an_event_is_not_taken_away_before_it_is_kept_where_it_goes() {
        use std::os::windows::fs::OpenOptionsExt;
        let _one = crate::pretending();
        let hold = |name: &str| std::fs::File::options().create(true).write(true).truncate(false).share_mode(0).open(folder().join(name)).unwrap();
        let event = serde_json::json!({ "id": "e1", "summary": "only one", "start": { "date": "2026-12-07" }, "end": { "date": "2026-12-08" }, "organizer": { "self": true } });
        let shown = |key: &str| store::snapshot().calendars.iter().find(|c| c.key == key).map_or(0, |c| c.records.iter().filter(|r| r.master.as_ref().is_some_and(|m| m.text("SUMMARY").as_deref() == Some("only one"))).count());
        let on_disk = |of: &Arc<Account>| kept_of(&of.live.lock().unwrap().account.key).unwrap().outbox;
        let (from, was) = running_google(vec![event]);
        let (to, there) = running_google(Vec::new());
        std::fs::create_dir_all(folder()).unwrap();
        // (The file of those put back read before.)
        store::forget_put_back("none");
        std::fs::write(folder().join("back.json"), "[]").unwrap();
        let held = hold("back.json");
        assert!(store::move_to(&was, "e1", store::LOCAL).is_none());
        assert!((shown(&was), shown(store::LOCAL)) == (1, 0) && from.live.lock().unwrap().kept.outbox.is_empty());
        drop(held);
        // One made here and not sent, to an account whose file is held: it is to be made here still.
        let new = calendar("BEGIN:VEVENT\r\nUID:n1\r\nDTSTART;VALUE=DATE:20261209\r\nSUMMARY:only one\r\nEND:VEVENT\r\n").components;
        assert!(change(&was, |calendar| calendar.components.extend(new)));
        let unsent = on_disk(&from);
        let held = hold(&file(&to.live.lock().unwrap().account.key, "json"));
        assert!(store::move_to(&was, "n1", &there).is_none() && store::move_to(&was, "e1", &there).is_none());
        assert!((shown(&was), shown(&there)) == (2, 0) && on_disk(&from) == unsent && from.live.lock().unwrap().kept.outbox == unsent);
        assert!(to.live.lock().unwrap().kept.outbox.is_empty());
        drop(held);
        // (While it is on its way both have it, not neither.)
        let moving = moving(&was, "n1", &[]);
        from.live.lock().unwrap().keep();
        assert!(on_disk(&from) == unsent && shown(&was) == 1);
        assert!(!move_in("acc-none:x", "n1", Vec::new(), moving));
        assert!(shown(&was) == 2 && on_disk(&from) == unsent);
        store::move_to(&was, "n1", &there).unwrap();
        assert!(on_disk(&from).is_empty() && on_disk(&to).len() == 1);

        let uid = store::move_to(&was, "e1", store::LOCAL).unwrap();
        assert!(std::fs::read_to_string(folder().join("back.json")).unwrap().contains(&uid) && on_disk(&from).len() == 1);
        assert_eq!((shown(&was), shown(store::LOCAL)), (0, 1));
        store::forget_put_back(&uid);
        let_go(&from, &was);
        let_go(&to, &there);
    }

    /// What is told of an event refused where it was moved, and cannot be yet (the file of the account it was in held, that not read
    /// since Glance started, or the file of those put back on this PC), is told again soon, though the account it was moved to is
    /// signed in to no more and has nothing to send.
    #[test]
    fn an_event_not_put_back_yet_is_soon() {
        use std::os::windows::fs::OpenOptionsExt;
        let _one = crate::pretending();
        let titles = |key: &str| -> Vec<String> { store::snapshot().calendars.iter().find(|c| c.key == key).map(|c| c.records.iter().filter_map(|r| r.master.as_ref()?.text("SUMMARY")).collect()).unwrap_or_default() };
        store::forget_put_back("none");
        for what in ["held", "unread", "this PC's"] {
            let (from, was) = running_google(Vec::new());
            let (to, there) = running_google(Vec::new());
            let new = calendar("BEGIN:VEVENT\r\nUID:n1\r\nDTSTART;VALUE=DATE:20261209\r\nSUMMARY:mine\r\nEND:VEVENT\r\n").components;
            assert!(change(&was, |calendar| calendar.components.extend(new)));
            store::move_to(&was, "n1", &there).unwrap();
            let name = file(&from.live.lock().unwrap().account.key, "json");
            let is_local = what == "this PC's";
            {
                let mut live = to.live.lock().unwrap();
                let mut op = live.kept.outbox.remove(0);
                if is_local {
                    op.ties.iter_mut().for_each(|tie| tie.from.as_mut().unwrap().calendar = store::LOCAL.into());
                }
                let_go_together(&mut live.kept, &op);
                live.keep();
                publish(&mut live);
            }
            let back = folder().join("back.json");
            if is_local {
                std::fs::write(&back, "[]").unwrap();
            }
            let held = std::fs::File::options().read(true).share_mode(0).open(if is_local { back } else { folder().join(name) }).unwrap();
            if what == "unread" {
                let mut live = from.live.lock().unwrap();
                *live = Live::begun(live.account.clone());
                assert!(live.unread);
            }
            // (Neither has a token: nothing is asked of anyone.)
            let threads = [&from, &to].map(|account| {
                let account = account.clone();
                std::thread::spawn(move || run(account))
            });
            std::thread::sleep(Duration::from_millis(500));
            let place = if is_local { store::LOCAL } else { &was };
            let is_there = || titles(place).contains(&"mine".to_string());
            assert!(!is_there() && to.live.lock().unwrap().kept.settled.len() == 1, "{what}");
            drop(held);
            assert!((0..100).any(|_| { std::thread::sleep(Duration::from_millis(100)); is_there() }), "{what}: in no calendar");
            assert!((0..100).any(|_| { std::thread::sleep(Duration::from_millis(100)); to.live.lock().unwrap().kept.settled.is_empty() }), "{what}");
            if is_local {
                store::forget_put_back("n1");
            }
            let_go(&from, &was);
            let_go(&to, &there);
            for account in [&from, &to] {
                account.live.lock().unwrap().gone = true;
                account.wake.notify_one();
            }
            threads.map(|thread| thread.join().unwrap());
        }
    }

    /// An event refused where it was moved is put back once, and never over what became of it since: where the account it was in
    /// cannot keep it, it is not shown there till it can. Where that it was told of cannot be kept, it is not told of again.
    #[test]
    fn an_event_put_back_in_an_account_is_never_over_a_newer_one() {
        use std::os::windows::fs::OpenOptionsExt;
        let _one = crate::pretending();
        let hold = |of: &Arc<Account>| std::fs::File::options().read(true).share_mode(0).open(folder().join(file(&of.live.lock().unwrap().account.key, "json"))).unwrap();
        let titles = |key: &str| -> Vec<String> { store::snapshot().calendars.iter().find(|c| c.key == key).map(|c| c.records.iter().filter_map(|r| r.master.as_ref()?.text("SUMMARY")).collect()).unwrap_or_default() };
        let titled = |to: &'static str| move |calendar: &mut Component| crate::calendar::local::set(&mut calendar.components[0], "SUMMARY", Some(crate::calendar::local::property("SUMMARY", to)));
        let settled = |of: &Arc<Account>| kept_of(&of.live.lock().unwrap().account.key).unwrap().settled.len();
        let (from, was) = running_google(Vec::new());
        let (to, there) = running_google(Vec::new());
        let refused = || {
            let mut live = to.live.lock().unwrap();
            let op = live.kept.outbox.remove(0);
            let_go_together(&mut live.kept, &op);
            live.keep();
            publish(&mut live);
        };
        let moved = |uid: &str| {
            let new = calendar(&format!("BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART;VALUE=DATE:20261209\r\nSUMMARY:before\r\nEND:VEVENT\r\n")).components;
            assert!(change(&was, |calendar| calendar.components.extend(new)));
            store::move_to(&was, uid, &there).unwrap();
            assert!(titles(&was).is_empty());
            refused();
        };
        moved("n1");
        let held = hold(&from);
        tell_moves(&to);
        assert!(titles(&was).is_empty() && from.live.lock().unwrap().kept.outbox.is_empty(), "shown, or to be sent, and not kept");
        drop(held);
        tell_moves(&to);
        assert_eq!((titles(&was), settled(&to)), (vec!["before".to_string()], 0));
        // Put back, and that not kept: changed since, or taken away.
        for taken_away in [false, true] {
            assert!(change(&was, |calendar| calendar.components.clear()));
            moved(if taken_away { "n3" } else { "n2" });
            let held = hold(&to);
            tell_moves(&to);
            assert_eq!(titles(&was), ["before"]);
            assert!(if taken_away { change(&was, |calendar| calendar.components.clear()) } else { change(&was, titled("since")) });
            tell_moves(&to);
            drop(held);
            assert_eq!(settled(&to), 1);
            tell_moves(&to);
            let left: &[&str] = if taken_away { &[] } else { &["since"] };
            assert_eq!((titles(&was), settled(&to)), (left.iter().map(|title| title.to_string()).collect(), 0));
        }
        let_go(&from, &was);
        let_go(&to, &there);
    }

    /// Against Google itself (run by hand, with the leave of whose accounts they are): the two accounts kept in the
    /// folder `GLANCE_LIVE_CALENDARS`, by their own tokens. An event made in the first one's own calendar is made to
    /// repeat and changed in each scope, moved to the other's and back from a calendar that refuses it: after each, what
    /// a whole reading of Google's says is what Glance showed before it was sent. All that is made is taken away again.
    /// Says only of the events it makes.
    #[test]
    #[ignore]
    fn live_a_repeating_event_is_with_google_as_shown() {
        use crate::calendar::edit::{Change, Field, Scope};
        use crate::calendar::repeat::{Ends, Repeat, Unit};
        const TITLE: &str = "Glance 重复日程测试";
        let _one = crate::pretending();
        let kept_in = PathBuf::from(std::env::var("GLANCE_LIVE_CALENDARS").expect("the folder the accounts are kept in"));
        std::fs::create_dir_all(folder()).unwrap();
        let mut accounts = Vec::new();
        for entry in std::fs::read_dir(&kept_in).unwrap().flatten().filter(|entry| entry.path().extension().is_some_and(|e| e == "token")) {
            std::fs::copy(entry.path(), folder().join(entry.file_name())).unwrap();
            let key = entry.path().file_stem().unwrap().to_string_lossy().into_owned();
            let account = Arc::new(Account { live: Mutex::new(Live::new(CalendarAccount { key, provider: Provider::Google, email: String::new(), who: String::new(), open: None }, Kept::default())), wake: Condvar::new() });
            ACCOUNTS.lock().unwrap().push(account.clone());
            accounts.push(account);
        }
        assert_eq!(accounts.len(), 2);
        let token = |of: &Arc<Account>| access(&of.live).expect("signed in");
        // (Whole, not by the cursor: as Google has it, whatever was kept.)
        let read_whole = |of: &Arc<Account>| {
            of.live.lock().unwrap().kept.calendars.iter_mut().for_each(|c| c.cursor = None);
            read(of, &token(of)).expect("read");
        };
        accounts.iter().for_each(read_whole);
        let primary = |of: &Arc<Account>| {
            let live = of.live.lock().unwrap();
            calendar_key(&live.account.key, &live.kept.calendars.iter().find(|c| c.primary).unwrap().id)
        };
        let (own, other) = (primary(&accounts[0]), primary(&accounts[1]));
        let here = crate::calendar::zone::windows_zones::this_pc();
        let first = Day::of(2027, 1, 11).unwrap();
        // The times of the test's events there: when, titled, by which event.
        let times = |key: &str| -> Vec<(i64, i64, String, String)> {
            let snapshot = store::snapshot();
            let days = store::project(&snapshot, first.plus(-10), first.plus(120), here.as_ref());
            let mut found: Vec<_> = days.days.iter().flatten().filter(|s| snapshot.calendars[s.calendar].key == key && s.occurrence.title.starts_with(TITLE)).map(|s| {
                let events::When::Timed { start, end } = s.occurrence.when else { panic!("a time") };
                (start, end, s.occurrence.title.clone(), s.occurrence.uid.clone())
            }).collect();
            found.sort();
            found.dedup();
            found
        };
        let sent = |of: &Arc<Account>| {
            for _ in 0..10 {
                of.live.lock().unwrap().kept.outbox.iter_mut().for_each(|op| op.at = 0);
                if of.live.lock().unwrap().kept.outbox.iter().all(|op| op.waits.is_some()) {
                    break;
                }
                send_outbox(of, &token(of)).expect("sent");
            }
        };
        // Sent and read again whole: as it was shown.
        let same = |what: &str| {
            let shown = (times(&own), times(&other));
            accounts.iter().for_each(&sent);
            // (An event let go of once it was made elsewhere.)
            accounts.iter().for_each(&sent);
            assert!(accounts.iter().all(|of| of.live.lock().unwrap().refused.is_none()), "{what}: refused");
            assert!(accounts.iter().all(|of| of.live.lock().unwrap().kept.outbox.is_empty()), "{what}: not sent");
            accounts.iter().for_each(read_whole);
            let now = (times(&own), times(&other));
            println!("{what}: {} there, {} in the other", now.0.len(), now.1.len());
            assert_eq!(now, shown, "{what}");
        };
        let tried = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert!(times(&own).is_empty() && times(&other).is_empty(), "left by a test before");
            // (A change made to the `n`th of its times there are.)
            let make = |key: &str, n: usize, scope: Scope, change: Change| {
                let (start, end, _, uid) = times(key)[n].clone();
                store::change(key, &uid, events::Slot::Instant(start), events::When::Timed { start, end }, scope, change).expect("changed")
            };
            let set = |field: Field| Change::Set(field);
            let start = crate::calendar::zone::instant(here.as_ref(), values::wall(first, 10 * 3600));
            assert!(store::add(&own, crate::calendar::edit::new_event("", TITLE, events::When::Timed { start, end: start + 3600 })));
            same("a plain event");
            let mut twice = Repeat { ends: Ends::Count(12), ..Repeat::every(Unit::Week, first, false) };
            twice.weekdays[2] = true;
            make(&own, 0, Scope::All, set(Field::Repeat(Some(twice))));
            assert_eq!(times(&own).len(), 12);
            same("Mondays and Wednesdays, 12 times");
            make(&own, 2, Scope::One, set(Field::Title(format!("{TITLE}（改）"))));
            make(&own, 4, Scope::One, Change::Delete);
            assert_eq!(times(&own).len(), 11);
            same("one renamed, one taken out");
            let (start, end, ..) = times(&own)[7].clone();
            let split = store::change(&own, &times(&own)[7].3, events::Slot::Instant(start), events::When::Timed { start, end }, Scope::Later, set(Field::When(events::When::Timed { start: start + 3600, end: end + 5400 }))).unwrap();
            same("an hour later from the eighth on");
            store::undo(split);
            same("that undone once it was sent");
            let (start, end, ..) = times(&own)[0].clone();
            make(&own, 0, Scope::All, set(Field::When(events::When::Timed { start: start + 1800, end: end + 1800 })));
            same("all of them half an hour later");
            make(&own, 6, Scope::Later, set(Field::Repeat(Some(Repeat { every: 2, ends: Ends::Until(first.plus(100)), ..Repeat::every(Unit::Week, first.plus(28), false) }))));
            same("every other week from the seventh on");
            make(&own, 0, Scope::All, Change::Set(Field::Colour(Some(11))));
            let uid = times(&own)[0].3.clone();
            store::move_to(&own, &uid, &other).expect("moved");
            same("moved to the other account");
            assert!(!times(&other).is_empty());
            // A calendar there is not: refused, and it is where it was.
            let gone = KeptCalendar { id: "no-such-calendar@group.calendar.google.com".into(), name: "x".into(), writable: true, ..KeptCalendar::default() };
            let nowhere = {
                let mut live = accounts[0].live.lock().unwrap();
                let key = calendar_key(&live.account.key, &gone.id);
                live.kept.calendars.push(gone);
                publish(&mut live);
                key
            };
            let was = times(&other);
            store::move_to(&other, &was[0].3, &nowhere).expect("moved");
            assert!(times(&other).is_empty());
            sent(&accounts[0]);
            assert!(accounts[0].live.lock().unwrap().refused.take().is_some(), "refused");
            assert_eq!(times(&other), was, "where it was");
            same("moved where it is refused");
            make(&other, 1, Scope::All, set(Field::Repeat(None)));
            assert_eq!(times(&other).len(), 1);
            same("not repeating any more");
            let ends_of_months = Repeat { ends: Ends::Count(3), ..Repeat::every(Unit::Month, first, false) };
            make(&other, 0, Scope::All, set(Field::Repeat(Some(Repeat { in_month: crate::calendar::repeat::InMonth::Last, ..ends_of_months }))));
            same("the last such weekday of three months");
        }));
        // All of them taken away, whatever became of the test.
        accounts.iter().for_each(|of| of.live.lock().unwrap().kept.outbox.clear());
        accounts.iter().for_each(read_whole);
        for key in [&own, &other] {
            let mut uids: Vec<String> = times(key).into_iter().map(|(.., uid)| uid).collect();
            uids.dedup();
            println!("taken away: {}", uids.len());
            change(key, |calendar| uids.iter().for_each(|uid| crate::calendar::local::remove(calendar, uid)));
        }
        accounts.iter().for_each(&sent);
        accounts.iter().for_each(read_whole);
        let left = times(&own).len() + times(&other).len();
        println!("left: {left}");
        accounts.iter().for_each(|of| {
            let key = of.live.lock().unwrap().account.key.clone();
            for calendar in calendars_of(&key) {
                store::unpublish(&calendar);
            }
            let_go(of, "");
        });
        assert_eq!(left, 0);
        if let Err(why) = tried {
            std::panic::resume_unwind(why);
        }
    }

    /// The local calendar's event refused by the account it was moved to is in the local calendar again, whole.
    #[test]
    fn a_local_event_an_account_refuses_is_local_again() {
        let _one = crate::pretending();
        let (to, there) = running_google(Vec::new());
        let own = || store::snapshot().calendars.iter().find(|c| c.key == store::LOCAL).map(|c| c.records.iter().filter(|r| r.uid.starts_with("mv")).cloned().collect::<Vec<_>>()).unwrap_or_default();
        let new = calendar("BEGIN:VEVENT\r\nUID:mv1\r\nDTSTART:20261207T020000Z\r\nRRULE:FREQ=WEEKLY\r\nSUMMARY:x\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:mv1\r\nRECURRENCE-ID:20261214T020000Z\r\nDTSTART:20261214T030000Z\r\nSUMMARY:y\r\nEND:VEVENT\r\n").components;
        store::change_local(Arc::new(move |calendar: &mut Component| calendar.components.extend(new.iter().cloned())));
        let was = own();
        store::move_to(store::LOCAL, "mv1", &there).unwrap();
        assert!(own().is_empty());
        let sent = to.live.lock().unwrap().kept.outbox.clone();
        assert_eq!(sent.len(), 2);
        assert!(sent[0].makes() && sent.iter().all(|op| op.ties[0].from.is_some()));
        // Its series made and the time changed refused: the series is taken away there again.
        let mut live = to.live.lock().unwrap();
        live.kept.outbox.remove(0);
        settle_moves(&mut live.kept, &sent[0].ties, true);
        assert!(live.kept.settled.is_empty(), "a time of it is still to be sent");
        live.kept.outbox.remove(0);
        let_go_together(&mut live.kept, &sent[1]);
        assert!(live.kept.outbox.len() == 1 && live.kept.outbox[0].after.is_none() && live.kept.outbox[0].uid == sent[0].uid);
        drop(live);
        tell_moves(&to);
        assert_eq!(own(), was);
        store::change_local(Arc::new(|calendar: &mut Component| crate::calendar::local::remove(calendar, "mv1")));
        let_go(&to, &there);
    }

    /// Two events made of one from a time on, with a time after it changed on its own: the new one is sent first, that
    /// time of it next, and only then does the first give those times up, so that whatever is refused before leaves it
    /// whole. Once it has, nothing refused after takes the new one away.
    #[test]
    fn an_event_made_two_gives_up_nothing_before_the_other_is_whole() {
        use crate::calendar::edit::{Change, Field, Scope};
        let _one = crate::pretending();
        let first = Day::of(2026, 12, 7).unwrap();
        let at = |day: Day, hour: i64| super::super::remote::wall_text(values::wall(day, hour * 3600)) + "Z";
        let series = serde_json::json!({ "id": "s1", "summary": "a", "start": { "dateTime": at(first, 2), "timeZone": "UTC" }, "end": { "dateTime": at(first, 3), "timeZone": "UTC" }, "recurrence": ["RRULE:FREQ=WEEKLY"], "organizer": { "self": true } });
        let own = serde_json::json!({ "id": "s1_20261228T020000Z", "recurringEventId": "s1", "originalStartTime": { "dateTime": at(first.plus(21), 2) }, "summary": "own", "start": { "dateTime": at(first.plus(22), 5) }, "end": { "dateTime": at(first.plus(22), 6) }, "organizer": { "self": true } });
        let (running, key) = running_google(vec![series, own]);
        let start = values::wall(first.plus(14), 2 * 3600);
        let when = |start: i64| events::When::Timed { start, end: start + 3600 };
        let before = store::change(&key, "s1", events::Slot::Instant(start), when(start), Scope::Later, Change::Set(Field::When(when(start + 3600)))).expect("changed");
        let fresh = before.fresh.clone().unwrap();
        let sent = running.live.lock().unwrap().kept.outbox.clone();
        let is_time = |op: &Op| op.after().or_else(|| op.before()).is_some_and(|event| event.property("RECURRENCE-ID").is_some());
        assert_eq!(sent.iter().map(|op| (op.uid == fresh, is_time(op))).collect::<Vec<_>>(), [(true, false), (true, true), (false, false), (false, true)]);
        // Made two again, from a time before and from one after: all of the new ones are still before the first gives up
        // anything, and its own times after that.
        let at_time = |n: i64| values::wall(first.plus(7 * n), 2 * 3600);
        store::change(&key, "s1", events::Slot::Instant(at_time(1)), when(at_time(1)), Scope::Later, Change::Set(Field::Title("b".into()))).expect("changed");
        store::change(&key, &fresh, events::Slot::Instant(at_time(4) + 3600), when(at_time(4) + 3600), Scope::Later, Change::Set(Field::Title("c".into()))).expect("changed");
        let again = running.live.lock().unwrap().kept.outbox.clone();
        let kinds: Vec<(bool, bool)> = again.iter().map(|op| (op.uid == "s1", is_time(op))).collect();
        assert_eq!(again.iter().filter(|op| op.makes()).count(), 3, "{kinds:?}");
        let of_first = kinds.iter().position(|kind| kind.0).unwrap();
        assert!(kinds[of_first..].iter().all(|kind| kind.0) && !kinds[of_first].1, "{kinds:?}");
        // The time of the new one refused: it goes, and the first is not changed.
        let mut kept = Kept { outbox: sent[2..].to_vec(), ..Kept::default() };
        let_go_together(&mut kept, &sent[1]);
        assert_eq!(kept.outbox.iter().map(|op| (op.uid.clone(), op.after.is_none())).collect::<Vec<_>>(), [(fresh.clone(), true)]);
        // The first ended, then what is left of its own times refused: the new one stays.
        let mut kept = Kept { outbox: sent[3..].to_vec(), ..Kept::default() };
        done_together(&mut kept, &sent[2]);
        let last = kept.outbox.remove(0);
        let_go_together(&mut kept, &last);
        assert!(kept.outbox.is_empty());
        let_go(&running, &key);
    }

    fn let_go(running: &Arc<Account>, key: &str) {
        ACCOUNTS.lock().unwrap().retain(|a| !Arc::ptr_eq(a, running));
        store::unpublish(key);
        forget(&running.live.lock().unwrap().account.key);
    }

    /// An event moved to another calendar of its Google account is shown there at once, whole (its series and its
    /// times), with a change waiting to it before; moved back before it was sent, nothing is left to send. Sent, what is
    /// kept of it is the other calendar's.
    #[test]
    fn an_event_moved_within_its_account_is_shown_there_and_moved_back_is_not_sent() {
        let _one = crate::pretending();
        let series = serde_json::json!({ "id": "s1", "summary": "组会", "start": { "dateTime": "2026-12-07T10:00:00+08:00", "timeZone": "Asia/Shanghai" }, "end": { "dateTime": "2026-12-07T11:00:00+08:00", "timeZone": "Asia/Shanghai" }, "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=4"], "attendees": [{ "email": "a@x", "self": true }, { "email": "b@x" }] });
        let moved = serde_json::json!({ "id": "s1_20261214T020000Z", "recurringEventId": "s1", "originalStartTime": { "dateTime": "2026-12-14T10:00:00+08:00" }, "summary": "组会（改期）", "start": { "dateTime": "2026-12-15T14:00:00+08:00" }, "end": { "dateTime": "2026-12-15T15:00:00+08:00" } });
        let other = serde_json::json!({ "id": "o1", "summary": "别的", "start": { "date": "2026-12-08" } });
        let events: BTreeMap<String, Value> = [series, moved, other].into_iter().map(|e| (e["id"].as_str().unwrap().to_string(), e)).collect();
        let kept = Kept { calendars: vec![KeptCalendar { id: "primary".into(), writable: true, events, ..KeptCalendar::default() }, KeptCalendar { id: "work".into(), writable: true, ..KeptCalendar::default() }], ..Kept::default() };
        let account = CalendarAccount { key: format!("acc-m{}", super::super::remote::new_id(6)), provider: Provider::Google, email: String::new(), who: String::new(), open: None };
        let (from, to) = (calendar_key(&account.key, "primary"), calendar_key(&account.key, "work"));
        let running = Arc::new(Account { live: Mutex::new(Live { standing: Standing::Ready, nudged: false, ..Live::new(account, kept) }), wake: Condvar::new() });
        publish(&mut running.live.lock().unwrap());
        ACCOUNTS.lock().unwrap().push(running.clone());
        let uids = |key: &str| -> Vec<String> { running.live.lock().unwrap().shown[key].components.iter().filter_map(|c| c.text("UID")).collect() };
        assert!(uids(&from).iter().filter(|uid| *uid == "s1").count() == 2);
        assert!(change(&from, |calendar| {
            for event in calendar.components.iter_mut().filter(|c| c.text("UID").as_deref() == Some("s1") && c.property("RECURRENCE-ID").is_none()) {
                crate::calendar::local::set(event, "X-GLANCE-COLOR", Some(ics::Property { name: "X-GLANCE-COLOR".into(), parameters: Vec::new(), value: "11".into() }));
            }
        }));
        assert!(move_within(&from, "s1", &to));
        assert_eq!(uids(&from), ["o1"]);
        assert_eq!(uids(&to), ["s1", "s1"]);
        let colour = running.live.lock().unwrap().shown[&to].components.iter().find(|c| c.property("RECURRENCE-ID").is_none()).and_then(|c| c.text("X-GLANCE-COLOR"));
        assert_eq!(colour.as_deref(), Some("11"));
        assert!(running.live.lock().unwrap().shown[&to].components.iter().any(|c| c.property("X-GLANCE-INVITED").is_some()));
        assert_eq!(running.live.lock().unwrap().kept.outbox.iter().map(|op| op.to.is_some()).collect::<Vec<_>>(), [false, true]);
        // Back where it was, before it was sent: the move undone, the colour's change still to go.
        assert!(move_within(&to, "s1", &from));
        assert_eq!(running.live.lock().unwrap().kept.outbox.iter().map(|op| op.to.is_some()).collect::<Vec<_>>(), [false]);
        assert!(uids(&from).iter().filter(|uid| *uid == "s1").count() == 2 && uids(&to).is_empty());
        // Sent: kept as the other calendar's, its time with it.
        let mut live = running.live.lock().unwrap();
        moved_kept(&mut live.kept, "primary", "work", "s1", None);
        let ids = |n: usize| live.kept.calendars[n].events.keys().cloned().collect::<Vec<_>>();
        assert_eq!((ids(0), ids(1)), (vec!["o1".to_string()], vec!["s1".to_string(), "s1_20261214T020000Z".to_string()]));
        drop(live);
        let_go(&running, &from);
        store::unpublish(&to);
    }

    /// The first change made to one time of a series alone sends what was changed of that time alone (where all its
    /// fields were sent, a place changed meanwhile on a phone was put back). Undone, or a time taken out of the series
    /// and put back, nothing is sent.
    #[test]
    fn one_time_of_a_series_changed_alone_sends_what_was_changed() {
        let _one = crate::pretending();
        let series = serde_json::json!({ "id": "s1", "summary": "组会", "location": "A101", "start": { "dateTime": "2026-12-07T10:00:00+08:00", "timeZone": "Asia/Shanghai" }, "end": { "dateTime": "2026-12-07T11:00:00+08:00", "timeZone": "Asia/Shanghai" }, "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=4"], "organizer": { "self": true } });
        let (running, key) = running_google(vec![series]);
        let renamed = |calendar: &mut Component| {
            let mut time = calendar.components[0].clone();
            time.properties.retain(|p| !matches!(p.name.as_str(), "RRULE" | "DTSTART" | "DTEND"));
            time.properties.push(values::written("RECURRENCE-ID", &values::Moment::Zoned(values::wall(Day::of(2026, 12, 14).unwrap(), 10 * 3600), "Asia/Shanghai".into())));
            time.properties.push(values::written("DTSTART", &values::Moment::Zoned(values::wall(Day::of(2026, 12, 14).unwrap(), 10 * 3600), "Asia/Shanghai".into())));
            time.properties.push(values::written("DTEND", &values::Moment::Zoned(values::wall(Day::of(2026, 12, 14).unwrap(), 11 * 3600), "Asia/Shanghai".into())));
            crate::calendar::local::set(&mut time, "SUMMARY", Some(ics::Property { name: "SUMMARY".into(), parameters: Vec::new(), value: "组会（改）".into() }));
            calendar.components.push(time);
        };
        assert!(change(&key, renamed));
        let outbox = running.live.lock().unwrap().kept.outbox.clone();
        assert_eq!(outbox.len(), 1);
        assert!(outbox[0].series_time);
        assert_eq!(google::patch(outbox[0].before().as_ref(), &outbox[0].after().unwrap()), serde_json::json!({ "summary": "组会（改）" }));
        // Undone (the time's own event taken away again): nothing to send.
        assert!(change(&key, |calendar| calendar.components.truncate(1)));
        assert!(running.live.lock().unwrap().kept.outbox.is_empty());
        // A time taken out (an EXDATE on the series) and put back in time: nothing to send.
        let mut series = Vec::new();
        assert!(change(&key, |calendar| {
            series = calendar.components.clone();
            calendar.components[0].properties.push(values::written("EXDATE", &values::Moment::Zoned(values::wall(Day::of(2026, 12, 14).unwrap(), 10 * 3600), "Asia/Shanghai".into())));
        }));
        assert_eq!(running.live.lock().unwrap().kept.outbox.len(), 1);
        assert!(change(&key, |calendar| calendar.components = series.clone()));
        assert!(running.live.lock().unwrap().kept.outbox.is_empty());
        let_go(&running, &key);
    }

    /// What was sent kept as the provider has it: a time of a Google series taken away goes by its own id, its series
    /// kept. An event Outlook made goes by the id Outlook gave it, and so do the changes waiting to it.
    #[test]
    fn what_was_sent_is_kept_by_the_provider_s_ids() {
        let series = serde_json::json!({ "id": "s1", "summary": "a", "start": { "date": "2026-12-07" }, "recurrence": ["RRULE:FREQ=DAILY"] });
        let moved = serde_json::json!({ "id": "s1_20261208", "recurringEventId": "s1", "originalStartTime": { "date": "2026-12-08" }, "summary": "b", "start": { "date": "2026-12-09" } });
        let mut calendar = KeptCalendar { id: "primary".into(), events: [("s1".to_string(), series), ("s1_20261208".to_string(), moved.clone())].into(), ..KeptCalendar::default() };
        let exception = google::vevent(&moved).unwrap();
        let op = Op { calendar: "primary".into(), uid: "s1".into(), before: Some(ics::written(std::slice::from_ref(&exception))), after: None, at: 0, series_time: false, to: None, ties: Vec::new(), waits: None };
        took(&mut calendar, Provider::Google, &op, Some(&exception), false, None);
        assert_eq!(calendar.events.keys().collect::<Vec<_>>(), ["s1"]);

        let made = calendar_of("BEGIN:VEVENT\r\nUID:glance-1\r\nDTSTART:20261207T020000Z\r\nSUMMARY:x\r\nEND:VEVENT\r\n").components.remove(0);
        let mut changed = made.clone();
        crate::calendar::local::set(&mut changed, "SUMMARY", Some(ics::Property { name: "SUMMARY".into(), parameters: Vec::new(), value: "y".into() }));
        let text = |event: &Component| Some(ics::written(std::slice::from_ref(event)));
        let create = Op { calendar: "primary".into(), uid: "glance-1".into(), before: None, after: text(&made), at: 0, series_time: false, to: None, ties: Vec::new(), waits: None };
        let then = Op { calendar: "primary".into(), uid: "glance-1".into(), before: text(&made), after: text(&changed), at: 0, series_time: false, to: None, ties: Vec::new(), waits: None };
        let mut kept = Kept { outbox: vec![create.clone(), then], colours: [("glance-1".to_string(), 3)].into(), ..Kept::default() };
        renamed(&mut kept, &create, "AAMk-1");
        assert_eq!(kept.outbox[0], create);
        assert_eq!(kept.outbox[1].uid, "AAMk-1");
        assert!(kept.outbox[1].before().unwrap().text("UID").as_deref() == Some("AAMk-1") && kept.outbox[1].after().unwrap().text("UID").as_deref() == Some("AAMk-1"));
        assert_eq!(kept.colours.keys().collect::<Vec<_>>(), ["AAMk-1"]);
    }

    fn calendar_of(events: &str) -> Component {
        calendar(events)
    }

    /// A token the provider refused (its grant taken back, for one) is had anew at once, the round made again, nothing
    /// said of it. A new one refused as well is said as the provider's answer, never as the server unreached.
    #[test]
    fn a_token_refused_is_had_anew_at_once_not_said_as_unreached() {
        // A token refused the first time: the round made again at once, nothing said.
        assert_eq!(settle(Err(Failure::Token), 0, false), Settled::Anew);
        // A new one refused as well: a failure, said as the provider's answer, not as the server unreached.
        assert_eq!(settle(Err(Failure::Token), 0, true), Settled::Failed(Why::Answer(401), RETRY));
        assert_eq!(settle(Err(Failure::Unreached), 0, true), Settled::Failed(Why::Unreached, RETRY));
        assert_eq!(settle(Err(Failure::Limited(Some(300))), 2, false), Settled::Failed(Why::Unreached, Duration::from_secs(300)));
        assert_eq!(settle(Ok(None), 3, true), Settled::Read(EVERY));
        assert_eq!(settle(Ok(Some(Duration::from_secs(4))), 0, false), Settled::Read(Duration::from_secs(4)));
    }

    /// A change is sent once it can no longer be undone, at once where the clock was set back. After rounds failed,
    /// the next waits longer each time, at most 15 minutes, never less than the server asked.
    #[test]
    fn changes_and_rounds_wait_as_long_as_they_should() {
        assert!(!due(100, 100) && !due(100, 105) && due(100, 106) && due(100, 40));
        assert_eq!(backoff(1, None), RETRY);
        assert_eq!(backoff(2, None), 2 * RETRY);
        assert_eq!(backoff(9, None), Duration::from_secs(15 * 60));
        assert_eq!(backoff(1, Some(300)), Duration::from_secs(300));
    }

    /// What is kept of an account disconnected as Glance quit is let go of as Glance starts, and nothing else of the folder: not
    /// one the settings no longer have, nor one disconnected that they have still.
    #[test]
    fn what_is_kept_of_accounts_gone_is_let_go_of() {
        let _one = crate::pretending();
        let dir = folder();
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["acc-keep.json", "acc-keep.token", "acc-lost.json", "acc-lost.token", "acc-gone.json", "acc-gone.token", "timetable.ics"] {
            std::fs::write(dir.join(name), b"{}").unwrap();
        }
        mark_gone("acc-keep");
        mark_gone("acc-gone");
        for (key, unmade) in disconnected(&[CalendarAccount { key: "acc-keep".into(), provider: Provider::Google, email: String::new(), who: String::new(), open: None }]) {
            tell_all(key, unmade);
        }
        let left = |name: &str| dir.join(name).exists();
        assert!(left("acc-keep.json") && left("acc-keep.token") && !left("acc-keep.gone") && left("timetable.ics"));
        assert!(left("acc-lost.json") && left("acc-lost.token"));
        assert!(!left("acc-gone.json") && !left("acc-gone.token") && !left("acc-gone.gone"));
        for name in ["acc-keep.json", "acc-keep.token", "acc-lost.json", "acc-lost.token", "timetable.ics"] {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }

    /// The settings broken, Glance begins anew without the accounts, and again without them the next time: each one's files stay
    /// whole, and signed in to again it goes on with its changes not sent yet.
    #[test]
    fn an_account_the_settings_lost_is_whole_as_it_is_signed_in_to_again() {
        let _one = crate::pretending();
        let who = oauth::Who { id: "google:lost-1077".into(), email: "someone@example.com".into() };
        let signed_in = || Tokens { access: "made-up".into(), expires: Instant::now(), refresh: Some("made-up-refresh".into()), who: Some(who.clone()) };
        let Ok(Connected::New(account)) = connect(Provider::Google, signed_in(), &[]) else { panic!("signed in to") };
        let key = account.key.clone();
        let mut live = Live::begun(account);
        let sent_later = Op { calendar: "home".into(), uid: "made-up".into(), before: None, after: Some("made up".into()), at: 7, series_time: false, to: None, ties: Vec::new(), waits: None };
        live.kept.outbox.push(sent_later.clone());
        live.keep();
        let files = || ["json", "token"].map(|kind| std::fs::read(folder().join(file(&key, kind))).unwrap());
        let whole = files();

        let dir = crate::test_path("settings-broken-accounts");
        crate::elevation::ensure_folder(&dir).unwrap();
        crate::elevation::write_in_place(&dir, "settings.json", b"{ broken").unwrap();
        for _ in 0..2 {
            let settings = crate::settings::Settings::load(&dir).unwrap();
            assert!(settings.calendar_accounts.is_empty());
            for (key, unmade) in disconnected(&settings.calendar_accounts) {
                tell_all(key, unmade);
            }
            settings.save(&dir).unwrap();
        }
        assert!(files() == whole);

        let Ok(Connected::New(again)) = connect(Provider::Google, signed_in(), &[]) else { panic!("signed in to again") };
        assert_eq!(again.key, key);
        assert_eq!(Live::begun(again).kept.outbox, [sent_later]);
        // Disconnected, it is gone for good: signed in to after, it is another.
        mark_gone(&key);
        let Ok(Connected::New(another)) = connect(Provider::Google, signed_in(), &[]) else { panic!("signed in to anew") };
        assert_ne!(another.key, key);
        [key, another.key].iter().for_each(|key| forget(key));
        std::fs::remove_dir_all(&dir).unwrap();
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

    /// What is kept of an account that cannot be read as Glance starts (another program holds it) is not taken for nothing: the
    /// changes not sent yet are read once it can be, and nothing is written over them, nor is an account that was
    /// disconnected let go of with moves nobody was told of.
    #[test]
    fn what_cannot_be_read_is_not_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        let key = format!("acc-held-{}", std::process::id());
        let account = CalendarAccount { key: key.clone(), provider: Provider::Google, email: String::new(), who: String::new(), open: None };
        let mut waits = Kept::default();
        waits.colours.insert("made-up".into(), 3);
        keep(&key, &waits);
        let path = folder().join(file(&key, "json"));
        let held = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
        let mut live = Live::begun(account);
        assert!(live.unread);
        mark_gone(&key);
        assert!(disconnected(&[]).iter().all(|(of, _)| *of != key));
        drop(held);
        live.keep();
        assert_eq!(kept_of(&key).unwrap().colours, waits.colours);
        live.read().unwrap();
        assert_eq!(live.kept.colours, waits.colours);
        assert!(disconnected(&[]).iter().any(|(of, _)| *of == key));
        forget(&key);
    }

    /// A series of Outlook's is changed as any other: one time of it by its own id, with what was changed of it alone,
    /// those from one on as a series made anew, all of them as the series, those changed on their own sent again where
    /// Outlook makes its times anew. Put back in time, nothing is sent.
    #[test]
    fn a_series_of_outlook_s_is_changed_in_each_scope() {
        // (Its `n`th Monday from the 7th, at ten of Shanghai's clock.)
        fn make_at(key: &str, n: i64, scope: crate::calendar::edit::Scope, change: crate::calendar::edit::Change) {
            let start = values::wall(Day::of(2026, 12, 7).unwrap().plus(7 * n), 2 * 3600);
            store::change(key, "S", events::Slot::Instant(start), events::When::Timed { start, end: start + 3600 }, scope, change).expect("changed");
        }
        use crate::calendar::edit::{Change, Field, Scope};
        use crate::calendar::repeat::{Repeat, Unit};
        let _one = crate::pretending();
        let first = Day::of(2026, 12, 7).unwrap();
        let at = |d: Day| serde_json::json!({ "dateTime": format!("{}T02:00:00", super::super::remote::day_text(d)), "timeZone": "UTC" });
        let end = |d: Day| serde_json::json!({ "dateTime": format!("{}T03:00:00", super::super::remote::day_text(d)), "timeZone": "UTC" });
        let master = serde_json::json!({ "id": "S", "type": "seriesMaster", "subject": "组会", "isAllDay": false, "originalStartTimeZone": "China Standard Time", "start": at(first), "end": end(first), "isOrganizer": true,
            "recurrence": { "pattern": { "type": "weekly", "interval": 1, "daysOfWeek": ["monday"], "firstDayOfWeek": "monday" }, "range": { "type": "noEnd", "startDate": "2026-12-07", "recurrenceTimeZone": "China Standard Time" } } });
        let mut events = vec![master];
        for n in 0..60 {
            let d = first.plus(7 * n);
            events.push(serde_json::json!({ "id": format!("T{n}"), "type": "occurrence", "seriesMasterId": "S", "start": at(d), "end": end(d) }));
        }
        let own = &mut events[4];
        (own["type"], own["subject"], own["isAllDay"], own["isOrganizer"], own["originalStart"]) = ("exception".into(), "复盘".into(), false.into(), true.into(), "2026-12-28T02:00:00Z".into());
        let kept = Kept { calendars: vec![KeptCalendar { id: "primary".into(), writable: true, from: first.plus(-30).number(), to: Some(first.plus(370).number()), events: events.into_iter().map(|e| (e["id"].as_str().unwrap().to_string(), e)).collect(), ..KeptCalendar::default() }], ..Kept::default() };
        let account = CalendarAccount { key: format!("acc-o{}", super::super::remote::new_id(6)), provider: Provider::Microsoft, email: String::new(), who: String::new(), open: None };
        let key = calendar_key(&account.key, "primary");
        let running = Arc::new(Account { live: Mutex::new(Live { standing: Standing::Ready, nudged: false, ..Live::new(account, kept) }), wake: Condvar::new() });
        publish(&mut running.live.lock().unwrap());
        ACCOUNTS.lock().unwrap().push(running.clone());
        let outbox = || running.live.lock().unwrap().kept.outbox.clone();
        let uids = || -> Vec<String> { running.live.lock().unwrap().shown[&key].components.iter().filter_map(|c| c.text("UID")).collect() };
        let time = |n: i64| {
            let start = values::wall(first.plus(7 * n), 2 * 3600);
            (events::Slot::Instant(start), events::When::Timed { start, end: start + 3600 })
        };
        let make = |n: i64, scope, field| store::change(&key, "S", time(n).0, time(n).1, scope, Change::Set(field)).expect("changed");
        assert_eq!(uids(), ["S", "S"], "the series and the one changed");
        // One time of it: its own.
        let before = make(1, Scope::One, Field::Title("读书会".into()));
        assert_eq!(outbox().len(), 1);
        assert_eq!(outlook::patch(outbox()[0].before().as_ref(), &outbox()[0].after().unwrap()), serde_json::json!({ "subject": "读书会" }));
        store::undo(before);
        assert!(outbox().is_empty());
        // A colour of its own is Glance's: nothing of it for Outlook, and kept for that time alone.
        make(1, Scope::One, Field::Colour(Some(11)));
        assert!(outlook::patch(outbox()[0].before().as_ref(), &outbox()[0].after().unwrap()).as_object().unwrap().is_empty());
        assert_eq!(running.live.lock().unwrap().kept.colours.keys().cloned().collect::<Vec<_>>(), ["S@20261214T020000Z"]);
        running.live.lock().unwrap().kept.outbox.clear();
        // From the third on every other week: the series ended before it, one made anew from it with the time changed on
        // its own that it still comes at no more.
        let two = Repeat { every: 2, ..Repeat::every(Unit::Week, first.plus(14), true) };
        let before = make(2, Scope::Later, Field::Repeat(Some(two)));
        assert_eq!((before.lost, before.fresh.is_some()), (1, true));
        let sent = outbox();
        let old = sent.iter().find(|op| op.uid == "S" && op.before().is_some_and(|event| event.property("RRULE").is_some())).unwrap();
        let ended = outlook::patch(old.before().as_ref(), &old.after().unwrap());
        assert_eq!((old.uid.as_str(), &ended["recurrence"]["range"]["endDate"]), ("S", &serde_json::json!("2026-12-20")));
        let made = sent.iter().find(|op| Some(&op.uid) == before.fresh.as_ref()).unwrap();
        assert!(made.before.is_none() && sent[0] == *made, "made before the other is ended");
        // The one made anew refused: the other is not to be ended. Sent, and the other refused: taken away again.
        let mut kept = Kept { outbox: sent[1..].to_vec(), ..Kept::default() };
        let_go_together(&mut kept, &sent[0]);
        assert!(kept.outbox.is_empty());
        let mut kept = Kept { outbox: sent.clone(), ..Kept::default() };
        renamed(&mut kept, made, "NEW");
        kept.outbox.remove(0);
        let old = kept.outbox.iter().position(|op| op.uid == "S" && !op.series_time).unwrap();
        let old = kept.outbox.remove(old);
        let_go_together(&mut kept, &old);
        assert_eq!(kept.outbox.iter().map(|op| (op.uid.as_str(), op.after.is_none())).collect::<Vec<_>>(), [("NEW", true)]);
        assert_eq!(outlook::patch(None, &made.after().unwrap())["recurrence"]["pattern"]["interval"], serde_json::json!(2));
        store::undo(before);
        assert!(outbox().iter().all(|op| op.uid == "S" && op.before != op.after || op.series_time), "{:?}", outbox());
        running.live.lock().unwrap().kept.outbox.clear();
        publish(&mut running.live.lock().unwrap());
        // All of them an hour later: the one changed on its own is sent again, by the time it is then.
        let (slot, when) = time(0);
        let events::When::Timed { start, end } = when else { unreachable!() };
        store::change(&key, "S", slot, when, Scope::All, Change::Set(Field::When(events::When::Timed { start: start + 3600, end: end + 3600 }))).unwrap();
        let sent = outbox();
        assert_eq!(sent.len(), 3, "the series, the one changed and the one coloured");
        let again = sent.iter().find(|op| op.after().is_some_and(|e| e.text("SUMMARY").as_deref() == Some("复盘"))).unwrap().after().unwrap();
        assert!(again.property("X-GLANCE-ID").is_none());
        // Sent: its times let go of till it is read again, told by its rule meanwhile.
        let mut live = running.live.lock().unwrap();
        let op = sent[0].clone();
        series_sent(&mut live.kept.calendars[0], "S", op.before().as_ref(), op.after().as_ref());
        assert_eq!(live.kept.calendars[0].events.len(), 1);
        assert!(live.kept.calendars[0].events["S"].get(outlook::OUT).is_some() && live.kept.calendars[0].cursor.is_none());
        live.kept.outbox.clear();
        publish(&mut live);
        drop(live);
        // Its title and one of its times changed, then it is made to end: the time is sent after the
        // series, by what it is of the series then. One taken out is sent alone, after it, the others left as they are.
        make_at(&key, 1, Scope::One, Change::Set(Field::Title("读书会".into())));
        make_at(&key, 3, Scope::One, Change::Delete);
        let ends = Repeat { ends: crate::calendar::repeat::Ends::Count(20), ..store::series(&key, "S", time(0).0, false).unwrap().repeat.unwrap() };
        make_at(&key, 0, Scope::All, Change::Set(Field::Repeat(Some(ends))));
        let sent = outbox();
        assert!(sent[0].before().unwrap().property("RRULE").is_some() && sent[1..].iter().all(|op| op.series_time), "{sent:?}");
        let mut calendar = running.live.lock().unwrap().kept.calendars[0].clone();
        let then = series_sent(&mut calendar, "S", sent[0].before().as_ref(), sent[0].after().as_ref());
        assert_eq!(then.len(), 1);
        assert!(then[0].after.is_none() && then[0].before().unwrap().property("RECURRENCE-ID").is_some());
        let_go(&running, &key);
    }
}
