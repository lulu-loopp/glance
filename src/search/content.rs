//! What files hold, searched as it is asked: the text files and documents of this PC's own drives (as far as each is
//! listed) read through, the smallest first (the most files searched soonest: a few large ones, a dataset's, a log's,
//! may hold more than all the rest), on threads of their own at the background's priority, for files holding every
//! word typed. Nothing is kept of them: what is found is found again the next time it is asked. Each file found is
//! told with a line of it holding the words (all of them where one does), as it is found, and how far the reading is.
//! It may be stopped, and go on from where it was. Where Windows Search keeps what files hold, the files it finds the
//! words in are read first (see `windows_index`): it only puts them first, what is found is what Glance reads itself.
//!
//! Read: the files whose kinds are written as text (see `TEXT`), Office's and OpenDocument's documents, read by Glance
//! itself (see `documents`), and those Windows' own filters read (PDF, Office's older documents, RTF: see `filtered`),
//! in the user's own folders (none hidden, the system's, programs', caches' or builds': see `query::out_of_the_way`),
//! not kept in the cloud alone (reading one would fetch it). Text as it is written: by its byte-order mark (UTF-8,
//! UTF-16), else each line UTF-8 where it is that, else in the system's code page (GBK on Chinese Windows). A file with
//! nothing marking it UTF-16 that holds a zero byte early on is not text, and is not read on. A file that cannot be
//! read (held by another program, a document locked by a password or not as its kind is written) is counted as not
//! read.

use super::index::{flag, Stat};
use super::query::{out_of_the_way, Query};
use super::VOLUMES;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The kinds of file whose words are written as text (their extensions, folded).
pub const TEXT: &[&str] = &[
    "txt", "text", "md", "markdown", "mdx", "rst", "adoc", "org", "tex", "bib", "csv", "tsv", "log", "json", "jsonl", "ndjson", "ipynb", "xml", "yaml", "yml", "toml", "ini", "cfg", "conf",
    "config", "properties", "env", "reg", "inf", "srt", "ass", "ssa", "vtt", "lrc", "nfo", "html", "htm", "xhtml", "css", "scss", "sass", "less", "svg", "rs", "py", "pyw", "js", "mjs", "cjs",
    "ts", "tsx", "jsx", "vue", "svelte", "c", "h", "cpp", "cc", "cxx", "hpp", "hh", "hxx", "cs", "java", "kt", "kts", "go", "rb", "php", "swift", "m", "mm", "scala", "lua", "pl", "pm", "r",
    "dart", "sql", "sh", "bash", "zsh", "fish", "ps1", "psm1", "psd1", "bat", "cmd", "gradle", "cmake", "mk", "proto", "graphql", "gql", "sol", "zig", "nim", "hs", "ex", "exs", "erl",
    "clj", "fs", "fsx", "vb", "vbs", "asm", "s", "glsl", "hlsl", "wgsl", "shader", "lisp", "el", "vim", "diff", "patch", "csproj", "sln", "vcxproj", "xaml", "plist", "gitignore",
    "editorconfig",
];

/// How much of a file is read at once; how long a line is looked at before it is looked at in parts (a file of one
/// line, a megabyte and more); how far into a file a zero byte tells it is not text.
const PIECE: usize = 256 << 10;
const LINE_MOST: usize = 1 << 20;
const SNIFFED: usize = 8 << 10;
/// How often, at most, what is found and how far it is is told.
const TELL_EVERY: Duration = Duration::from_millis(100);
/// How many characters of a line are shown, and how many before the first word met where it is cut.
const SHOWN: usize = 160;
const BEFORE: usize = 24;

/// A file found holding the words: where it is, the line shown (where in the file it is; what it says, cut round the
/// words met; where they met it, as its characters, from and to) and its stat as its folder was last listed.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: PathBuf,
    pub at: Place,
    pub text: String,
    pub marks: Vec<(usize, usize)>,
    pub stat: Stat,
}

/// Where in a file what is shown of it is: a text file's line (its number, from 1), a presentation's slide (from 1, its
/// notes with it), a sheet's row (the sheet's name, the row's number from 1), or a document's paragraph (where the
/// document does not say which page it is on).
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Line(u64),
    Slide(u32),
    Row { sheet: String, row: u64 },
    Paragraph,
}

/// How a search goes: listing the files to read, reading them, stopped, or done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Listing,
    Reading,
    Stopped,
    Done,
}

/// How far a search is: how many files it found (see `Scan::hits_from`), how many bytes it read, of how many the files
/// to read hold, how many files it searched, of how many, and how many of those could not be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub found: usize,
    pub read: u64,
    pub whole: u64,
    pub searched: usize,
    pub files: usize,
    pub unread: usize,
    pub state: State,
}

/// What a search is asked to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    Go,
    Stop,
    End,
}

