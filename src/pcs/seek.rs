//! What this PC asks of its paired PCs' files (see `docs/multi-pc.md`, step 2), Glance's side: their search as the
//! search window asks it, a look at one of their files as quick look asks it, and fetching one into the station. The
//! helper does the asking (see the helper's `nearby::seek`): Glance tells it what to ask and hears how it went.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;
use serde_json::{json, Value};

/// The number of what is asked (searches, looks and fetches each their own): as nearby's sendings are numbered, from
/// where this run's numbers begin, so a receipt left by a run before is never taken for a fetch of this one.
fn next() -> u64 {
    crate::nearby::job()
}

/// What is told as something asked changes: the search window's, which looks again at what is found and fetched.
static WATCHER: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);

/// `watcher` told as what is found or fetched changes (the search window: it posts itself a message).
pub fn watch(watcher: impl Fn() + Send + 'static) {
    *WATCHER.lock().unwrap() = Some(Box::new(watcher));
}

fn changed() {
    if let Some(watcher) = WATCHER.lock().unwrap().as_ref() {
        watcher();
    }
}

// ---- Search ----

/// A name a paired PC found, as it told it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Hit {
    pub path: String,
    pub name: String,
    pub folder: bool,
    #[serde(default)]
    pub marks: Vec<(usize, usize)>,
    #[serde(default)]
    pub rank: f32,
    pub size: Option<u64>,
    /// When it was last written (ms since 1970).
    pub written: Option<u64>,
}

impl Hit {
    /// When it was last written, as a time (none where what was told is past any time there can be).
    pub fn changed(&self) -> Option<SystemTime> {
        self.written.and_then(|ms| SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(ms)))
    }
}

/// Why a paired PC searched did not answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unsearched {
    NotReached,
    Late,
    Refused,
    NotRunning,
    Elevated,
    /// Its file index turned off (see `search::on`).
    IndexOff,
}

/// How a paired PC answered a search: what it found (its best, how many in all, how many folders), or why not.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Found { hits: Vec<Hit>, total: u64, folders: u64 },
    Unsearched(Unsearched),
}

/// The search asked last: its number, the PCs asked, and how each answered as it did, in the order they did.
#[derive(Default)]
struct Searching {
    job: u64,
    pcs: Vec<String>,
    answers: Vec<(String, Answer)>,
}

static SEARCHING: Mutex<Option<Searching>> = Mutex::new(None);

/// The paired PCs `pcs` (their fingerprints) searched for `search` (as a paired PC's `/search` takes it: `typed`,
/// `only`, `kinds`, `order`, `most`): its number. Every older search is let go of (what is told of it after is not
/// kept). None asked (`pcs` none, or nothing typed): only that. The helper not there, each is said not reached.
pub fn search(pcs: &[String], search: Value) -> u64 {
    let job = next();
    *SEARCHING.lock().unwrap() = Some(Searching { job, pcs: pcs.to_vec(), answers: Vec::new() });
    // (The helper not there to ask them: none reached, said so at once.)
    if !pcs.is_empty() && !crate::nearby::command(&json!({ "kind": "search", "job": job, "pcs": pcs, "search": search })) {
        for pc in pcs {
            answered(job, pc, Answer::Unsearched(Unsearched::NotReached));
        }
    }
    job
}

/// How the PCs searched for search `job` answered so far, in the order they did: none where it is not the last.
pub fn answers(job: u64) -> Vec<(String, Answer)> {
    SEARCHING.lock().unwrap().as_ref().filter(|searching| searching.job == job).map(|searching| searching.answers.clone()).unwrap_or_default()
}

/// A paired PC answered search `job` (the helper told so): kept where it is the last asked, of a PC it asked.
pub fn answered(job: u64, pc: &str, answer: Answer) {
    {
        let mut searching = SEARCHING.lock().unwrap();
        let Some(searching) = searching.as_mut().filter(|searching| searching.job == job) else { return };
        if !searching.pcs.iter().any(|asked| asked.eq_ignore_ascii_case(pc)) || searching.answers.iter().any(|(answered, _)| answered.eq_ignore_ascii_case(pc)) {
            return;
        }
        searching.answers.push((pc.to_string(), answer));
    }
    changed();
}

// ---- Look ----

/// The look asked last, and what came of it (none yet; then none to be had, or what it is).
static LOOKING: Mutex<Option<(u64, Option<Option<Value>>)>> = Mutex::new(None);
static LOOKED: Condvar = Condvar::new();

