//! Files to and from a paired phone's browser: the remote's page (an iPhone's, say, which has no Glance app). It asks
//! everything over the phone channel, signed with the key it paired by (see `Helper::serve` in `main`), and holds no
//! certificate: it is known by its phone's id (see `fingerprint`). What it sends comes in pieces, each asked of its own,
//! into a receiving as any device's (see `Receiver::offered_by_page`). What this PC sends it waits for it to fetch,
//! piece by piece, while it is open (see `Pages::offer`). The receiver keeps which pages are open and what they are
//! offered (see `Receiver::pages`).
//!
//! A paired phone's app takes what this PC sends it so too, where this PC does not reach it (it is on a network that
//! reaches this PC but cannot be reached from it, as behind a campus's NAT): held for it, it asks for it over the
//! phone channel as it receives (see `Pages::hold`, `Pages::waited_for`).

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::link::Outgoing;
use super::send::{kind_of, Job, State};
use super::{extension, shown_path, Device, Event, Offered, Receiver, Refused, Sender, Told, Writing, MOST_FILES, PROGRESS_EVERY, WORDS_SHOWN};

/// The most a piece may hold, either way.
pub const PIECE: usize = 512 << 10;
/// A page asks how this PC is every two seconds while it shows: one that has not asked for this long is not open.
const OPEN_FOR: Duration = Duration::from_secs(8);
/// What this PC offers a page is given up where the page fetches nothing of it for this long.
const WAITS: Duration = Duration::from_secs(120);
/// What this PC holds for a paired phone's app waits this long for the app to begin fetching it (it is opened, or
/// receives in the background): given up where it does not. Once begun, as a page's.
pub const HELD_FOR: Duration = Duration::from_secs(10 * 60);
/// How long what a phone is offered may be listed (see `listing`): it is told in one answer, which the app reads so
/// much of at most (its `MOST_HELD`, sealed and in hex). A sending listed longer is not offered.
pub const LISTED_MOST: usize = 1 << 20;

/// The fingerprint a page is known by among the devices sent to (it has no certificate): its phone's id, after `web:`.
pub fn fingerprint(phone: &str) -> String {
    format!("web:{phone}")
}

/// The phone of the page known by `fingerprint` (see `fingerprint`), where it is a page's.
pub fn phone_of(fingerprint: &str) -> Option<&str> {
    fingerprint.strip_prefix("web:")
}

/// A receiving a page began: its id, and each file's id. None for words, or nothing.
pub type Begun = Option<(String, Vec<String>)>;

/// How an offer of a page's was answered (none yet: it is being asked about), and when.
type Answered = (Option<Result<Begun, Refused>>, Instant);

/// A page open: its phone's name, where it asks from, when it last asked.
struct Open {
    name: String,
    address: IpAddr,
    seen: Instant,
}

/// The pages open, and what this PC offers each (see `Offer`), by their phones' ids. And, for a while, what a request
/// of a page's sent again (its answer lost on the way) is answered by, so that nothing is done twice: the offers pages
/// made, as answered (by the pages' fingerprints and their own ids for them, one sent again while the first is asked
/// about waiting for its answer), the offers they took back, the receivings they sent whole, and how the sendings to
/// them ended (sent, or not).
#[derive(Default)]
pub struct Pages {
    open: Mutex<HashMap<String, Open>>,
    offered: Mutex<HashMap<String, Offer>>,
    /// Told as anything is offered or given up (what the apps waiting for what is held for them wait on).
    changed: Condvar,
    answered: Mutex<HashMap<(String, String), Answered>>,
    settled: Condvar,
    withdrawn: Mutex<HashMap<(String, String), Instant>>,
    finished: Mutex<HashMap<(String, String), Instant>>,
    outcomes: Mutex<HashMap<(String, u64), (bool, Instant)>>,
}

impl Pages {
    /// The page of phone `phone` asked how this PC is (as `name`, from `address`): open. Whether it was not before (the
    /// devices are then told anew: it may be sent to).
    pub fn seen(&self, phone: &str, name: &str, address: IpAddr) -> bool {
        let mut open = self.open.lock().unwrap();
        let was = open.get(phone).is_some_and(|page| page.seen.elapsed() < OPEN_FOR);
        open.insert(phone.to_string(), Open { name: name.to_string(), address, seen: Instant::now() });
        !was
    }