/// A search of what files hold (see `start`).
pub struct Scan {
    words: Vec<String>,
    /// What it found, in the order found, taken by what shows it as it comes (see `hits_from`).
    hits: Mutex<Vec<Hit>>,
    progress: Mutex<Progress>,
    want: Mutex<Want>,
    woken: Condvar,
    /// What is told as it changes (no more often than `TELL_EVERY`), and when it was last told, and whether anything
    /// changed since.
    told: Box<dyn Fn() + Send + Sync>,
    last: Mutex<(Instant, bool)>,
}

impl Scan {
    /// The words it looks for (case folded).
    pub fn words(&self) -> &[String] {
        &self.words
    }

    /// How far it is.
    pub fn progress(&self) -> Progress {
        self.progress.lock().unwrap().clone()
    }

    /// What it found after the first `from` it found (those taken before): only what is new is copied as it comes, so
    /// a search finding many files does not copy all it found each time it tells.
    pub fn hits_from(&self, from: usize) -> Vec<Hit> {
        self.hits.lock().unwrap().get(from..).map_or_else(Vec::new, <[Hit]>::to_vec)
    }

    /// Found `hit`.
    fn found(&self, hit: Hit) {
        self.hits.lock().unwrap().push(hit);
        self.set(|progress| progress.found += 1);
    }

    /// Whether it was ended (not waiting while it is stopped, as `going` does).
    fn ended(&self) -> bool {
        *self.want.lock().unwrap() == Want::End
    }

    /// Stopped where it is (to go on from there: see `go_on`).
    pub fn stop(&self) {
        self.ask(Want::Stop);
    }

    pub fn go_on(&self) {
        self.ask(Want::Go);
    }

    /// Ended for good: nothing more read.
    pub fn end(&self) {
        self.ask(Want::End);
    }

    fn ask(&self, want: Want) {
        let mut wanted = self.want.lock().unwrap();
        if *wanted != Want::End {
            *wanted = want;
        }
        self.woken.notify_all();
    }

    /// Whether it is to read on: waiting while it is stopped (told so), none once it is ended.
    fn going(&self) -> bool {
        let mut wanted = self.want.lock().unwrap();
        if *wanted == Want::Stop {
            self.set(|progress| progress.state = State::Stopped);
            self.tell(true);
            while *wanted == Want::Stop {
                wanted = self.woken.wait(wanted).unwrap();
            }
            if *wanted == Want::Go {
                self.set(|progress| progress.state = State::Reading);
                self.tell(true);
            }
        }
        *wanted == Want::Go
    }

    fn set(&self, change: impl FnOnce(&mut Progress)) {
        change(&mut self.progress.lock().unwrap());
        self.last.lock().unwrap().1 = true;
    }

    /// What changed told, now (`now`) or where it was last told `TELL_EVERY` ago.
    fn tell(&self, now: bool) {
        let mut last = self.last.lock().unwrap();
        if last.1 && (now || last.0.elapsed() >= TELL_EVERY) {
            *last = (Instant::now(), false);
            drop(last);
            (self.told)();
        }
    }
}

/// What files hold searched for the words `query` holds (see `Query::text_words`), the files of the kinds and in the
/// folders it asks for: `told` as it goes (on the search's own thread). None where it holds no words.
pub fn start(query: &Query, told: impl Fn() + Send + Sync + 'static) -> Option<Arc<Scan>> {
    // (Folded as what files hold is: see `folded_char`.)
    let words: Vec<String> = query.text_words().iter().map(|word| word.chars().flat_map(folded_char).collect()).collect();
    if words.is_empty() {
        return None;
    }
    let scan = Arc::new(Scan {
        words,
        hits: Mutex::new(Vec::new()),
        progress: Mutex::new(Progress::default()),
        want: Mutex::new(Want::Go),
        woken: Condvar::new(),
        told: Box::new(told),
        last: Mutex::new((Instant::now(), false)),
    });
    let query = query.clone();
    let searching = scan.clone();
    std::thread::Builder::new().name("glance: content search".into()).spawn(move || run(&searching, &query)).ok()?;
    Some(scan)
}

/// A search that reads nothing, as far as `progress` says (for pictures of what it shows).
#[cfg(test)]
pub fn pretend(words: &[&str], hits: Vec<Hit>, progress: Progress) -> Arc<Scan> {
    Arc::new(Scan {
        words: words.iter().map(|word| word.to_string()).collect(),
        hits: Mutex::new(hits),
        progress: Mutex::new(progress),
        want: Mutex::new(Want::End),
        woken: Condvar::new(),
        told: Box::new(|| {}),
        last: Mutex::new((Instant::now(), false)),
    })
}

