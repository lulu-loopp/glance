//! What this PC asks of its paired PCs (see `docs/multi-pc.md`): their search, a look at one of their files, and
//! fetching a file or a folder of theirs into the inbox, for Glance to take onto the station (step 2); what their disk
//! organizer shows (step 3); what plays there and their sound, controlled (step 4).

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use super::pair::API;
use super::send::{self, Breakable};
use super::{http, Came, Event, Fetched, Receipt, Receiver, Sender, Writing};

/// How long a paired PC is given to answer a search (everything it takes: each address tried, the connection, the
/// answer), and a look (its own 5 s, and the way there and back).
pub const SEARCH_FOR: Duration = Duration::from_millis(1500);
const LOOK_FOR: Duration = Duration::from_secs(6);
/// How long a paired PC is given to answer a disk ask (its own 15 s, and the way there and back), and the most the
/// answer may be (its line to Glance under the 8 MB Glance reads).
const DISK_FOR: Duration = Duration::from_secs(16);
const MOST_DISK: usize = (8 << 20) - (2 << 10);
/// How long a folder's listing is waited for in all (another listing for this PC going there, asked again meanwhile),
/// and each wait on a file as it comes.
const LISTED_FOR: Duration = Duration::from_secs(60);
const QUIET: Duration = Duration::from_secs(30);
/// How long a listed fetch waits for Glance to say it goes (the user asked in the foot), before it is given up.
const DECIDED_FOR: Duration = Duration::from_secs(600);
/// The most an answer may be: a search's, a look's (a 2 MB picture in base64, and words), a listing's.
const MOST_FOUND: usize = 1 << 20;
const MOST_LOOK: usize = 4 << 20;
const MOST_LISTING: usize = 8 << 20;
/// The most a look's picture may be, and its words.
const MOST_PICTURE: usize = 2 << 20;
const MOST_WORDS: usize = 64 << 10;
/// The most hits a search answer is taken with.
const MOST_HITS: usize = 60;
/// Glance is told of a fetch's progress at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// What `ask` asks a paired PC: the answer's status and body; not reached at any address; broken off (by a newer
/// asking, a stop, or its time over).
pub(super) enum Asked {
    Answered(u16, Value),
    NotReached,
    Broken,
}

/// Asks the paired PC `pc` `method` `path` (under the API) with `body`, at each address it is reached at in turn, all
/// of it by `until` (its time over, it is broken off) and broken off as `breakable` is. What is asked only `once` (it
/// does something) is asked at another address only where it could not be at one: once it may have been heard, it
/// is not asked again (a song skipped twice).
pub(super) fn ask(receiver: &Receiver, pc: &str, method: &str, path: &str, body: &Value, most: usize, until: Instant, breakable: &Breakable, once: bool) -> Asked {
    let body = body.to_string();
    let (done, waiting) = mpsc::channel::<()>();
    std::thread::scope(|scope| {
        // (Its time over: broken off, whatever it waits on then.)
        scope.spawn(move || {
            if let Some(left) = until.checked_duration_since(Instant::now()) {
                if waiting.recv_timeout(left) != Err(mpsc::RecvTimeoutError::Timeout) {
                    return;
                }
            }
            breakable.break_off();
        });
        let mut asked = Asked::NotReached;
        for at in receiver.reached_at(pc) {
            match send::ask_until(&receiver.own, at, pc, method, &format!("{API}{path}"), body.as_bytes(), most, until, breakable) {
                Ok(Ok((status, answer))) => {
                    asked = Asked::Answered(status, serde_json::from_slice(&answer).unwrap_or_default());
                    break;
                }
                // (Its time over, what waits on the connection may say so a moment before it is broken off for that.)
                Ok(Err(_)) | Err(_) if breakable.broken() || Instant::now() >= until => {
                    asked = Asked::Broken;
                    break;
                }
                Ok(Err(error)) if once => {
                    crate::journal::note(format!("nearby: {at}: {error} (not asked again)"));
                    break;
                }
                Ok(Err(error)) | Err(error) => crate::journal::note(format!("nearby: {at}: {error}")),
            }
        }
        drop(done);
        asked
    })
}

/// What a refusal says (its `message`).
fn message(answer: &Value) -> &str {
    answer.get("message").and_then(Value::as_str).unwrap_or_default()
}

// ---- Search ----

/// The searches of paired PCs going: one to each PC at a time, the newest asked for it waiting till that one ends (an
/// older one is broken off as a newer is asked).
#[derive(Default)]
pub struct Searches {
    /// The newest search Glance asked for: what is found for any other is not told.
    newest: AtomicU64,
    pcs: Mutex<HashMap<String, Searching>>,
}

/// A PC searched: the search waiting to go to it, and the one going (to break it off).
#[derive(Default)]
struct Searching {
    waiting: Option<Wanted>,
    going: Option<Arc<Breakable>>,
}

struct Wanted {
    job: u64,
    body: Value,
    until: Instant,
}