    /// The pages open now, as devices to send to; and whether any that was is closed since this was last asked (the
    /// devices are then told anew).
    pub fn open(&self) -> (Vec<Device>, bool) {
        let mut open = self.open.lock().unwrap();
        let before = open.len();
        open.retain(|_, page| page.seen.elapsed() < OPEN_FOR);
        let closed = open.len() != before;
        let mut pages: Vec<(&String, &Open)> = open.iter().collect();
        pages.sort_by_key(|(_, page)| std::cmp::Reverse(page.seen));
        let devices = pages
            .into_iter()
            .map(|(phone, page)| Device { fingerprint: fingerprint(phone), alias: page.name.clone(), model: None, kind: Some("mobile".into()), address: page.address, port: 0, https: false, glance: true, pairs: false, heard: page.seen, proven: true })
            .collect();
        (devices, closed)
    }
}

impl Receiver {
    /// A sending offered by a page as `sender` (its phone's name, its fingerprint as `fingerprint` makes it, where it
    /// asks from): its files (`files`, each one's name, size and type), or words alone (`words`). Taken without asking
    /// where `direct` (the phone's files are, see `Phone::files`), else as the user answers (never trusted by that: a
    /// page has no certificate to trust). The receiving's id and each file's id (its place among `files`); none for
    /// words, or nothing.
    /// The offer is known by `id`, the page's own for it: the same offer sent again is answered as it was (sent again
    /// while the first is still asked about, as the first is answered). One the page took back is refused (see
    /// `cancelled_by`).
    pub fn offered_by_page(&self, id: &str, sender: Sender, files: &[(String, u64, String)], words: Option<String>, direct: bool) -> Result<Begun, Refused> {
        let key = (sender.fingerprint.clone(), id.to_string());
        let mut answered = self.pages.answered.lock().unwrap();
        loop {
            match answered.get(&key) {
                Some((Some(answer), _)) => return answer.clone(),
                Some((None, _)) => answered = self.pages.settled.wait(answered).unwrap(),
                None => break,
            }
        }
        answered.insert(key.clone(), (None, Instant::now()));
        drop(answered);
        let answer = self.offered_once(&key, sender, files, words, direct);
        self.pages.answered.lock().unwrap().insert(key, (Some(answer.clone()), Instant::now()));
        self.pages.settled.notify_all();
        answer
    }

    fn offered_once(&self, key: &(String, String), sender: Sender, files: &[(String, u64, String)], words: Option<String>, direct: bool) -> Result<Begun, Refused> {
        let withdrawn = || if self.pages.withdrawn.lock().unwrap().contains_key(key) { Err((403, "withdrawn")) } else { Ok(()) };
        withdrawn()?;
        let kept = (self.kept)();
        if !kept.on {
            return Err((403, "not receiving"));
        }
        if files.len() > MOST_FILES {
            return Err((400, "too many files"));
        }
        let offered: Vec<Offered> = match &words {
            Some(words) => vec![Offered { id: "0".into(), name: "text.txt".into(), size: words.len() as u64, kind: "text/plain".into(), words: Some(words.chars().take(WORDS_SHOWN).collect()) }],
            None => files.iter().enumerate().map(|(at, (name, size, kind))| Offered { id: at.to_string(), name: shown_path(name), size: *size, kind: kind.chars().take(100).collect(), words: None }).collect(),
        };
        if offered.is_empty() {
            return Ok(None);
        }
        if words.is_none() {
            let (most_file, most_sending) = self.limits();
            if offered.iter().any(|file| file.size > most_file) {
                return Err((403, "a file too large"));
            }
            let total = offered.iter().try_fold(0u64, |total, file| total.checked_add(file.size)).ok_or((400, "sizes beyond counting"))?;
            if most_sending.is_some_and(|most| total > most) {
                return Err((403, "no room for them"));
            }
            self.room_for_one()?;
        }
        if !direct {
            self.asked_about(&sender, &offered, &kept)?;
        }
        withdrawn()?;
        if let Some(words) = words {
            self.message(sender, words)?;
            return Ok(None);
        }
        let ids = offered.iter().map(|file| file.id.clone()).collect();
        let (id, _) = self.begin(sender, offered.into_iter().map(|file| (file, None)).collect())?;
        Ok(Some((id, ids)))
    }