/// The search: at the background's priority (the disk and the processors left to what the user does), its files
/// listed (those Windows Search finds the words in first, where it answers within `INDEX_WAIT`), then read through.
/// Ended meanwhile, it goes no further.
fn run(scan: &Scan, query: &Query) {
    background();
    let indexed = ask_index(&scan.words);
    let Some(mut files) = to_read(query, &|| scan.ended()) else { return };
    if let Some(answered) = indexed {
        let since = Instant::now();
        loop {
            if scan.ended() {
                return;
            }
            match answered.recv_timeout(Duration::from_millis(100)) {
                Ok(Some(holding)) => {
                    files.sort_by_cached_key(|(path, ..)| !holding.contains(&path.to_string_lossy().to_lowercase()));
                    break;
                }
                Ok(None) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if since.elapsed() >= INDEX_WAIT => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
    scan.set(|progress| {
        progress.files = files.len();
        progress.whole = files.iter().map(|(_, stat, _)| stat.size).sum();
        progress.state = State::Reading;
    });
    scan.tell(true);
    // (Read on several threads at once: a file is opened, and looked at by what guards the PC, far longer than a small
    // one takes to read, and several are opened together as fast as one.)
    let next = std::sync::atomic::AtomicUsize::new(0);
    let files = &files;
    let next = &next;
    // (Whether it was ended as it read.)
    let reader = move || -> bool {
        background();
        let mut piece = vec![0u8; PIECE];
        // (Windows' filters, where this reader has had a file read by them, in a process of their own.)
        let mut filters = None;
        loop {
            let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some((path, stat, how)) = files.get(at) else { return false };
            if !scan.going() {
                return true;
            }
            let read = |bytes: usize| scan.set(|progress| progress.read += bytes as u64);
            let found = match how {
                How::Text => searched(scan, path, &mut piece),
                How::Zipped(made) => super::documents::searched(path, *made, &mut Words::new(&scan.words), &mut piece, &|| scan.going(), &read),
                How::Filtered => super::filtered::searched(&mut filters, path, stat.size, &scan.words, &|| scan.going(), &read),
            };
            match found {
                Searched::Met(place, text) => {
                    let (text, marks) = shown(&text, &scan.words);
                    scan.found(Hit { path: path.clone(), at: place, text, marks, stat: *stat });
                }
                Searched::Not => {}
                Searched::Unread => scan.set(|progress| progress.unread += 1),
                Searched::Ended => return true,
            }
            scan.set(|progress| progress.searched += 1);
            scan.tell(false);
        }
    };
    let ended = std::thread::scope(|scope| {
        // (As many as Windows lets be made: none, and this thread reads them all.)
        let readers: Vec<_> = (0..READERS).filter_map(|_| std::thread::Builder::new().name("glance: content search reading".into()).spawn_scoped(scope, reader).ok()).collect();
        if readers.is_empty() {
            return reader();
        }
        readers.into_iter().map(|reader| reader.join().unwrap_or(true)).fold(false, |ended, one| ended || one)
    });
    if !ended {
        scan.set(|progress| progress.state = State::Done);
        scan.tell(true);
    }
}

/// How long the files Windows Search finds the words in are waited for, before the files are read in their own order.
const INDEX_WAIT: Duration = Duration::from_secs(5);

/// Whether Windows Search is being asked: one asking that does not answer (its service hung) is not asked again
/// beside it, each search leaving one more waiting.
static INDEX_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Windows Search asked, on a thread of its own, which files hold `words` (see `windows_index`): what it answers comes
/// by what is given back. None where it is being asked already.
fn ask_index(words: &[String]) -> Option<std::sync::mpsc::Receiver<Option<std::collections::HashSet<String>>>> {
    use std::sync::atomic::Ordering;
    if INDEX_ASKED.swap(true, Ordering::SeqCst) {
        return None;
    }
    let (answer, answered) = std::sync::mpsc::channel();
    let words = words.to_vec();
    let asking = std::thread::Builder::new().name("glance: content search's index".into()).spawn(move || {
        let holding = super::windows_index::holding(&words);
        INDEX_ASKED.store(false, Ordering::SeqCst);
        let _ = answer.send(holding);
    });
    if asking.is_err() {
        INDEX_ASKED.store(false, Ordering::SeqCst);
        return None;
    }
    Some(answered)
}

/// How many files are read at once.
const READERS: usize = 4;

/// This thread at the background's priority: the disk and the processors left to what the user does.
pub(super) fn background() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
}

/// How a file is read: as text, as the zipped XML its kind is (see `documents`), or by Windows' filters (see
/// `filtered`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Text,
    Zipped(super::documents::Made),
    Filtered,
}

/// How a file of `kind` (its extension, folded) is read, where it is one read.
fn how(kind: &str) -> Option<How> {
    if TEXT.contains(&kind) {
        Some(How::Text)
    } else if let Some(made) = super::documents::made(kind) {
        Some(How::Zipped(made))
    } else {
        super::filtered::KINDS.contains(&kind).then_some(How::Filtered)
    }
}

/// The files to read for `query`, on every drive on this PC's disks, as far as each is listed: the smallest first, of
/// two as large the newest. None where it is `ended` as they are listed.
fn to_read(query: &Query, ended: &dyn Fn() -> bool) -> Option<Vec<(PathBuf, Stat, How)>> {
    let volumes = VOLUMES.lock().unwrap().clone();
    let mut files = Vec::new();
    for volume in volumes.iter().filter(|volume| volume.drive.backing == crate::drives::Backing::Disk) {
        let index = volume.index.read().unwrap();
        let mut away: HashMap<u32, bool> = HashMap::new();
        for place in 1..index.len() {
            if place % 4096 == 0 && ended() {
                return None;
            }
            let entry = index.entry(place);
            if !entry.alive() || entry.folder() || entry.flags & (flag::HIDDEN | flag::SYSTEM | flag::CLOUD | flag::LINK) != 0 {
                continue;
            }
            let Some(how) = query.lets_file(&index, place, how) else { continue };
            if out_of_the_way(&index, entry.parent, &mut away) {
                continue;
            }
            if let Some(path) = index.path(place, &volume.drive.path) {
                files.push((path, index.stat(place), how));
            }
        }
    }
    files.sort_by(|a, b| a.1.size.cmp(&b.1.size).then(b.1.written.cmp(&a.1.written)));
    Some(files)
}

/// What reading a file came to: the line of it shown (where it is, its words), where it holds every word; not; it
/// could not be read; or the search ended as it was read.
#[derive(Debug, PartialEq)]
pub(super) enum Searched {
    Met(Place, String),
    Not,
    Unread,
    Ended,
}

/// How a file's words are written: as bytes (UTF-8, else the system's code page, each line as it is), or UTF-16.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Written {
    Bytes,
    Wide { big: bool },
}