impl Searches {
    /// Search `job` (`body` as `/search` takes it) asked of the paired PCs `pcs`, each given `SEARCH_FOR` from now:
    /// every older search broken off, Glance told what each PC found (`Event::Found`) or why it did not answer
    /// (`Event::Unsearched`).
    pub fn search(self: &Arc<Self>, receiver: &Arc<Receiver>, job: u64, pcs: &[String], body: Value) {
        self.newest.store(job, Ordering::SeqCst);
        let until = Instant::now() + SEARCH_FOR;
        let mut all = self.pcs.lock().unwrap();
        for searching in all.values_mut() {
            searching.waiting = None;
            if let Some(going) = &searching.going {
                going.break_off();
            }
        }
        for pc in pcs {
            let pc = pc.to_uppercase();
            let searching = all.entry(pc.clone()).or_default();
            searching.waiting = Some(Wanted { job, body: body.clone(), until });
            if searching.going.is_none() {
                searching.going = Some(Arc::new(Breakable::default()));
                let (searches, receiver) = (self.clone(), receiver.clone());
                std::thread::spawn(move || searches.work(&receiver, &pc));
            }
        }
    }

    /// The searches of `pc`, one after another, till none waits.
    fn work(&self, receiver: &Receiver, pc: &str) {
        loop {
            let (wanted, breakable) = {
                let mut all = self.pcs.lock().unwrap();
                let searching = all.get_mut(pc).expect("a PC searched is kept while it is");
                match searching.waiting.take() {
                    Some(wanted) => {
                        let breakable = Arc::new(Breakable::default());
                        searching.going = Some(breakable.clone());
                        (wanted, breakable)
                    }
                    None => {
                        all.remove(pc);
                        return;
                    }
                }
            };
            let asked = ask(receiver, pc, "POST", "/search", &wanted.body, MOST_FOUND, wanted.until, &breakable, false);
            if self.newest.load(Ordering::SeqCst) != wanted.job {
                continue;
            }
            let told = &receiver.told;
            let unsearched = |why: &str| {
                crate::journal::note(format!("nearby: {} not searched ({why})", &pc[..pc.len().min(8)]));
                told.tell(Event::Unsearched { job: wanted.job, pc: pc.to_string(), why: why.to_string() })
            };
            match asked {
                Asked::Answered(200, answer) => {
                    let mut hits: Vec<Value> = answer.get("hits").and_then(Value::as_array).cloned().unwrap_or_default();
                    hits.truncate(MOST_HITS);
                    let count = |name: &str| answer.get(name).and_then(Value::as_u64).unwrap_or_default();
                    told.tell(Event::Found { job: wanted.job, pc: pc.to_string(), hits, total: count("total"), folders: count("folders") });
                }
                Asked::Answered(403, answer) if message(&answer) == "elevated" => unsearched("elevated"),
                Asked::Answered(403, _) => unsearched("refused"),
                Asked::Answered(503, answer) if message(&answer) == "not running" => unsearched("not_running"),
                Asked::Answered(503, answer) if message(&answer) == "index off" => unsearched("index_off"),
                Asked::Answered(503, _) | Asked::Broken => unsearched("late"),
                Asked::Answered(..) => unsearched("refused"),
                Asked::NotReached => unsearched("not_reached"),
            }
        }
    }
}

// ---- Disk and sound ----

/// How long a paired PC is given to answer a sound ask or set (its own 3 s, and the way there and back), and the most
/// the answer may be (its programs' pictures in base64 among it).
const SOUND_FOR: Duration = Duration::from_secs(4);
const MOST_SOUND: usize = 2 << 20;
/// How long a paired PC is given to answer a history ask (its own 5 s, and the way there and back), and the most the
/// answer may be (a chart's columns of each reading, deflated: a few hundred KB at most).
const HISTORY_FOR: Duration = Duration::from_secs(6);
const MOST_HISTORY: usize = 4 << 20;
/// How long the phone's page of a paired PC is waited for (OpenRGB may take a while to set every device, night to put
/// out the screens and the lights).
const PAGE_FOR: Duration = Duration::from_secs(10);

/// What is asked of a paired PC where only the newest ask is waited for: what its disk organizer shows (`/disk`, told
/// as `Event::DiskRead`, `DiskUnread`), what its history shows (`/history`, told as `Event::HistoryRead`,
/// `HistoryUnread`), its sound's outputs and programs (`/sound`, told as `Event::SoundRead`, `SoundUnread`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Newest {
    Disk,
    History,
    Sound,
}

impl Newest {
    /// Where it is asked, the most its answer may be, how long it is given.
    fn asked(self) -> (&'static str, usize, Duration) {
        match self {
            Newest::Disk => ("/disk", MOST_DISK, DISK_FOR),
            Newest::History => ("/history", MOST_HISTORY, HISTORY_FOR),
            Newest::Sound => ("/sound", MOST_SOUND, SOUND_FOR),
        }
    }