/// How long a look is waited for (the PC's own 5 s, and the way there and back).
const LOOK_FOR: Duration = Duration::from_millis(6500);
/// How often a look waited for asks whether it is still wanted.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// What quick look shows of the file at `path` of the paired PC `pc`, its picture `side` px a side at most, waited
/// for while `wanted`: its name, size, time and its picture (a JPEG's bytes) or first words, as it told them; none
/// where none came in time (or it is no longer wanted).
pub fn look(pc: &str, path: &str, side: u32, wanted: impl Fn() -> bool) -> Option<Looked> {
    let job = next();
    *LOOKING.lock().unwrap() = Some((job, None));
    if !crate::nearby::command(&json!({ "kind": "look", "job": job, "pc": pc, "path": path, "side": side })) {
        return None;
    }
    let until = Instant::now() + LOOK_FOR;
    let mut looking = LOOKING.lock().unwrap();
    loop {
        match looking.as_mut() {
            Some((asked, came @ Some(_))) if *asked == job => return came.take().flatten().map(|look| Looked::of(&look)),
            Some((asked, _)) if *asked == job => {}
            _ => return None,
        }
        let now = Instant::now();
        if now >= until || !wanted() {
            return None;
        }
        looking = LOOKED.wait_timeout(looking, LOOK_EVERY.min(until - now)).unwrap().0;
    }
}

/// A look at a paired PC's file came (the helper told so).
pub fn looked(job: u64, look: Option<Value>) {
    let mut looking = LOOKING.lock().unwrap();
    if let Some((asked, came)) = looking.as_mut().filter(|(asked, _)| *asked == job) {
        let _ = asked;
        *came = Some(look);
        LOOKED.notify_all();
    }
}

/// What a paired PC told of its file for a look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Looked {
    pub size: Option<u64>,
    pub written: Option<u64>,
    pub folder: bool,
    pub picture: Option<Vec<u8>>,
    pub words: Option<(String, bool)>,
}

impl Looked {
    fn of(look: &Value) -> Looked {
        let picture = look["picture"].as_str().and_then(crate::lyrics::base64_decoded).filter(|jpeg| jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
        let words = look["words"].as_str().map(|words| (words.to_string(), look["cut"].as_bool().unwrap_or(false)));
        Looked { size: look["size"].as_u64(), written: look["written"].as_u64(), folder: look["folder"].as_bool().unwrap_or(false), picture, words }
    }
}

// ---- Fetch ----

/// Why a fetch did not come, as the helper tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unfetched {
    NotReached,
    NotThere,
    CannotBeRead,
    InTheCloud,
    Changed,
    NoRoom,
    TooLarge,
    TooMany,
    Refused,
    Stopped,
    /// Nothing of it could be kept here: a folder with no file in it that could be read (Glance's own: the helper
    /// never tells it).
    Nothing,
}

/// What is done with a fetch once it is on the station: kept there, or opened from there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    Keep,
    Open,
}

/// How a fetch goes: being listed; listed, the user asked whether to fetch it (`total` bytes); coming; come, and on
/// the station as `item` (once taken in) with `skipped` files of it not read there; failed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Listing,
    Asking { total: u64 },
    Coming { done: u64, of: u64 },
    Came { at: Instant, item: Option<u64>, skipped: u64 },
    Failed(Unfetched),
}

/// Where a fetch was asked: search (a row's button or menu, through the station), or the disk organizer. Each tells
/// how its own went, and lets go of it as it told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Search,
    DiskOrganizer,
}

/// A fetch of the file or folder at `path` of the paired PC `pc`, and what then; where it was asked (`by`: each that
/// asked for it, till it let go of it).
#[derive(Clone, Debug)]
pub struct Fetch {
    pub job: u64,
    pub pc: String,
    pub path: String,
    pub folder: bool,
    pub then: Then,
    pub state: State,
    pub by: Vec<By>,
    skipped: u64,
}

static FETCHES: Mutex<Vec<Fetch>> = Mutex::new(Vec::new());

/// A fetch whose listing says it is larger than this is asked about first: a file to be opened, a folder.
pub const ASK_OPENING_FILE: u64 = 200 << 20;
pub const ASK_FOLDER: u64 = 1 << 30;