impl Written {
    /// How many bytes each of its units is.
    fn unit(self) -> usize {
        match self {
            Written::Bytes => 1,
            Written::Wide { .. } => 2,
        }
    }
}

/// The text file at `path` read for `scan`'s words.
fn searched(scan: &Scan, path: &Path, piece: &mut [u8]) -> Searched {
    let Ok(file) = std::fs::File::open(path) else { return Searched::Unread };
    let mut lines = Lines::new(&scan.words);
    let read = lines.read(file, piece, || scan.going(), |bytes| scan.set(|progress| progress.read += bytes as u64));
    scan.tell(false);
    read
}

/// What a file says looked at for words, a line (or a paragraph, a row) at a time: which of the words have been met,
/// and the first line holding any of them.
pub(super) struct Words<'a> {
    words: &'a [String],
    met: Vec<bool>,
    first: Option<(Place, String)>,
    folded: String,
}

impl<'a> Words<'a> {
    pub(super) fn new(words: &'a [String]) -> Self {
        Words { words, met: vec![false; words.len()], first: None, folded: String::new() }
    }

    /// The line `text`, at `at`, looked at: where it holds every word, what reading comes to.
    pub(super) fn looked(&mut self, text: &str, at: &Place) -> Option<Searched> {
        folded_into(&mut self.folded, text);
        let mut any = false;
        let mut all = true;
        for (word, met) in self.words.iter().zip(&mut self.met) {
            if self.folded.contains(word.as_str()) {
                *met = true;
                any = true;
            } else {
                all = false;
            }
        }
        if all {
            return Some(Searched::Met(at.clone(), text.to_string()));
        }
        if any && self.first.is_none() {
            self.first = Some((at.clone(), text.to_string()));
        }
        None
    }

    /// What reading came to, the file read through: where its lines held all the words between them, the first
    /// holding one.
    pub(super) fn ended(&mut self) -> Searched {
        match self.first.take() {
            Some((at, text)) if self.met.iter().all(|&met| met) => Searched::Met(at, text),
            _ => Searched::Not,
        }
    }

    /// How many characters the longest word is.
    pub(super) fn longest(&self) -> usize {
        self.words.iter().map(|word| word.chars().count()).max().unwrap_or(0)
    }
}

/// What a document says gathered a paragraph (or a row) at a time, to be looked at for words (see `Words`): one longer
/// than `LINE_MOST` looked at in parts, each holding the end of the one before, as long as a word, so a word cut in two
/// is met.
pub(super) struct Gathered<'w, 'a> {
    pub(super) words: &'w mut Words<'a>,
    text: String,
}

impl<'w, 'a> Gathered<'w, 'a> {
    pub(super) fn new(words: &'w mut Words<'a>) -> Self {
        Gathered { words, text: String::new() }
    }

    /// `text` added to the paragraph `at` is in: however long it is, held no more than `LINE_MOST` at a time.
    pub(super) fn add(&mut self, text: &str, at: &Place) -> Option<Searched> {
        let mut rest = text;
        while !rest.is_empty() {
            let mut cut = (LINE_MOST + 1).saturating_sub(self.text.len()).clamp(1, rest.len());
            while !rest.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.push_str(&rest[..cut]);
            rest = &rest[cut..];
            if self.text.len() > LINE_MOST {
                let met = self.words.looked(&self.text, at);
                let keep = self.text.char_indices().rev().nth(self.words.longest().saturating_sub(1)).map_or(0, |(at, _)| at);
                self.text.drain(..keep);
                if met.is_some() {
                    return met;
                }
            }
        }
        None
    }