    /// A piece of file `file` of the receiving `session`, from the page of `from` (its fingerprint) that sends it: its
    /// bytes from `at`, the one after the last (one sent again that came already, its answer lost, is taken as come:
    /// the last of a receiving ended whole too). Only an empty file's is empty. The file kept as its last piece comes,
    /// and the receiving ended as all its files have.
    pub fn piece(&self, session: &str, file: &str, from: &str, at: u64, bytes: &[u8]) -> Result<(), Refused> {
        let mut going = self.session.lock().unwrap();
        let Some(receiving) = going.as_mut().filter(|going| going.id == session) else {
            let finished = self.pages.finished.lock().unwrap().contains_key(&(from.to_string(), session.to_string()));
            return if finished { Ok(()) } else { Err((403, "no such receiving")) };
        };
        if receiving.from.fingerprint != from {
            return Err((403, "not from where the sending was offered"));
        }
        let incoming = receiving.files.get_mut(file).ok_or((403, "no such file"))?;
        let size = incoming.offered.size;
        if bytes.is_empty() && size != 0 {
            return Err((400, "an empty piece"));
        }
        if incoming.came.is_some() || (at < incoming.done && at + bytes.len() as u64 == incoming.done) {
            return Ok(());
        }
        if at != incoming.done {
            return Err((409, "not the piece that comes next"));
        }
        if incoming.pieces.is_none() {
            receiving.begins(file)?;
        }
        let incoming = receiving.files.get_mut(file).expect("the file is the session's");
        let writing = match incoming.pieces.as_mut() {
            Some(writing) => writing,
            None => incoming.pieces.insert(Writing::begin(&self.inbox)?),
        };
        if let Err(refused) = writing.add(bytes, size) {
            incoming.pieces.take().expect("written in pieces").gone();
            incoming.done = 0;
            return Err(refused);
        }
        let done = writing.done;
        receiving.reached(file, done);
        if done == size {
            let incoming = receiving.files.get_mut(file).expect("the file is the session's");
            let writing = incoming.pieces.take().expect("written in pieces");
            match writing.whole(size, None, &extension(&incoming.offered.name), &self.inbox) {
                Ok(name) => receiving.came(file, name, &self.inbox, &self.receipts)?,
                Err(refused) => {
                    incoming.done = 0;
                    return Err(refused);
                }
            }
        }
        receiving.came_so_far();
        let whole = receiving.whole();
        if whole || receiving.told.elapsed() >= PROGRESS_EVERY {
            receiving.told = Instant::now();
            self.told.tell(Event::Progress { session: session.to_string(), done: receiving.done(), of: receiving.total() });
        }
        if whole {
            let ended = going.take().expect("the receiving going on");
            drop(going);
            self.pages.finished.lock().unwrap().insert((from.to_string(), session.to_string()), Instant::now());
            self.end(ended, None);
        }
        Ok(())
    }

    /// The receiving `session` given up by the page of `from` (its fingerprint) that sends it. None named, its offer
    /// `offer` (its own id for it) taken back: refused, or, while the user is asked about it, taken back from them.
    pub fn cancelled_by(&self, session: &str, from: &str, offer: &str) {
        if session.is_empty() {
            self.pages.withdrawn.lock().unwrap().insert((from.to_string(), offer.to_string()), Instant::now());
            // (Taken back while it is still the one asked about: held so, no other is asked about meanwhile.)
            let asking = self.asking.lock().unwrap();
            if asking.as_ref().is_some_and(|asked| asked.fingerprint == from) {
                self.told.withdraw();
            }
            return;
        }
        let mut going = self.session.lock().unwrap();
        if going.as_ref().is_some_and(|going| going.id == session && going.from.fingerprint == from) {
            let ended = going.take().expect("the receiving going on");
            drop(going);
            self.end(ended, Some("cancelled by the sender".into()));
        }
    }
}