/// How long a fetch that came, or failed, is still told of (the row's check, the foot's word).
const TOLD_FOR: Duration = Duration::from_secs(3);

/// Whether a fetch listed `total` bytes in all is asked about before it is fetched: a file to be opened over 200 MB,
/// a folder over 1 GB (a file only kept, never: the user pressed for it).
pub fn asks_first(folder: bool, then: Then, total: u64) -> bool {
    match folder {
        true => total > ASK_FOLDER,
        false => then == Then::Open && total > ASK_OPENING_FILE,
    }
}

/// The file or folder at `path` of the paired PC `pc` fetched into the station, then `then`, as asked `by`: its number.
/// One of it already going is not asked again: that one's `then` is what is asked now, and it is `by`'s too.
pub fn fetch(pc: &str, path: &str, folder: bool, then: Then, by: By) -> u64 {
    let mut fetches = FETCHES.lock().unwrap();
    if let Some(going) = fetches.iter_mut().find(|fetch| fetch.pc == pc && fetch.path == path && matches!(fetch.state, State::Listing | State::Asking { .. } | State::Coming { .. })) {
        if then == Then::Open {
            going.then = Then::Open;
        }
        if !going.by.contains(&by) {
            going.by.push(by);
        }
        return going.job;
    }
    let job = next();
    fetches.retain(|fetch| !(fetch.pc == pc && fetch.path == path));
    fetches.push(Fetch { job, pc: pc.to_string(), path: path.to_string(), folder, then, state: State::Listing, by: vec![by], skipped: 0 });
    drop(fetches);
    if !crate::nearby::command(&json!({ "kind": "fetch", "job": job, "pc": pc, "path": path })) {
        failed(job, Unfetched::NotReached);
    }
    changed();
    job
}

/// Fetch `job`, asked about, goes on.
pub fn go(job: u64) {
    let going = changing(job, |fetch| {
        if let State::Asking { total } = fetch.state {
            fetch.state = State::Coming { done: 0, of: total };
            true
        } else {
            false
        }
    });
    if going == Some(true) {
        crate::nearby::command(&json!({ "kind": "fetch_go", "job": job }));
    }
}

/// Fetch `job` stopped, nothing of it kept (asked about, coming, or being listed).
pub fn stop(job: u64) {
    let stopped = changing(job, |fetch| {
        let going = matches!(fetch.state, State::Listing | State::Asking { .. } | State::Coming { .. });
        if going {
            fetch.state = State::Failed(Unfetched::Stopped);
        }
        going
    });
    if stopped == Some(true) {
        crate::nearby::command(&json!({ "kind": "stop_fetch", "job": job }));
    }
}

/// `change` made to fetch `job`: what it said, none where there is no such fetch. Told as it changes.
fn changing<R>(job: u64, change: impl FnOnce(&mut Fetch) -> R) -> Option<R> {
    let said = FETCHES.lock().unwrap().iter_mut().find(|fetch| fetch.job == job).map(change);
    if said.is_some() {
        changed();
    }
    said
}

/// The fetch of `pc`'s `path`, as it goes; one that came or failed `TOLD_FOR` ago or more, none.
pub fn of(pc: &str, path: &str) -> Option<Fetch> {
    FETCHES.lock().unwrap().iter().find(|fetch| fetch.pc == pc && fetch.path == path && !over(fetch)).cloned()
}

/// Every fetch as it goes, the newest last (one over `TOLD_FOR` ago let go of).
pub fn all() -> Vec<Fetch> {
    let mut fetches = FETCHES.lock().unwrap();
    fetches.retain(|fetch| !over(fetch));
    fetches.clone()
}

/// The fetches (see `all`) asked `by` it.
pub fn all_of(by: By) -> Vec<Fetch> {
    all().into_iter().filter(|fetch| fetch.by.contains(&by)).collect()
}

fn over(fetch: &Fetch) -> bool {
    match fetch.state {
        State::Came { at, .. } => at.elapsed() >= TOLD_FOR,
        _ => false,
    }
}

/// Fetch `job` listed (the helper told so): `total` bytes in `files` files, `skipped` of the folder's not read
/// there. Asked about where it is to be (see `asks_first`), else on at once.
pub fn listed(job: u64, total: u64, skipped: u64) {
    let ask = changing(job, |fetch| {
        if fetch.state != State::Listing {
            return None;
        }
        fetch.skipped = skipped;
        let ask = asks_first(fetch.folder, fetch.then, total);
        fetch.state = if ask { State::Asking { total } } else { State::Coming { done: 0, of: total } };
        Some(ask)
    });
    if ask == Some(Some(false)) {
        crate::nearby::command(&json!({ "kind": "fetch_go", "job": job }));
    }
}