    pub(super) fn add_char(&mut self, char: char, at: &Place) -> Option<Searched> {
        self.add(char.encode_utf8(&mut [0; 4]), at)
    }

    /// Whether the paragraph holds nothing so far.
    pub(super) fn fresh(&self) -> bool {
        self.text.is_empty()
    }

    /// The character the paragraph so far ends with.
    pub(super) fn last(&self) -> Option<char> {
        self.text.chars().next_back()
    }

    /// The paragraph `at` is in ended: looked at, where it holds anything.
    pub(super) fn ended(&mut self, at: &Place) -> Option<Searched> {
        let met = if self.text.trim().is_empty() { None } else { self.words.looked(&self.text, at) };
        self.text.clear();
        met
    }
}

/// A text file's lines looked at for words, as it is read.
struct Lines<'a> {
    words: Words<'a>,
    number: u64,
}

impl<'a> Lines<'a> {
    fn new(words: &'a [String]) -> Self {
        Lines { words: Words::new(words), number: 1 }
    }

    /// What `from` holds, read through in pieces (`going` asked before each, `read` told how many bytes each was):
    /// the first line holding every word, else, where the words are all met in it, the first line holding one of them.
    fn read(&mut self, mut from: impl Read, piece: &mut [u8], going: impl Fn() -> bool, read: impl Fn(usize)) -> Searched {
        let mut held: Vec<u8> = Vec::new();
        let mut written = None;
        loop {
            if !going() {
                return Searched::Ended;
            }
            let n = match from.read(piece) {
                Ok(0) => break,
                Ok(n) => n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Searched::Unread,
            };
            read(n);
            held.extend_from_slice(&piece[..n]);
            // (How it is written told by its start: its mark taken away.)
            let written = match written {
                Some(written) => written,
                None if held.len() < 4 && n > 0 => continue,
                None => {
                    let (found, mark) = sniffed(&held);
                    let Some(found) = found else { return Searched::Not };
                    held.drain(..mark);
                    *written.insert(found)
                }
            };
            let mut start = 0;
            while let Some(end) = line_end(&held, start, written) {
                if let Some(met) = self.line(&held[start..end], written, false) {
                    return met;
                }
                self.number += 1;
                start = end + written.unit();
            }
            held.drain(..start);
            // A line too long to hold looked at so far, as much of its end as a word may be long kept to be looked at
            // with what follows: a word cut in two is met.
            if held.len() > LINE_MOST {
                if let Some(met) = self.line(&held, written, true) {
                    return met;
                }
                let keep = kept_end(&held, written, self.words.longest());
                held.drain(..held.len() - keep);
            }
        }
        if written.is_none() {
            let (found, mark) = sniffed(&held);
            let Some(found) = found else { return Searched::Not };
            held.drain(..mark);
            written = Some(found);
        }
        if !held.is_empty() {
            if let Some(met) = self.line(&held, written.unwrap_or(Written::Bytes), false) {
                return met;
            }
        }
        self.words.ended()
    }

    /// The line `bytes` (its end of line left out, or a part of a long one, `cut` where what follows it is to come)
    /// looked at: where it holds every word, what reading comes to.
    fn line(&mut self, bytes: &[u8], written: Written, cut: bool) -> Option<Searched> {
        let text = decoded(bytes, written, cut);
        let text = text.strip_suffix('\r').unwrap_or(&text);
        self.words.looked(text, &Place::Line(self.number))
    }
}

/// How what a file begins with (`start`) tells it is written, and how many bytes of its mark there are; none where it
/// is not text (a zero byte early on, nothing marking it UTF-16).
fn sniffed(start: &[u8]) -> (Option<Written>, usize) {
    match start {
        [0xEF, 0xBB, 0xBF, ..] => (Some(Written::Bytes), 3),
        [0xFF, 0xFE, ..] => (Some(Written::Wide { big: false }), 2),
        [0xFE, 0xFF, ..] => (Some(Written::Wide { big: true }), 2),
        _ if start[..start.len().min(SNIFFED)].contains(&0) => (None, 0),
        _ => (Some(Written::Bytes), 0),
    }
}

/// Where the line starting at `start` of `held` ends (its line feed's place), where it does in it.
fn line_end(held: &[u8], start: usize, written: Written) -> Option<usize> {
    match written {
        Written::Bytes => held[start..].iter().position(|&b| b == b'\n').map(|at| start + at),
        Written::Wide { big } => {
            let feed: [u8; 2] = if big { [0, b'\n'] } else { [b'\n', 0] };
            held[start..].chunks_exact(2).position(|unit| unit == feed).map(|at| start + 2 * at)
        }
    }
}