/// A file or words this PC sends a page: where the file is, or the words (fetched as a file's bytes are), the name it is
/// told, how large, its type.
#[derive(Clone)]
struct Sent {
    path: Option<PathBuf>,
    words: Option<String>,
    name: String,
    size: u64,
    kind: &'static str,
}

/// What this PC sends a page, waiting for the page to fetch it and say it has it all: the sending's number, what it
/// sends, how much of each the page has fetched, the sending as Glance may cancel it, whom to tell how it goes, when
/// the page last fetched any of it (or it was offered), when it was last told how far it is, and how long it waits
/// for the first of it to be fetched (`WAITS`, or `HELD_FOR` for an app's).
struct Offer {
    job: u64,
    sent: Vec<Sent>,
    fetched: Vec<u64>,
    /// How much of each it fetched since it last began over, and when it fetched more of any than ever before.
    round: Vec<u64>,
    gained: Instant,
    going: Arc<Job>,
    told: Arc<dyn Told>,
    moved: Instant,
    progress: Instant,
    begun: bool,
    /// How many of its pieces are being read now: it is not given up meanwhile, however slow its drive.
    reading: usize,
    waits: Duration,
}

impl Offer {
    fn tell(&self, state: State) {
        self.told.tell(Event::Sending { job: self.job, state });
    }

    /// How it is told to the phone (see `Pages::offered_to`).
    fn listing(&self) -> Value {
        json!({
            "job": self.job,
            "files": self.sent.iter().enumerate().map(|(at, sent)| json!({ "id": at, "name": sent.name, "size": sent.size, "type": sent.kind, "words": sent.words.is_some() })).collect::<Vec<_>>(),
        })
    }

    fn fetched_all(&self) -> bool {
        self.sent.iter().zip(&self.fetched).all(|(sent, fetched)| *fetched >= sent.size)
    }

    fn of(&self) -> u64 {
        self.sent.iter().map(|sent| sent.size).sum()
    }

    /// The page fetched thing `at` from byte `from` to `end`. It may begin over (its user has it try again), yet only within
    /// `WAITS` of it having fetched anything new: one that never comes to its end would hold this PC for ever. A piece asked
    /// for again, its answer lost, is nothing new.
    fn moves(&mut self, at: usize, from: u64, end: u64) -> Result<(), Refused> {
        let now = Instant::now();
        let news = end > self.fetched[at];
        if !self.begun || news {
            (self.begun, self.moved, self.gained) = (true, now, now);
            self.fetched[at] = self.fetched[at].max(end);
            self.round[at] = end;
        } else if from == self.round[at] && end > from {
            self.moved = now;
            self.round[at] = end;
        } else if end != self.round[at] || from == 0 {
            if self.gained.elapsed() > WAITS {
                return Err((410, "the sending was cancelled"));
            }
            self.moved = now;
            self.round.fill(0);
            self.round[at] = end;
        }
        Ok(())
    }

    /// Whether it waited too long for its phone to fetch it (see `Pages::expire`).
    fn waited_out(&self) -> bool {
        self.reading == 0 && self.moved.elapsed() > if self.begun { WAITS } else { self.waits }
    }
}

impl Pages {
    /// `files` offered to the page of `phone` as sending `job` (told so: `Waiting`; `Sending` as the page fetches them;
    /// `Sent` once it says it has all, see `done`). The page not open, or offered another meanwhile, it fails or is busy
    /// at once.
    pub fn offer(&self, phone: &str, job: u64, files: &[Outgoing], going: Arc<Job>, told: Arc<dyn Told>) {
        if self.open.lock().unwrap().get(phone).is_none_or(|page| page.seen.elapsed() >= OPEN_FOR) {
            told.tell(Event::Sending { job, state: State::Failed { why: "the page is not open".into() } });
            return;
        }
        self.put(phone, job, files, going, told, WAITS, State::Waiting);
    }