    /// Glance told `job` of `pc` answered so.
    fn read(self, job: u64, pc: String, answer: Value) -> Event {
        match self {
            Newest::Disk => Event::DiskRead { job, pc, answer },
            Newest::History => Event::HistoryRead { job, pc, answer },
            Newest::Sound => Event::SoundRead { job, pc, answer },
        }
    }

    /// Glance told `job` of `pc` not answered, and why.
    fn unread(self, job: u64, pc: String, why: String) -> Event {
        match self {
            Newest::Disk => Event::DiskUnread { job, pc, why },
            Newest::History => Event::HistoryUnread { job, pc, why },
            Newest::Sound => Event::SoundUnread { job, pc, why },
        }
    }
}

/// The asks of paired PCs going where only the newest is waited for (see `Newest`): one of each kind to each PC at a
/// time (by its fingerprint). A newer ask of it breaks off the one going (Glance waits for the newest alone) and goes
/// as that ends, an older one waiting let go of.
#[derive(Default)]
pub struct Asks(Mutex<HashMap<(String, Newest), Going>>);

/// A PC's asks of a kind: the one going, and the newest waiting.
struct Going {
    breakable: Arc<Breakable>,
    waiting: Option<(u64, Value)>,
}

impl Asks {
    /// Ask `job` of `kind` (`ask` as its path takes it) of the paired PC `pc`: Glance told what it answered or why it
    /// did not (see `Newest`), unless a newer ask of it came meanwhile.
    pub fn ask(self: &Arc<Self>, receiver: &Arc<Receiver>, kind: Newest, job: u64, pc: String, ask: Value) {
        let pc = pc.to_uppercase();
        let mut all = self.0.lock().unwrap();
        match all.get_mut(&(pc.clone(), kind)) {
            Some(going) => {
                going.waiting = Some((job, ask));
                going.breakable.break_off();
            }
            None => {
                all.insert((pc.clone(), kind), Going { breakable: Arc::new(Breakable::default()), waiting: Some((job, ask)) });
                let (asks, receiver) = (self.clone(), receiver.clone());
                std::thread::spawn(move || asks.work(&receiver, kind, &pc));
            }
        }
    }

    /// The asks of `kind` of `pc`, one after another, till none waits.
    fn work(&self, receiver: &Receiver, kind: Newest, pc: &str) {
        let (path, most, within) = kind.asked();
        loop {
            let (job, body, breakable) = {
                let mut all = self.0.lock().unwrap();
                let going = all.get_mut(&(pc.to_string(), kind)).expect("kept while its asks go");
                match going.waiting.take() {
                    Some((job, body)) => {
                        going.breakable = Arc::new(Breakable::default());
                        (job, body, going.breakable.clone())
                    }
                    None => {
                        all.remove(&(pc.to_string(), kind));
                        return;
                    }
                }
            };
            let asked = ask(receiver, pc, "POST", path, &body, most, Instant::now() + within, &breakable, false);
            // (Broken off by a newer ask: what it answers is no longer waited for. Broken off by its time alone, none
            // newer waiting: told late, below.)
            let newer = self.0.lock().unwrap().get(&(pc.to_string(), kind)).is_some_and(|going| going.waiting.is_some());
            if breakable.broken() && newer {
                continue;
            }
            let unread = |why: &str| {
                crate::journal::note(format!("nearby: {} {path} not read ({why})", &pc[..pc.len().min(8)]));
                receiver.told.tell(kind.unread(job, pc.to_string(), why.to_string()))
            };
            match asked {
                Asked::Answered(200, answer) if answer.is_object() => receiver.told.tell(kind.read(job, pc.to_string(), answer)),
                Asked::Answered(403, answer) if message(&answer) == "elevated" => unread("elevated"),
                Asked::Answered(413, _) => unread("too_large"),
                Asked::Answered(503, answer) if message(&answer) == "not running" => unread("not_running"),
                Asked::Answered(503, answer) if message(&answer) == "index off" => unread("index_off"),
                // (A route its helper does not know: a Glance older than what was asked.)
                Asked::Answered(404, _) if kind == Newest::History => unread("old"),
                // (What it did not understand of a history ask is no refusal of this PC: not read.)
                Asked::Answered(400, _) if kind == Newest::History => unread("unreadable"),
                Asked::Answered(503, _) | Asked::Broken => unread("late"),
                Asked::Answered(..) => unread("refused"),
                Asked::NotReached => unread("not_reached"),
            }
        }
    }
}

// ---- Control ----

/// How long a control of a paired PC is given (reached, done, and what plays read again there).
const CONTROL_FOR: Duration = Duration::from_secs(3);
/// The most a control's answer may be, and the most controls of a PC that may wait.
const MOST_CONTROL: usize = 64 << 10;
const MOST_CONTROLS_WAITING: usize = 8;

/// What a control of a paired PC does: what plays there and its volume (`/control`, told as `Event::Controlled`), or
/// its sound's output and programs (`/sound/set`, told as `Event::SoundRead`, `SoundUnread`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Acting {
    Play,
    Sound,
    Page,
}