/// How many bytes of the end of `held` (part of a long line) to keep, to hold the start of any word of up to `chars`
/// characters cut there: whole characters (a UTF-8 one's start; four bytes each, as long as one may be).
fn kept_end(held: &[u8], written: Written, chars: usize) -> usize {
    let mut keep = (chars * 4).min(held.len());
    if written == Written::Bytes {
        // (From a character's start: not within one of UTF-8's, which has no more than three bytes after its first. Bytes
        // that are not UTF-8 are not walked through further.)
        let most = (keep + 3).min(held.len());
        while keep < most && (held[held.len() - keep] & 0xC0) == 0x80 {
            keep += 1;
        }
    }
    keep - keep % written.unit()
}

/// A line's bytes as text, as they are written: UTF-8 where they are that, else in the system's code page, UTF-16. A
/// part of a long line (`cut`) may end within a character of UTF-8: what is whole of it.
fn decoded(bytes: &[u8], written: Written, cut: bool) -> std::borrow::Cow<'_, str> {
    match written {
        Written::Bytes => match std::str::from_utf8(bytes) {
            Ok(text) => std::borrow::Cow::Borrowed(text),
            Err(error) if cut && error.error_len().is_none() => std::borrow::Cow::Borrowed(std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default()),
            Err(_) => std::borrow::Cow::Owned(ansi(bytes)),
        },
        Written::Wide { big } => {
            let units: Vec<u16> = bytes.chunks_exact(2).map(|pair| if big { u16::from_be_bytes([pair[0], pair[1]]) } else { u16::from_le_bytes([pair[0], pair[1]]) }).collect();
            std::borrow::Cow::Owned(String::from_utf16_lossy(&units))
        }
    }
}

/// Bytes in the system's code page (ANSI) as text.
fn ansi(bytes: &[u8]) -> String {
    use windows::Win32::Globalization::{MultiByteToWideChar, CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};
    let length = unsafe { MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None) };
    let mut wide = vec![0u16; length.max(0) as usize];
    unsafe { MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut wide)) };
    String::from_utf16_lossy(&wide)
}

/// `text` folded into `folded`, as the words looked for are (see `start`).
fn folded_into(folded: &mut String, text: &str) {
    folded.clear();
    if text.is_ascii() {
        folded.push_str(text);
        folded.make_ascii_lowercase();
    } else {
        folded.extend(text.chars().flat_map(folded_char));
    }
}

/// A character of what files hold, or of the words looked for, folded: its case (as words typed are: see `Query::read`),
/// a radical written alone the ideograph it stands for (see `radicals`), and Greek's final sigma the sigma it is (the
/// words typed are folded whole, a word's last Σ folded to ς, each character of a file alone, to σ).
fn folded_char(char: char) -> impl Iterator<Item = char> {
    super::radicals::unified(char).to_lowercase().map(|char| if char == 'ς' { 'σ' } else { char })
}