    /// `files` held for the app of the paired phone `phone` to take as sending `job`, where this PC did not reach it:
    /// told so (`Held`), and fetched as a page fetches what it is offered (see `offer`), as the app asks for it (see
    /// `waited_for`). Not begun within `HELD_FOR`, it fails. Held another meanwhile, it is busy at once.
    pub fn hold(&self, phone: &str, job: u64, files: &[Outgoing], going: Arc<Job>, told: Arc<dyn Told>) {
        self.put(phone, job, files, going, told, HELD_FOR, State::Held);
    }

    /// `files` offered to `phone`'s page or app as sending `job` (see `offer`, `hold`), its first fetched within
    /// `waits`: told so as `first`.
    fn put(&self, phone: &str, job: u64, files: &[Outgoing], going: Arc<Job>, told: Arc<dyn Told>, waits: Duration, first: State) {
        let tell = |state: State| told.tell(Event::Sending { job, state });
        if self.offered.lock().unwrap().contains_key(phone) {
            return tell(State::Busy);
        }
        // (Brought here first where they are in a cloud alone: every page waits while a piece is read, see `piece_of`.)
        let mut readies = super::send::getting_ready(&tell);
        let mut sent = Vec::new();
        for file in files {
            match file {
                Outgoing::File { path, name } => match super::send::here(path, &going, &mut readies).and_then(|_| std::fs::metadata(path)) {
                    Err(_) if going.cancelled() => return tell(State::Cancelled),
                    Ok(metadata) if metadata.is_file() => sent.push(Sent { path: Some(path.clone()), words: None, name: name.clone(), size: metadata.len(), kind: kind_of(name) }),
                    _ => {
                        tell(State::Failed { why: format!("{} cannot be read", path.display()) });
                        return;
                    }
                },
                Outgoing::Words { words, name } => sent.push(Sent { path: None, words: Some(words.clone()), name: name.clone(), size: words.len() as u64, kind: "text/plain" }),
            }
        }
        let fetched = vec![0; sent.len()];
        let offer = Offer { job, sent, round: fetched.clone(), fetched, gained: Instant::now(), going, told: told.clone(), moved: Instant::now(), progress: Instant::now(), begun: false, reading: 0, waits };
        if offer.listing().to_string().len() > LISTED_MOST {
            tell(State::Failed { why: "too many things to list for a phone at once".into() });
            return;
        }
        let mut offered = self.offered.lock().unwrap();
        if offered.contains_key(phone) {
            tell(State::Busy);
            return;
        }
        // (Cancelled before there was anything of it here to give up.)
        if offer.going.cancelled() {
            return tell(State::Cancelled);
        }
        self.outcomes.lock().unwrap().remove(&(phone.to_string(), job));
        crate::journal::note(format!("nearby: {} things offered to the {} of {phone}", offer.sent.len(), if first == State::Held { "app" } else { "page" }));
        offered.insert(phone.to_string(), offer);
        self.changed.notify_all();
        tell(first);
    }

    /// What the page of `phone` is offered, as it is told with how this PC is: the sending's number and each thing's id,
    /// name, size and type, and whether it is words (fetched as a file is, and shown). None where nothing is (one
    /// cancelled is given up here and then).
    pub fn offered_to(&self, phone: &str) -> Option<Value> {
        self.listed(&mut self.offered.lock().unwrap(), phone)
    }