/// How much of fetch `job` has come.
pub fn fetching(job: u64, done: u64, of: u64) {
    changing(job, |fetch| {
        if let State::Coming { .. } = fetch.state {
            fetch.state = State::Coming { done, of };
        }
    });
}

/// Fetch `job` came whole, its receipt written: the station takes it in (and tells `taken_in`).
pub fn came(job: u64) {
    changing(job, |fetch| {
        if let State::Coming { of, .. } = fetch.state {
            fetch.state = State::Coming { done: of, of };
        }
    });
    crate::station::run::ask(crate::station::run::Ask::Arrivals(None));
}

/// The station took in fetch `job` of the paired PC `pc` as its thing `item`: told so, and opened from there where it
/// was asked to be. None taken in (a folder with no file in it that could be read there): failed so. A fetch stopped
/// or failed meanwhile stays so (what came stays on the station, never opened).
pub fn taken_in(job: u64, pc: &str, item: Option<u64>) {
    let then = changing(job, |fetch| {
        if !fetch.pc.eq_ignore_ascii_case(pc) || matches!(fetch.state, State::Failed(_) | State::Came { .. }) {
            return None;
        }
        fetch.state = match item {
            Some(_) => State::Came { at: Instant::now(), item, skipped: fetch.skipped },
            None => State::Failed(Unfetched::Nothing),
        };
        Some(fetch.then)
    });
    if let (Some(Some(Then::Open)), Some(item)) = (then, item) {
        crate::station::run::ask(crate::station::run::Ask::Open(item));
    }
}

/// Fetch `job` did not come, nothing of it kept.
pub fn failed(job: u64, why: Unfetched) {
    changing(job, |fetch| {
        if !matches!(fetch.state, State::Failed(_)) {
            fetch.state = State::Failed(why);
        }
    });
}

/// The helper gone (it or Glance ended the link): each PC still searched said not reached, the look waited for given
/// up, each fetch going failed (what it wrote removed by the helper as it starts again).
pub fn gone() {
    let unanswered: Vec<(u64, String)> = SEARCHING
        .lock()
        .unwrap()
        .as_ref()
        .map(|searching| searching.pcs.iter().filter(|pc| !searching.answers.iter().any(|(answered, _)| answered.eq_ignore_ascii_case(pc))).map(|pc| (searching.job, pc.clone())).collect())
        .unwrap_or_default();
    for (job, pc) in unanswered {
        answered(job, &pc, Answer::Unsearched(Unsearched::NotReached));
    }
    if let Some((_, came @ None)) = LOOKING.lock().unwrap().as_mut() {
        *came = Some(None);
        LOOKED.notify_all();
    }
    let going: Vec<u64> = FETCHES.lock().unwrap().iter().filter(|fetch| matches!(fetch.state, State::Listing | State::Asking { .. } | State::Coming { .. })).map(|fetch| fetch.job).collect();
    for job in going {
        failed(job, Unfetched::NotReached);
    }
}

/// Every fetch asked about stopped (the window that asked closed: no one answers it now).
pub fn stop_asking() {
    let asking: Vec<u64> = FETCHES.lock().unwrap().iter().filter(|fetch| matches!(fetch.state, State::Asking { .. })).map(|fetch| fetch.job).collect();
    for job in asking {
        stop(job);
    }
}

/// Every fetch to be opened once it came only kept (the window that asked it closed: nothing opens long after).
pub fn keep_only() {
    for fetch in FETCHES.lock().unwrap().iter_mut() {
        fetch.then = Then::Keep;
    }
}

/// Fetch `job` said to be as `state` is (tests of what shows of a fetch).
#[cfg(test)]
pub fn pretend(job: u64, state: State) {
    changing(job, |fetch| fetch.state = state);
}