impl Acting {
    /// Glance told `job` of `pc` not done.
    fn not_done(self, job: u64, pc: String) -> Event {
        match self {
            Acting::Play => Event::Controlled { job, pc, playing: None, taken: false },
            Acting::Sound => Event::SoundUnread { job, pc, why: "refused".into() },
            Acting::Page => Event::Paged { job, pc, answer: None, why: None },
        }
    }
}

/// The controls of paired PCs going: one to each PC at a time (by its fingerprint), the rest waiting in turn. The last
/// waiting replaced by a newer of the same kind where that is a place to be (the volume, the track, a program's level:
/// a slider dragged; the output played on), so that nothing is done in another order than it was asked.
#[derive(Default)]
pub struct Controls(Mutex<HashMap<String, VecDeque<(u64, Acting, Value)>>>);

/// The kind of control `act` is, where a newer replaces it: `volume`, `seek`; a program's level (by its key), the
/// output.
fn replaced_by_newer(acting: Acting, act: &Value) -> Option<String> {
    let name = act.as_object().and_then(|act| act.keys().next()).map(String::as_str)?;
    match acting {
        Acting::Play => matches!(name, "volume" | "seek").then(|| name.to_string()),
        Acting::Sound if act.get("level").is_some() => act.get("app").and_then(Value::as_str).map(|app| format!("level {app}")),
        Acting::Sound => act.get("output").is_some().then(|| "output".to_string()),
        // (How the PC is, asked again: the newer ask answers it. What is done there is each done.)
        Acting::Page => (act.get("method").and_then(Value::as_str) == Some("GET")).then(|| "state".to_string()),
    }
}

impl Controls {
    /// Control `job` (`act` as `/control` takes it) of the paired PC `pc`: Glance told how it went (`Event::Controlled`),
    /// and told so at once for one replaced or turned away.
    pub fn control(self: &Arc<Self>, receiver: &Arc<Receiver>, job: u64, pc: String, act: Value) {
        self.queued(receiver, Acting::Play, job, pc, act);
    }

    /// Sound set `job` (`set` as `/sound/set` takes it) of the paired PC `pc`, in turn with its controls: Glance told
    /// how its sound is after it (`Event::SoundRead`), or that it was not done (`SoundUnread`), at once for one
    /// replaced or turned away.
    pub fn set_sound(self: &Arc<Self>, receiver: &Arc<Receiver>, job: u64, pc: String, set: Value) {
        self.queued(receiver, Acting::Sound, job, pc, set);
    }

    /// The phone's page of the paired PC `pc` asked (`ask` as `/page` takes it) as `job`, in turn with its controls:
    /// Glance told what it answered (`Event::Paged`), at once for one replaced or turned away.
    pub fn page(self: &Arc<Self>, receiver: &Arc<Receiver>, job: u64, pc: String, ask: Value) {
        self.queued(receiver, Acting::Page, job, pc, ask);
    }

    fn queued(self: &Arc<Self>, receiver: &Arc<Receiver>, acting: Acting, job: u64, pc: String, act: Value) {
        let pc = pc.to_uppercase();
        let not_done = |acting: Acting, job: u64| receiver.told.tell(acting.not_done(job, pc.clone()));
        let mut all = self.0.lock().unwrap();
        let start = !all.contains_key(&pc);
        let waiting = all.entry(pc.clone()).or_default();
        let kind = replaced_by_newer(acting, &act);
        if let Some(last) = waiting.back_mut().filter(|(_, last_acting, last)| kind.is_some() && *last_acting == acting && replaced_by_newer(*last_acting, last) == kind) {
            let (older, _, _) = std::mem::replace(last, (job, acting, act));
            not_done(acting, older);
            return;
        }
        if waiting.len() >= MOST_CONTROLS_WAITING {
            not_done(acting, job);
            return;
        }
        waiting.push_back((job, acting, act));
        if start {
            let (controls, receiver) = (self.clone(), receiver.clone());
            std::thread::spawn(move || controls.work(&receiver, &pc));
        }
    }

    /// None of the controls waiting done (Glance gone: it no longer waits for them), each told so.
    pub fn drop_waiting(&self, told: &dyn super::Told) {
        for (pc, waiting) in self.0.lock().unwrap().iter_mut() {
            for (job, acting, _) in waiting.drain(..) {
                told.tell(acting.not_done(job, pc.clone()));
            }
        }
    }