/// A line found as it is shown: its spaces round it taken away, cut to `SHOWN` characters round the first word met in
/// it (`…` where it is cut), and where each word meets what is shown of it, as its characters. The line is folded as
/// the words were, each folded character told which of the line's it came from, so a character folding to more than
/// one (İ) still lines up. Only what is shown is looked through for its marks.
fn shown(line: &str, words: &[String]) -> (String, Vec<(usize, usize)>) {
    let line = line.trim();
    let mut folded = String::with_capacity(line.len());
    // (Of each byte folded, the line's character it came from, and of each of the line's characters, where its folding
    // starts. Each ends with the line's end.)
    let mut came_from: Vec<usize> = Vec::with_capacity(line.len() + 1);
    let mut starts: Vec<usize> = Vec::with_capacity(line.len() + 1);
    for (at, char) in line.chars().enumerate() {
        starts.push(folded.len());
        folded.extend(folded_char(char));
        came_from.resize(folded.len(), at);
    }
    let count = starts.len();
    starts.push(folded.len());
    came_from.push(count);
    let mut words: Vec<&str> = words.iter().map(String::as_str).filter(|word| !word.is_empty()).collect();
    words.sort_unstable();
    words.dedup();
    let first = words.iter().filter_map(|word| folded.find(word)).min().map_or(0, |at| came_from[at]);
    // (From a little before the first word, however near the line's end it is: a row shows the start of what is shown,
    // and the word is in it.)
    let from = if count <= SHOWN { 0 } else { first.saturating_sub(BEFORE) };
    let to = (from + SHOWN).min(count);
    let mut text: String = line.chars().skip(from).take(to - from).collect();
    let shift = usize::from(from > 0);
    if from > 0 {
        text.insert(0, '…');
    }
    if to < count {
        text.push('…');
    }
    let (start, end) = (starts[from], starts[to]);
    let mut marks: Vec<(usize, usize)> = words
        .iter()
        .flat_map(|word| folded[start..end].match_indices(word).map(move |(at, word)| (start + at, start + at + word.len())))
        .map(|(a, b)| (came_from[a] - from + shift, came_from[b - 1] + 1 - from + shift))
        .collect();
    marks.sort_unstable();
    (text, marks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8], words: &[&str]) -> Searched {
        let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        Lines::new(&words).read(bytes, &mut vec![0u8; PIECE], || true, |_| {})
    }

    fn wide(text: &str, big: bool) -> Vec<u8> {
        let mut bytes = if big { vec![0xFE, 0xFF] } else { vec![0xFF, 0xFE] };
        for unit in text.encode_utf16() {
            bytes.extend(if big { unit.to_be_bytes() } else { unit.to_le_bytes() });
        }
        bytes
    }

    /// The line shown is the first holding every word; where none holds them all, the first holding one, so long as
    /// all are met in the file; a file not holding one of them is not found. In any case.
    #[test]
    fn a_file_is_found_by_the_first_line_holding_its_words() {
        let text = "第一行\r\n讨论下一年度预算的分配\r\n年度预算 Draft 2027\n";
        assert_eq!(read(text.as_bytes(), &["年度预算", "draft"]), Searched::Met(Place::Line(3), "年度预算 Draft 2027".into()));
        assert_eq!(read(text.as_bytes(), &["年度预算"]), Searched::Met(Place::Line(2), "讨论下一年度预算的分配".into()));
        assert_eq!(read("budget here\nand 2027 there".as_bytes(), &["2027", "budget"]), Searched::Met(Place::Line(1), "budget here".into()));
        assert_eq!(read(text.as_bytes(), &["年度预算", "决算"]), Searched::Not);
        // (Its last line, with no end of line.)
        assert_eq!(read(b"a\nb\nlast words", &["words"]), Searched::Met(Place::Line(3), "last words".into()));
    }

    /// Words as each file writes them: UTF-8 with its mark or not, UTF-16 either way round, the system's code page
    /// (GBK here); a file holding zero bytes, unmarked, is not text.
    #[test]
    fn words_are_read_as_each_file_writes_them() {
        assert_eq!(read("\u{FEFF}预算\n".as_bytes(), &["预算"]), Searched::Met(Place::Line(1), "预算".into()));
        assert_eq!(read(&wide("一\r\n年度预算\r\n", false), &["预算"]), Searched::Met(Place::Line(2), "年度预算".into()));
        assert_eq!(read(&wide("一\n年度预算", true), &["预算"]), Searched::Met(Place::Line(2), "年度预算".into()));
        if unsafe { windows::Win32::Globalization::GetACP() } == 936 {
            // "预算" in GBK.
            assert_eq!(read(&[b'x', b'\n', 0xD4, 0xA4, 0xCB, 0xE3, b'\n'], &["预算"]), Searched::Met(Place::Line(2), "预算".into()));
        }
        assert_eq!(read(b"MZ\x90\x00\x03\x00 budget", &["budget"]), Searched::Not);
    }

    /// A line longer than is held at once (a file of one line) is looked at in parts, and a word cut between two is
    /// met.
    #[test]
    fn a_word_across_a_long_line_s_parts_is_met() {
        for cut in [0, 1, 2, 3, 5] {
            let mut text = "x".repeat(LINE_MOST + PIECE - cut);
            text.push_str("年度预算 end");
            match read(text.as_bytes(), &["年度预算"]) {
                Searched::Met(Place::Line(1), _) => {}
                other => panic!("cut {cut}: {other:?}"),
            }
        }
    }

    /// What this PC's files hold searched (by hand: every drive listed first, as on a PC Glance never ran on), for the
    /// words in `GLANCE_TEST_WORDS`: every two seconds how far it is, then how long it took and the first it found.
    #[cfg(feature = "studio")]
    #[test]
    #[ignore = "lists every drive of this PC and reads its text files"]
    fn searches_what_this_pcs_files_hold() {
        crate::pictured(crate::metrics::Sampler::new().info.clone(), Vec::new());
        let words = std::env::var("GLANCE_TEST_WORDS").unwrap_or_else(|_| "年度预算".into());
        crate::search::asked();
        while !crate::search::listed().0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        let begun = Instant::now();
        let scan = start(&Query::read(&words), || {}).expect("words");
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let progress = scan.progress();
            println!("{:6.1} s  {:?}  {} of {} files  {:.0} of {:.0} MB  {} found  {} unread", begun.elapsed().as_secs_f64(), progress.state, progress.searched, progress.files, progress.read as f64 / 1e6, progress.whole as f64 / 1e6, progress.found, progress.unread);
            if progress.state == State::Done {
                for hit in scan.hits_from(0).iter().take(12) {
                    println!("  {} : {:?} : {}", hit.path.display(), hit.at, hit.text);
                }
                break;
            }
        }
    }

    /// A long line is shown round the words met, marked where they are.
    #[test]
    fn a_line_is_shown_round_its_words() {
        let (text, marks) = shown("  # 2027 年度预算（草案）  ", &["年度预算".into()]);
        assert_eq!(text, "# 2027 年度预算（草案）");
        assert_eq!(marks, [(7, 11)]);
        let long = format!("{}Budget{}", "a".repeat(300), "b".repeat(300));
        let (text, marks) = shown(&long, &["budget".into()]);
        assert!(text.starts_with('…') && text.ends_with('…'));
        assert_eq!(text.chars().count(), SHOWN + 2);
        assert_eq!(marks, [(BEFORE + 1, BEFORE + 7)]);
        assert_eq!(&text.chars().skip(BEFORE + 1).take(6).collect::<String>(), "Budget");
    }

    /// A word near the end of a long line is shown a little after the start of what is shown, as one in its middle is.
    #[test]
    fn a_word_near_a_long_lines_end_is_shown_near_its_start() {
        let line = format!("{}预算 draft", "<p>x</p>".repeat(40));
        let (text, marks) = shown(&line, &["预算".into()]);
        assert!(text.starts_with('…') && !text.ends_with('…'), "{text}");
        assert_eq!(marks, [(BEFORE + 1, BEFORE + 3)]);
    }

    /// A character folding to two (İ to i and a dot) before the words neither hides them from what is shown nor puts
    /// their marks out of line.
    #[test]
    fn a_line_folding_longer_is_shown_round_its_words() {
        let line = format!("İ{}Budget", "a".repeat(300));
        let (text, marks) = shown(&line, &["budget".into()]);
        assert!(text.contains("Budget"), "{text}");
        let (start, end) = marks[0];
        assert_eq!(text.chars().skip(start).take(end - start).collect::<String>(), "Budget");
        let (text, marks) = shown("İstanbul budget", &["budget".into(), "i̇stanbul".into()]);
        assert_eq!(marks, [(0, 8), (9, 15)], "{text}");
    }

    /// Words typed many times over, against a line made of them, mark only what is shown, each once: the marks are no
    /// more than the characters shown.
    #[test]
    fn a_word_typed_many_times_marks_what_is_shown_once() {
        let words: Vec<String> = std::iter::repeat_n("a".to_string(), 130).collect();
        let (text, marks) = shown(&"a".repeat(1 << 20), &words);
        assert_eq!(text.chars().count(), SHOWN + 1);
        assert_eq!(marks.len(), SHOWN);
    }

    /// Bytes that are not UTF-8 in a line far too long to hold (every one of them a continuation's) are kept no more
    /// than a word's length at a time, and a whole line ending in the system's code page's character is read as that.
    #[test]
    fn bytes_not_utf8_are_held_no_longer_than_a_word() {
        assert!(kept_end(&vec![0x80; 4 << 20], Written::Bytes, 3) <= 3 * 4 + 3);
        assert_eq!(read(&vec![0x80; 3 << 20], &["xyz"]), Searched::Not);
        assert_eq!(decoded(b"caf\xE9", Written::Bytes, false), ansi(b"caf\xE9"));
        assert_eq!(decoded("café".as_bytes(), Written::Bytes, true), "café");
        assert_eq!(decoded(&"café".as_bytes()[..4], Written::Bytes, true), "caf");
    }

    /// A document whose ideographs are written as the radicals they look like (as some programs writing PDFs do) is
    /// found by the words typed, and they are marked in its line.
    #[test]
    fn ideographs_written_as_radicals_are_met() {
        assert_eq!(read("研发部\u{2ED4}占比 \u{2F17}五".as_bytes(), &["部门", "十五"]), Searched::Met(Place::Line(1), "研发部\u{2ED4}占比 \u{2F17}五".into()));
        let (_, marks) = shown("研发部\u{2ED4}占比", &["部门".into()]);
        assert_eq!(marks, [(2, 4)]);
    }

    /// Greek in capitals, typed as it is written, is met (its final sigma folded as any other).
    #[test]
    fn greek_typed_in_capitals_is_met() {
        let query = Query::read("ΟΣ");
        let words: Vec<String> = query.text_words().iter().map(|word| word.chars().flat_map(folded_char).collect()).collect();
        assert_eq!(Lines::new(&words).read("ΟΣ".as_bytes(), &mut vec![0u8; PIECE], || true, |_| {}), Searched::Met(Place::Line(1), "ΟΣ".into()));
    }

    /// A paragraph added to all at once, far longer than a line is held, is looked at in parts: its words are met.
    #[test]
    fn a_paragraph_added_at_once_is_looked_at_in_parts() {
        let words = vec!["needle".to_string()];
        let mut found = Words::new(&words);
        let mut gathered = Gathered::new(&mut found);
        let text = format!("{}needle{}", "x".repeat(3 << 20), "y".repeat(10));
        assert_eq!(gathered.add(&text, &Place::Paragraph), None);
        assert!(gathered.text.len() <= LINE_MOST + 6 * 4);
        assert!(matches!(gathered.ended(&Place::Paragraph), Some(Searched::Met(..))));
        // (Met within the parts looked at as it is added, the word cut where a part ends.)
        let text = format!("{}needle{}", "x".repeat(LINE_MOST - 3), "y".repeat(3 << 20));
        let mut found = Words::new(&words);
        assert!(matches!(Gathered::new(&mut found).add(&text, &Place::Paragraph), Some(Searched::Met(..))));
    }
}