/// Fetch `job` told by `by` as it ended (see the search window's `fetches_ended`): let go of by it, and once all that
/// asked for it did, gone.
pub fn forget(job: u64, by: By) {
    let mut fetches = FETCHES.lock().unwrap();
    if let Some(fetch) = fetches.iter_mut().find(|fetch| fetch.job == job) {
        fetch.by.retain(|asked| *asked != by);
    }
    fetches.retain(|fetch| fetch.job != job || !fetch.by.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is asked is kept once for all (one search, one look, the fetches), and the helper is pretended there or not
    /// for all: the tests that ask take turns.
    static TURN: Mutex<()> = Mutex::new(());

    fn turn() -> std::sync::MutexGuard<'static, ()> {
        TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Only the last search's answers are kept, each PC's once, of the PCs it asked.
    #[test]
    fn only_the_last_search_s_answers_are_kept() {
        let _turn = turn();
        let _down = crate::nearby::pretend_down();
        let older = search(&[], json!({}));
        let job = search(&["AA".into(), "BB".into()], json!({}));
        let found = Answer::Found { hits: Vec::new(), total: 0, folders: 0 };
        answered(older, "AA", found.clone());
        answered(job, "CC", found.clone());
        answered(job, "BB", Answer::Unsearched(Unsearched::Late));
        answered(job, "aa", found.clone());
        answered(job, "AA", Answer::Unsearched(Unsearched::Late));
        assert_eq!(answers(job), [("BB".to_string(), Answer::Unsearched(Unsearched::Late)), ("aa".to_string(), found)]);
        assert!(answers(older).is_empty());
    }

    /// A look's picture is taken only as a JPEG, its words with whether there was more.
    #[test]
    fn a_look_s_picture_is_taken_only_as_a_jpeg() {
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];
        let looked = Looked::of(&json!({ "size": 3, "written": 5, "folder": false, "picture": crate::diagnostics::base64(&jpeg), "words": null, "cut": false }));
        assert_eq!((looked.size, looked.written, looked.picture.as_deref()), (Some(3), Some(5), Some(&jpeg[..])));
        assert!(Looked::of(&json!({ "picture": crate::diagnostics::base64(b"\x89PNG\r\n") })).picture.is_none());
        assert!(Looked::of(&json!({ "picture": "not base64!" })).picture.is_none());
        assert_eq!(Looked::of(&json!({ "words": "a", "cut": true })).words, Some(("a".to_string(), true)));
    }

    /// The helper gone: each PC still searched is said not reached (one that answered keeps its answer), and each fetch
    /// going fails.
    #[test]
    fn what_was_asked_ends_as_the_helper_goes() {
        let _turn = turn();
        let _down = crate::nearby::pretend_down();
        let job = search(&["EE".into(), "FF".into()], json!({}));
        let found = Answer::Found { hits: Vec::new(), total: 0, folders: 0 };
        answered(job, "EE", found.clone());
        let fetching = fetch("EE", r"D:\gone.bin", false, Then::Keep, By::Search);
        FETCHES.lock().unwrap().iter_mut().find(|fetch| fetch.job == fetching).unwrap().state = State::Coming { done: 1, of: 2 };
        gone();
        assert_eq!(answers(job), [("EE".to_string(), found), ("FF".to_string(), Answer::Unsearched(Unsearched::NotReached))]);
        assert_eq!(of("EE", r"D:\gone.bin").map(|fetch| fetch.state), Some(State::Failed(Unfetched::NotReached)));
        forget(fetching, By::Search);
    }

    /// What the station took in is the fetch's only where it is still going, and of the PC it was asked of: one stopped
    /// meanwhile stays stopped (never opened), and a number of another PC's is not its.
    #[test]
    fn what_is_taken_in_is_a_fetch_s_only_while_it_goes() {
        let _turn = turn();
        let _down = crate::nearby::pretend_down();
        let going = fetch("AA", r"D:\taken.txt", false, Then::Keep, By::Search);
        taken_in(going, "BB", Some(9));
        assert!(matches!(of("AA", r"D:\taken.txt").map(|fetch| fetch.state), Some(State::Listing)));
        taken_in(going, "aa", None);
        assert_eq!(of("AA", r"D:\taken.txt").map(|fetch| fetch.state), Some(State::Failed(Unfetched::Nothing)));
        forget(going, By::Search);
        let stopped = fetch("AA", r"D:\stopped.txt", false, Then::Open, By::Search);
        stop(stopped);
        taken_in(stopped, "AA", Some(9));
        assert_eq!(of("AA", r"D:\stopped.txt").map(|fetch| fetch.state), Some(State::Failed(Unfetched::Stopped)));
        forget(stopped, By::Search);
    }

    /// A time told that no time can be is none, not a panic.
    #[test]
    fn a_time_past_any_there_can_be_is_none() {
        let hit = Hit { path: r"D:\a".into(), name: "a".into(), folder: false, marks: Vec::new(), rank: 0.0, size: None, written: Some(u64::MAX) };
        assert_eq!(hit.changed(), None);
        assert_eq!(Hit { written: Some(1_000), ..hit }.changed(), Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1)));
    }

    /// A search the helper could not be told (it is not there): each PC asked said not reached at once.
    #[test]
    fn a_search_not_sent_is_unanswered_at_once() {
        let _turn = turn();
        let job = search(&["AA".into(), "BB".into()], json!({}));
        assert_eq!(answers(job), [("AA".to_string(), Answer::Unsearched(Unsearched::NotReached)), ("BB".to_string(), Answer::Unsearched(Unsearched::NotReached))]);
    }

    /// A file only kept is never asked about; one to be opened over 200 MB is, a folder over 1 GB is.
    #[test]
    fn what_is_large_is_asked_about_first() {
        assert!(!asks_first(false, Then::Keep, 50 << 30));
        assert!(!asks_first(false, Then::Open, 200 << 20));
        assert!(asks_first(false, Then::Open, (200 << 20) + 1));
        assert!(!asks_first(true, Then::Keep, 1 << 30));
        assert!(asks_first(true, Then::Open, (1 << 30) + 1));
    }

    /// A fetch goes from listed to coming (or asked about), and a stop or a failure ends it; one going is not asked
    /// again, and what is asked then is what it does.
    #[test]
    fn a_fetch_goes_as_it_is_told() {
        let _turn = turn();
        let job = fetch("PC", r"D:\a.mkv", false, Then::Keep, By::Search);
        // (No helper in a test: not reached.)
        assert_eq!(of("PC", r"D:\a.mkv").map(|fetch| fetch.state), Some(State::Failed(Unfetched::NotReached)));
        let _down = crate::nearby::pretend_down();
        FETCHES.lock().unwrap().iter_mut().find(|fetch| fetch.job == job).unwrap().state = State::Listing;
        assert_eq!(fetch("PC", r"D:\a.mkv", false, Then::Open, By::Search), job);
        listed(job, 300 << 20, 0);
        assert_eq!(of("PC", r"D:\a.mkv").map(|fetch| (fetch.state, fetch.then)), Some((State::Asking { total: 300 << 20 }, Then::Open)));
        go(job);
        fetching(job, 5, 300 << 20);
        assert_eq!(of("PC", r"D:\a.mkv").map(|fetch| fetch.state), Some(State::Coming { done: 5, of: 300 << 20 }));
        failed(job, Unfetched::Changed);
        stop(job);
        assert_eq!(of("PC", r"D:\a.mkv").map(|fetch| fetch.state), Some(State::Failed(Unfetched::Changed)));
        forget(job, By::Search);
        assert!(of("PC", r"D:\a.mkv").is_none());
    }

    /// A fetch is told by each that asked for it, and only by them (search does not tell, nor let go of, one the disk
    /// organizer asked for): it goes once all that asked for it let go of it.
    #[test]
    fn a_fetch_is_told_by_those_that_asked_for_it() {
        let _turn = turn();
        let _down = crate::nearby::pretend_down();
        let job = fetch("PC", r"D:\b.mkv", false, Then::Keep, By::DiskOrganizer);
        failed(job, Unfetched::NotReached);
        let jobs = |by: By| all_of(by).iter().map(|fetch| fetch.job).filter(|asked| *asked == job).count();
        assert_eq!((jobs(By::Search), jobs(By::DiskOrganizer)), (0, 1));
        forget(job, By::Search);
        assert_eq!(jobs(By::DiskOrganizer), 1, "not let go of by search");
        FETCHES.lock().unwrap().iter_mut().find(|fetch| fetch.job == job).unwrap().state = State::Listing;
        assert_eq!(fetch("PC", r"D:\b.mkv", false, Then::Keep, By::Search), job);
        assert_eq!((jobs(By::Search), jobs(By::DiskOrganizer)), (1, 1));
        forget(job, By::DiskOrganizer);
        assert_eq!((jobs(By::Search), jobs(By::DiskOrganizer)), (1, 0));
        forget(job, By::Search);
        assert!(of("PC", r"D:\b.mkv").is_none());
    }
}