    /// The controls of `pc`, one after another, till none waits.
    fn work(&self, receiver: &Receiver, pc: &str) {
        loop {
            let (job, acting, act) = {
                let mut all = self.0.lock().unwrap();
                let waiting = all.get_mut(pc).expect("kept while its controls go");
                match waiting.pop_front() {
                    Some(next) => next,
                    None => {
                        all.remove(pc);
                        return;
                    }
                }
            };
            if acting == Acting::Sound {
                let asked = ask(receiver, pc, "POST", "/sound/set", &act, MOST_SOUND, Instant::now() + SOUND_FOR, &Breakable::default(), true);
                receiver.told.tell(match asked {
                    Asked::Answered(200, answer) if answer.is_object() => Event::SoundRead { job, pc: pc.to_string(), answer },
                    _ => {
                        crate::journal::note(format!("nearby: {} sound not set", &pc[..pc.len().min(8)]));
                        acting.not_done(job, pc.to_string())
                    }
                });
                continue;
            }
            if acting == Acting::Page {
                let asked = ask(receiver, pc, "POST", "/page", &act, MOST_CONTROL, Instant::now() + PAGE_FOR, &Breakable::default(), true);
                let why = match asked {
                    Asked::Answered(200, answer) if answer.is_object() => {
                        receiver.told.tell(Event::Paged { job, pc: pc.to_string(), answer: Some(answer), why: None });
                        continue;
                    }
                    // (A Glance from before PCs asked for the page: it has no such thing.)
                    Asked::Answered(404, _) => "outdated",
                    Asked::Answered(401 | 403, _) => "refused",
                    _ => "unreached",
                };
                crate::journal::note(format!("nearby: {} page not answered ({why})", &pc[..pc.len().min(8)]));
                receiver.told.tell(Event::Paged { job, pc: pc.to_string(), answer: None, why: Some(why) });
                continue;
            }
            let asked = ask(receiver, pc, "POST", "/control", &act, MOST_CONTROL, Instant::now() + CONTROL_FOR, &Breakable::default(), true);
            let came = super::pcs::now_ms();
            let (playing, taken) = match asked {
                Asked::Answered(200, answer) => (answer.get("playing").and_then(|playing| super::pcs::checked_playing(playing, came)), answer.get("taken").and_then(Value::as_bool).unwrap_or(false)),
                _ => (None, false),
            };
            if playing.is_none() {
                crate::journal::note(format!("nearby: {} not controlled", &pc[..pc.len().min(8)]));
            }
            receiver.told.tell(Event::Controlled { job, pc: pc.to_string(), playing, taken });
        }
    }
}

// ---- Look ----

/// The look asked last: a newer one breaks it off.
#[derive(Default)]
pub struct Looks(Mutex<Option<Arc<Breakable>>>);

impl Looks {
    /// A look `job` at the file at `path` of the paired PC `pc` (`side`: the largest its picture may be): Glance told
    /// what came (`Event::Looked`), a picture that is no JPEG of at most `MOST_PICTURE`, or words beyond `MOST_WORDS`,
    /// left out.
    pub fn look(&self, receiver: &Arc<Receiver>, job: u64, pc: String, path: String, side: u64) {
        let breakable = Arc::new(Breakable::default());
        if let Some(older) = self.0.lock().unwrap().replace(breakable.clone()) {
            older.break_off();
        }
        let receiver = receiver.clone();
        std::thread::spawn(move || {
            let asked = ask(&receiver, &pc, "POST", "/look", &json!({ "path": path, "side": side }), MOST_LOOK, Instant::now() + LOOK_FOR, &breakable, false);
            if breakable.broken() {
                return;
            }
            let look = match asked {
                Asked::Answered(200, look) if look.is_object() => Some(checked_look(look)),
                _ => None,
            };
            receiver.told.tell(Event::Looked { job, pc, look });
        });
    }
}

/// A look as a paired PC answered it, what it may not hold left out: a picture that is no JPEG of at most
/// `MOST_PICTURE`, words beyond `MOST_WORDS`.
fn checked_look(mut look: Value) -> Value {
    // (In base64, a JPEG's first bytes, FF D8 FF, are "/9j/", and `MOST_PICTURE` bytes at most 4 characters for each 3.)
    let picture_ok = look.get("picture").and_then(Value::as_str).is_some_and(|picture| {
        picture.len() <= MOST_PICTURE.div_ceil(3) * 4 && picture.len() % 4 == 0 && picture.starts_with("/9j/") && picture.trim_end_matches('=').bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/')
    });
    if !picture_ok {
        look["picture"] = Value::Null;
    }
    if look.get("words").and_then(Value::as_str).is_some_and(|words| words.len() > MOST_WORDS) {
        look["words"] = Value::Null;
    }
    look
}

// ---- Fetch ----

/// Why a fetch did not come, as Glance is told (see `Event::Unfetched`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unfetched {
    NotReached,
    NotThere,
    CannotBeRead,
    InTheCloud,
    /// A file is not as long, or as old, as it was listed.
    Changed,
    NoRoom,
    /// A file beyond what the station takes (`Kept::most_file`, 4 GB at most).
    TooLarge,
    TooMany,
    /// The PC does not let this one view it (or no longer: removed, its switch turned off, its Glance elevated).
    Refused,
    Stopped,
}

/// The fetches going, by their jobs.
#[derive(Default)]
pub struct Fetches(Mutex<HashMap<u64, Arc<Fetch>>>);