    /// What is held for the app of `phone` (or offered to its page), as `offered_to` tells it: waited for up to `most`
    /// where there is none yet (the app asks again as it is answered, so that it hears of what is held at once).
    pub fn waited_for(&self, phone: &str, most: Duration) -> Option<Value> {
        let until = Instant::now() + most;
        let mut offered = self.offered.lock().unwrap();
        loop {
            if let Some(offer) = self.listed(&mut offered, phone) {
                return Some(offer);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            offered = self.changed.wait_timeout(offered, left).unwrap().0;
        }
    }

    /// What `phone` is offered, of `offered` (see `offered_to`).
    fn listed(&self, offered: &mut HashMap<String, Offer>, phone: &str) -> Option<Value> {
        let offer = offered.get(phone)?;
        if offer.going.cancelled() {
            self.close(offered, phone, State::Cancelled);
            return None;
        }
        Some(offer.listing())
    }

    /// Sending `job`, where it is offered to a page or held for an app, cancelled by Glance: given up now (told so).
    pub fn cancel(&self, job: u64) {
        let mut offered = self.offered.lock().unwrap();
        if let Some(phone) = offered.iter().find(|(_, offer)| offer.job == job).map(|(phone, _)| phone.clone()) {
            self.close(&mut offered, &phone, State::Cancelled);
        }
    }

    /// The page of `phone` has all of sending `job`: it is sent, unless it was cancelled meanwhile. (Told again, its
    /// answer lost, it is answered as it ended.)
    pub fn done(&self, phone: &str, job: u64) -> Result<(), Refused> {
        let mut offered = self.offered.lock().unwrap();
        match offered.get(phone).filter(|offer| offer.job == job).map(|offer| (offer.going.cancelled(), offer.fetched_all())) {
            Some((true, _)) => {
                self.close(&mut offered, phone, State::Cancelled);
                Err((410, "the sending was cancelled"))
            }
            Some((false, true)) => {
                self.close(&mut offered, phone, State::Sent);
                Ok(())
            }
            Some((false, false)) => Err((409, "not all of it fetched")),
            None => match self.outcomes.lock().unwrap().get(&(phone.to_string(), job)) {
                Some((true, _)) => Ok(()),
                _ => Err((404, "no such sending")),
            },
        }
    }

    /// The sending offered to the page of `phone` ended as `state` (told so), kept for a while as sent or not.
    fn close(&self, offered: &mut HashMap<String, Offer>, phone: &str, state: State) {
        let offer = offered.remove(phone).expect("offered");
        self.outcomes.lock().unwrap().insert((phone.to_string(), offer.job), (state == State::Sent, Instant::now()));
        self.changed.notify_all();
        offer.tell(state);
    }

    /// A piece of thing `at` of sending `job` offered to the page of `phone`: its bytes from `from`, `PIECE` at most.
    pub fn piece_of(&self, phone: &str, job: u64, at: usize, from: u64) -> Result<Vec<u8>, Refused> {
        use std::io::{Read, Seek, SeekFrom};
        /// The sending `job` offered to `phone`, not cancelled.
        fn going<'a>(offered: &'a mut HashMap<String, Offer>, phone: &str, job: u64) -> Result<&'a mut Offer, Refused> {
            let offer = offered.get_mut(phone).filter(|offer| offer.job == job).ok_or((404, "no such sending"))?;
            if offer.going.cancelled() { Err((410, "the sending was cancelled")) } else { Ok(offer) }
        }
        // (Read with nothing held: a slow drive, or a cloud, keeps no other phone waiting, nor a cancelling.)
        let sent = going(&mut self.offered.lock().unwrap(), phone, job)?.sent.get(at).cloned().ok_or((404, "no such file"))?;
        if from > sent.size {
            return Err((416, "beyond the file"));
        }
        let wanted = (sent.size - from).min(PIECE as u64) as usize;
        let read = || match (&sent.path, &sent.words) {
            (Some(path), _) => {
                let mut bytes = vec![0u8; wanted];
                let mut file = std::fs::File::open(path).map_err(|_| (500, "the file cannot be read"))?;
                if file.metadata().map_or(true, |now| now.len() != sent.size) {
                    return Err((500, "the file was changed"));
                }
                file.seek(SeekFrom::Start(from)).and_then(|_| file.read_exact(&mut bytes)).map_err(|_| (500, "the file cannot be read"))?;
                Ok(bytes)
            }
            (None, Some(words)) => Ok(words.as_bytes()[from as usize..from as usize + wanted].to_vec()),
            (None, None) => unreachable!("a file or words"),
        };
        going(&mut self.offered.lock().unwrap(), phone, job)?.reading += 1;
        let bytes = read();
        let mut offered = self.offered.lock().unwrap();
        let offer = going(&mut offered, phone, job)?;
        offer.reading -= 1;
        let bytes = bytes?;
        offer.moves(at, from, from + wanted as u64)?;
        if offer.progress.elapsed() >= PROGRESS_EVERY {
            offer.progress = Instant::now();
            offer.tell(State::Sending { done: offer.fetched.iter().sum(), of: offer.of() });
        }
        Ok(bytes)
    }

    /// The page of `phone` turned sending `job` down.
    pub fn refused(&self, phone: &str, job: u64) {
        let mut offered = self.offered.lock().unwrap();
        if offered.get(phone).is_some_and(|offer| offer.job == job) {
            self.close(&mut offered, phone, State::Refused);
        }
    }

    /// The sendings to pages and apps given up: cancelled (told so), or not fetched from for `WAITS` (failed: the page
    /// was closed, or its user did not take them), an app's not begun within `HELD_FOR`. And what pages' requests sent
    /// again are answered by, after as long.
    pub fn expire(&self) {
        self.answered.lock().unwrap().retain(|_, (answer, at)| answer.is_none() || at.elapsed() < WAITS);
        self.withdrawn.lock().unwrap().retain(|_, at| at.elapsed() < WAITS);
        self.finished.lock().unwrap().retain(|_, at| at.elapsed() < WAITS);
        self.outcomes.lock().unwrap().retain(|_, (_, at)| at.elapsed() < WAITS);
        let mut offered = self.offered.lock().unwrap();
        let over: Vec<String> = offered.iter().filter(|(_, offer)| offer.going.cancelled() || offer.waited_out()).map(|(phone, _)| phone.clone()).collect();
        for phone in over {
            let state = if offered[&phone].going.cancelled() { State::Cancelled } else { State::Failed { why: "the phone did not take it".into() } };
            self.close(&mut offered, &phone, state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nobody;

    impl Told for Nobody {
        fn ask(&self, _: &super::super::Asked) -> Option<super::super::Answer> {
            None
        }

        fn withdraw(&self) {}

        fn tell(&self, _: Event) {}

        fn question(&self, _: &Value, _: Duration) -> Result<Value, super::super::Unreplied> {
            Err(super::super::Unreplied::NoGlance)
        }
    }

    /// A page may fetch what it is offered over again, to its end however long that takes, but not again and again without
    /// anything new: then it is not served, and nothing of it holds this PC any longer.
    #[test]
    fn a_page_fetching_the_same_for_ever_is_given_up() {
        let now = Instant::now();
        let ago = now - WAITS - Duration::from_secs(1);
        let sent = || Sent { path: None, words: Some("abcdef".into()), name: "a.txt".into(), size: 6, kind: "text/plain" };
        let mut offer = Offer { job: 1, sent: vec![sent(), sent()], fetched: vec![0, 0], round: vec![0, 0], gained: ago, reading: 0, going: Arc::default(), told: Arc::new(Nobody), moved: ago, progress: now, begun: false, waits: WAITS };
        let late = |offer: &mut Offer| (offer.moved, offer.gained) = (ago, ago);
        offer.moves(0, 0, 3).unwrap();
        assert!(!offer.waited_out() && offer.gained > ago);
        offer.moves(0, 3, 6).unwrap();
        offer.moves(1, 0, 3).unwrap();
        // (Begun over, and gone on with, the second first.)
        offer.moves(1, 0, 3).unwrap();
        offer.moves(0, 0, 3).unwrap();
        late(&mut offer);
        offer.moves(0, 3, 6).unwrap();
        assert!(!offer.waited_out() && offer.gained == ago);
        // (A piece asked for again is served, and is nothing new.)
        late(&mut offer);
        offer.moves(0, 3, 6).unwrap();
        assert!(offer.waited_out());
        assert_eq!(offer.moves(0, 0, 3), Err((410, "the sending was cancelled")));
        assert!(offer.waited_out());
        // (What it never had is still fetched.)
        offer.moves(1, 3, 6).unwrap();
        assert!(!offer.waited_out() && offer.gained > ago);
        // (Things fetched in a piece each, begun over: each of them moves it, however long they take.)
        let mut offer = Offer { sent: vec![sent(), sent(), sent()], fetched: vec![6, 6, 0], round: vec![6, 6, 0], begun: true, gained: now, ..offer };
        for at in 0..2 {
            offer.moved = ago;
            offer.moves(at, 0, 6).unwrap();
            assert!(!offer.waited_out(), "{at}");
            offer.gained = ago;
        }
    }
}