/// A fetch going: what breaks it off (stopped), and whether Glance said it goes, once listed.
#[derive(Default)]
struct Fetch {
    breakable: Breakable,
    go: Mutex<Option<bool>>,
    decided: Condvar,
}

impl Fetch {
    fn decide(&self, go: bool) {
        *self.go.lock().unwrap() = Some(go);
        self.decided.notify_all();
        if !go {
            self.breakable.break_off();
        }
    }
}

impl Fetches {
    /// Fetch `job`: the file or folder at `path` of the paired PC `pc`, listed (`Event::Listed`), then, once Glance
    /// says it goes (`go`), its files written into the inbox and a receipt for them (`Event::Fetched`): all of it, or
    /// nothing (`Event::Unfetched`).
    pub fn fetch(self: &Arc<Self>, receiver: &Arc<Receiver>, job: u64, pc: String, path: String) {
        let fetch = Arc::new(Fetch::default());
        self.0.lock().unwrap().insert(job, fetch.clone());
        let (fetches, receiver) = (self.clone(), receiver.clone());
        std::thread::spawn(move || {
            let told = receiver.told.clone();
            match fetched(&receiver, &fetch, job, &pc, Path::new(&path)) {
                Ok(session) => told.tell(Event::Fetched { job, session }),
                Err(why) => {
                    crate::journal::note(format!("nearby: fetching from {pc} went wrong ({why:?})"));
                    told.tell(Event::Unfetched { job, why });
                }
            }
            fetches.0.lock().unwrap().remove(&job);
        });
    }

    /// Fetch `job`, listed, goes on (`go`), or is stopped.
    pub fn decide(&self, job: u64, go: bool) {
        if let Some(fetch) = self.0.lock().unwrap().get(&job) {
            fetch.decide(go);
        }
    }

    /// Every fetch going stopped (Glance gone: no one waits for them).
    pub fn stop_all(&self) {
        for fetch in self.0.lock().unwrap().values() {
            fetch.decide(false);
        }
    }
}

/// A file listed to be fetched: its name (from the root fetched), how large, when written.
struct ToFetch {
    name: String,
    size: u64,
    written: u64,
}

/// The listing of a fetch as the PC answered it, each name checked (its root's own, one plain name, then plain names:
/// none empty, `.`, `..`, or holding `\` or `:`), each file's size and time said, and its count and sizes (each and in
/// all) within what is taken: the files, how many were skipped there.
fn checked_listing(answer: &Value, most_file: u64) -> Result<(Vec<ToFetch>, u64), Unfetched> {
    let plain = |name: &str| !name.is_empty() && name != "." && name != ".." && !name.contains(['\\', ':']);
    let root = answer.get("root").and_then(Value::as_str).filter(|root| plain(root) && !root.contains('/')).ok_or(Unfetched::NotReached)?;
    let listed = answer.get("files").and_then(Value::as_array).ok_or(Unfetched::NotReached)?;
    if listed.len() > super::MOST_FILES {
        return Err(Unfetched::TooMany);
    }
    let mut files = Vec::with_capacity(listed.len());
    for file in listed {
        let name = file.get("name").and_then(Value::as_str).ok_or(Unfetched::NotReached)?;
        let in_root = name == root || name.strip_prefix(root).and_then(|rest| rest.strip_prefix('/')).is_some_and(|rest| rest.split('/').all(plain));
        if !in_root {
            return Err(Unfetched::NotReached);
        }
        let size = file.get("size").and_then(Value::as_u64).ok_or(Unfetched::NotReached)?;
        if size > most_file {
            return Err(Unfetched::TooLarge);
        }
        let written = file.get("written").and_then(Value::as_u64).ok_or(Unfetched::NotReached)?;
        files.push(ToFetch { name: name.to_string(), size, written });
    }
    files.iter().try_fold(0u64, |total, file| total.checked_add(file.size)).ok_or(Unfetched::NoRoom)?;
    Ok((files, answer.get("skipped").and_then(Value::as_u64).unwrap_or_default()))
}

/// Where a file listed by `name` is on the PC fetched from: in the folder the fetched `path` is in, by its name's parts.
fn listed_path(path: &Path, name: &str) -> PathBuf {
    let mut at = path.parent().map(Path::to_path_buf).unwrap_or_default();
    at.extend(name.split('/'));
    at
}

/// Why a refusal of `pc` stops a fetch.
fn refused_for(status: u16, answer: &Value) -> Unfetched {
    match (status, message(answer)) {
        (404, _) => Unfetched::NotThere,
        (403, "in the cloud") => Unfetched::InTheCloud,
        (403, "cannot be read") => Unfetched::CannotBeRead,
        (413, _) => Unfetched::TooMany,
        (400, _) => Unfetched::CannotBeRead,
        _ => Unfetched::Refused,
    }
}

/// Fetch `job` of `pc` (`path` there), as `Fetches::fetch` does it: the session of its receipt, or why not (nothing of
/// it kept).
fn fetched(receiver: &Receiver, fetch: &Fetch, job: u64, pc: &str, path: &Path) -> Result<String, Unfetched> {
    let told = &receiver.told;
    let _used = receiver.across.used_for(pc);
    // The listing (another listing of this PC's going there: asked again a moment after, as long as it is waited for).
    let until = Instant::now() + LISTED_FOR;
    let listing = loop {
        match ask(receiver, pc, "POST", "/fetch/list", &json!({ "path": path }), MOST_LISTING, until, &fetch.breakable, false) {
            Asked::Answered(200, listing) => break listing,
            Asked::Answered(409, _) if Instant::now() + Duration::from_millis(500) < until => std::thread::sleep(Duration::from_millis(500)),
            Asked::Answered(status, answer) => return Err(refused_for(status, &answer)),
            Asked::Broken if fetch.go.lock().unwrap().is_some() => return Err(Unfetched::Stopped),
            Asked::Broken | Asked::NotReached => return Err(Unfetched::NotReached),
        }
    };
    let (most_file, _) = receiver.limits();
    let (files, skipped) = checked_listing(&listing, most_file)?;
    let total: u64 = files.iter().map(|file| file.size).sum();
    told.tell(Event::Listed { job, total, files: files.len() as u64, skipped });
    // Glance says whether it goes (at once, or as the user answers).
    {
        let go = fetch.go.lock().unwrap();
        let (go, _) = fetch.decided.wait_timeout_while(go, DECIDED_FOR, |go| go.is_none()).unwrap();
        if *go != Some(true) {
            return Err(Unfetched::Stopped);
        }
    }
    let (_, most_sending) = receiver.limits();
    if most_sending.is_some_and(|most| total > most) {
        return Err(Unfetched::NoRoom);
    }
    let mut room = receiver.room.take(&receiver.inbox, total).ok_or(Unfetched::NoRoom)?;
    let mut came: Vec<Came> = Vec::new();
    let gone = |came: &[Came]| {
        for file in came {
            let _ = std::fs::remove_file(receiver.inbox.join(&file.file));
        }
    };
    let (mut done, mut told_at) = (0u64, Instant::now());
    for file in &files {
        let asked = format!("{API}/fetch/file?path={}", http::escaped(&listed_path(path, &file.name).to_string_lossy()));
        let wrote = fetch_file(receiver, pc, &asked, file, &fetch.breakable, |written| {
            room.left(total - done - written);
            if told_at.elapsed() >= PROGRESS_EVERY {
                told_at = Instant::now();
                told.tell(Event::Fetching { job, done: done + written, of: total });
            }
        });
        match wrote {
            Ok(name) => {
                came.push(Came { file: name, name: file.name.clone(), size: file.size, kind: "application/octet-stream".into() });
                done += file.size;
            }
            Err(why) => {
                gone(&came);
                return Err(if *fetch.go.lock().unwrap() == Some(false) { Unfetched::Stopped } else { why });
            }
        }
    }
    told.tell(Event::Fetching { job, done: total, of: total });
    // The commit: what came is the receipt's from here on, else it is gone. (Under the lock a stop takes: one before it
    // keeps nothing, one after it finds it kept.)
    let go = fetch.go.lock().unwrap();
    if *go != Some(true) || fetch.breakable.broken() {
        gone(&came);
        return Err(Unfetched::Stopped);
    }
    let kept = (receiver.kept)();
    let alias = kept.paired_with(pc).map(|paired| paired.alias.clone()).unwrap_or_default();
    let address = receiver.addresses_of(pc).first().map_or(std::net::IpAddr::from([0, 0, 0, 0]), SocketAddr::ip);
    let from = Sender { alias, model: None, kind: Some("desktop".into()), fingerprint: pc.to_string(), verified: true, address, glance: true };
    let session = super::random(16);
    let receipt = Receipt { session: session.clone(), from, files: came.clone(), words: Vec::new(), at: super::seconds(), fetched: Some(Fetched { job, pc: pc.to_string() }) };
    if receipt.write(&receiver.receipts).is_err() {
        gone(&came);
        return Err(Unfetched::NoRoom);
    }
    drop(go);
    crate::journal::note(format!("nearby: fetched {} files from {}", came.len(), receipt.from.alias));
    Ok(session)
}

/// One file of a fetch (`asked`: its route and query), written into the inbox as it comes, `wrote` told how much of it
/// came; checked to be as long and as old as `file` was listed: the name it is kept by there.
fn fetch_file(receiver: &Receiver, pc: &str, asked: &str, file: &ToFetch, breakable: &Breakable, mut wrote: impl FnMut(u64)) -> Result<String, Unfetched> {
    let extension = super::extension(&file.name);
    let mut answered = None;
    for at in receiver.reached_at(pc) {
        let fetched = send::fetch_pinned(&receiver.own, at, pc, asked, QUIET, breakable, |coming: &send::Coming, body: &mut dyn Read| -> Result<(), Failed> {
            if coming.length != file.size || coming.written != Some(file.written) {
                return Err(Failed::Unfetched(Unfetched::Changed));
            }
            let mut writing = Writing::begin(&receiver.inbox).map_err(|_| Failed::Unfetched(Unfetched::NoRoom))?;
            let mut chunk = vec![0u8; 256 << 10];
            // (What it wrote let go of, its room taken again first, each time: none of it is free twice.)
            loop {
                let read = match body.read(&mut chunk) {
                    Ok(read) => read,
                    Err(error) => {
                        wrote(0);
                        writing.gone();
                        return Err(Failed::Io(error));
                    }
                };
                if read == 0 {
                    break;
                }
                if writing.add(&chunk[..read], file.size).is_err() {
                    wrote(0);
                    writing.gone();
                    return Err(Failed::Unfetched(Unfetched::NoRoom));
                }
                wrote(writing.done);
            }
            if writing.done != file.size {
                wrote(0);
                writing.gone();
                return Err(Failed::Unfetched(Unfetched::Changed));
            }
            // (Named, or gone where it cannot be: its room taken again first.)
            wrote(0);
            let name = writing.whole(file.size, None, &extension, &receiver.inbox).map_err(|_| Failed::Unfetched(Unfetched::NoRoom))?;
            answered = Some(name);
            Ok(())
        });
        match fetched {
            Ok(Ok(())) => return answered.ok_or(Unfetched::NotReached),
            Ok(Err((status, said))) => return Err(refused_for(status, &said)),
            Err(Failed::Unfetched(why)) => return Err(why),
            Err(Failed::Io(_)) if breakable.broken() => return Err(Unfetched::Stopped),
            // (Not reached there, or broken off on the way: the next address, then given up.)
            Err(Failed::Io(error)) => crate::journal::note(format!("nearby: fetching a file from {at} broke off ({error})")),
        }
    }
    Err(Unfetched::NotReached)
}

/// How fetching a file failed: on the way, or as it came.
enum Failed {
    Io(std::io::Error),
    Unfetched(Unfetched),
}

impl From<std::io::Error> for Failed {
    fn from(error: std::io::Error) -> Failed {
        Failed::Io(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(root: &str, names: &[&str]) -> Value {
        json!({ "root": root, "files": names.iter().map(|name| json!({ "name": name, "size": 1, "written": 2 })).collect::<Vec<_>>(), "skipped": 3 })
    }

    /// A listing is taken only with every name inside its root, in plain parts: a PC cannot name a file elsewhere.
    #[test]
    fn a_listing_names_its_files_inside_its_root_alone() {
        let (files, skipped) = checked_listing(&listing("trip", &["trip/a.jpg", "trip/day 2/b.jpg"]), 10).ok().unwrap();
        assert_eq!((files.len(), files[1].name.as_str(), files[1].written, skipped), (2, "trip/day 2/b.jpg", 2, 3));
        assert!(checked_listing(&listing("a.jpg", &["a.jpg"]), 10).is_ok());
        for wrong in ["trip/../x", "other/a.jpg", "tripx/a.jpg", r"trip/a\b", "trip/c:x", "trip//a", "trip/", "trip/./a"] {
            assert!(checked_listing(&listing("trip", &[wrong]), 10).is_err(), "{wrong}");
        }
        for root in ["", "..", ".", r"a\b", "c:", "../outside.txt", "trip/day"] {
            assert!(checked_listing(&listing(root, &[]), 10).is_err(), "{root}");
        }
        assert_eq!(checked_listing(&listing("trip", &["trip/a"]), 0).err(), Some(Unfetched::TooLarge));
        // (The root's name taken as a file's would name one outside where it was asked.)
        assert!(checked_listing(&listing("../outside.txt", &["../outside.txt"]), 10).is_err());
        assert!(checked_listing(&json!({ "root": "a.jpg", "files": [{ "name": "a.jpg", "size": 1 }] }), 10).is_err(), "no time");
    }

    /// A look keeps a picture only where it is a JPEG within its size, and words within theirs.
    #[test]
    fn a_look_keeps_only_what_it_may_hold() {
        let jpeg = "/9j/4AAQ";
        assert_eq!(checked_look(json!({ "picture": jpeg, "words": "hi" })), json!({ "picture": jpeg, "words": "hi" }));
        assert_eq!(checked_look(json!({ "picture": "iVBORw0K" }))["picture"], Value::Null, "a PNG");
        assert_eq!(checked_look(json!({ "picture": "/9j/4AA" }))["picture"], Value::Null, "not base64");
        assert_eq!(checked_look(json!({ "picture": format!("/9j/{}", "A".repeat(3 << 20)) }))["picture"], Value::Null, "too large");
        assert_eq!(checked_look(json!({ "words": "w".repeat(MOST_WORDS + 1) }))["words"], Value::Null);
    }
}
