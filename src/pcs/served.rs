//! What this PC's Glance answers for a paired PC searching it (see `docs/multi-pc.md`, step 2): a search of its index,
//! and what quick look shows of one of its files (what its disk organizer is shown: see `disk`). The helper asks (a `question` over the nearby pipes), having
//! checked the PC asking and the path; Glance answers with a `reply`, one search and one look at a time, each on a
//! thread of its own (what a paired PC asks never holds this PC's own search or looks).
//!
//! Glance elevated answers none of that: its index and its pictures may hold what this PC's user may not read. Its
//! sound it answers (see `sound`) as it runs: it holds nothing of the user's files.

use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::search::{Only, Order, Query};

/// The most hits a search answers with, the most words a look tells, the most its picture may be (bytes), and how
/// large a side it may have at most (px).
const MOST_HITS: usize = 60;
const MOST_WORDS: usize = 64 << 10;
const MOST_PICTURE: usize = 2 << 20;
const MOST_SIDE: u64 = 1600;

/// A question the helper asked (`id`), answered within `until` or not at all (the helper lets go of it then).
pub(super) struct Asked {
    pub id: u64,
    pub question: Value,
    pub until: Instant,
}

/// Questions of a kind, one worked on at a time: the newest waiting, an older one waiting replied `busy` as it is
/// replaced.
pub(super) struct Queue {
    waiting: Mutex<Option<Asked>>,
    came: Condvar,
}

impl Queue {
    pub const fn new() -> Queue {
        Queue { waiting: Mutex::new(None), came: Condvar::new() }
    }

    pub fn put(&self, asked: Asked) {
        if let Some(older) = self.waiting.lock().unwrap().replace(asked) {
            reply(older.id, &json!({ "refused": "busy" }));
        }
        self.came.notify_one();
    }

    pub fn take(&self) -> Asked {
        let mut waiting = self.waiting.lock().unwrap();
        loop {
            if let Some(asked) = waiting.take() {
                return asked;
            }
            waiting = self.came.wait(waiting).unwrap();
        }
    }

    /// The question waiting, or the next to come by `until`: none came by then.
    pub fn take_until(&self, until: Instant) -> Option<Asked> {
        let mut waiting = self.waiting.lock().unwrap();
        loop {
            if let Some(asked) = waiting.take() {
                return Some(asked);
            }
            let left = until.checked_duration_since(Instant::now())?;
            waiting = self.came.wait_timeout(waiting, left).unwrap().0;
        }
    }
}

static SEARCHES: Queue = Queue::new();
static LOOKS: Queue = Queue::new();

/// The threads answering, started once a question first comes.
static STARTED: std::sync::Once = std::sync::Once::new();

/// The helper's question `id` (`question`, `within` it lets go of it): answered.
pub fn asked(id: u64, question: Value, within: Duration) {
    // (Its sound read or set at once: what is read is kept, and setting it is a call that does not wait.)
    if let Some(asked) = question.get("sound") {
        return reply(id, &super::sound::served(asked));
    }
    if let Some(set) = question.get("sound_set") {
        return reply(id, &sound_set(set, question["pc"].as_str().unwrap_or_default(), within, crate::phone::control_allowed(), &super::listed()));
    }
    // (Its history as it runs: readings and programs' names, nothing of the user's files.)
    if question.get("history").is_some() {
        return super::history::asked(id, question, within);
    }
    if crate::elevation::is_elevated() {
        return reply(id, &json!({ "refused": "elevated" }));
    }
    if let Some(refused) = index_refused(&question, crate::search::on()) {
        return reply(id, &refused);
    }
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("glance: searched by a paired PC".into()).spawn(|| loop {
            let asked = SEARCHES.take();
            let answer = searched(&asked.question["search"], asked.until);
            reply(asked.id, &answer);
        });
        let _ = std::thread::Builder::new().name("glance: looked at by a paired PC".into()).spawn(|| {
            // (The shell's picture makers expect a single-threaded apartment.)
            let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
            loop {
                let asked = LOOKS.take();
                let answer = looked(&asked.question["look"]);
                reply(asked.id, &answer);
            }
        });
    });
    let asked = Asked { id, until: Instant::now() + within, question };
    if asked.question.get("search").is_some() {
        SEARCHES.put(asked);
    } else if asked.question.get("look").is_some() {
        LOOKS.put(asked);
    } else if asked.question.get("disk").is_some() {
        super::disk::asked(asked.id, asked.question, within);
    } else {
        reply(id, &json!({ "refused": "not understood" }));
    }
}

/// What `question` is refused while the file index is not `on` (see `search::on`): a search, or a look at a drive,
/// which this PC's index answers (none of it listed or kept current while it is off).
fn index_refused(question: &Value, on: bool) -> Option<Value> {
    let indexed = question.get("search").is_some() || question.get("disk").is_some();
    (indexed && !on).then(|| json!({ "refused": "index off" }))
}

/// The sound `set` as the PC of fingerprint `pc` asks, with `within` left of the time the helper waits: done only where
/// that PC may still control this one as its turn comes, remote control `allowed` and as `paired` says (remote control
/// turned off, its switch turned off, or it unpaired, while the question waited, refused), and while the helper waits
/// for it (after it gave up, nothing is done).
fn sound_set(set: &Value, pc: &str, within: Duration, allowed: bool, paired: &[super::Paired]) -> Value {
    if within.is_zero() {
        return json!({ "refused": "late" });
    }
    if !allowed || !paired.iter().any(|paired| paired.fingerprint.eq_ignore_ascii_case(pc) && paired.view_me && paired.control_me) {
        return json!({ "refused": "not allowed" });
    }
    super::sound::set_here(set)
}

/// Now, as ms since 1970 (as the helper tells when it lets go of a question).
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

pub(super) fn reply(id: u64, reply: &Value) {
    crate::nearby::command(&json!({ "kind": "reply", "id": id, "reply": reply }));
}

/// A file time (hundreds of nanoseconds since 1601) as ms since 1970: none for one not known.
pub fn ms_of_file_time(written: i64) -> Option<u64> {
    u64::try_from(written / 10_000 - 11_644_473_600_000).ok().filter(|ms| *ms > 0)
}

/// The query a paired PC's search asks (as the helper checked it: `typed`, `only`, `kinds`, `order`).
pub fn query_of(search: &Value) -> Query {
    let order: Order = serde_json::from_value(search["order"].clone()).unwrap_or_default();
    let mut query = Query::read(search["typed"].as_str().unwrap_or_default()).ordered(order);
    match search["only"].as_str() {
        Some("files") => query = query.only(Only::Files),
        Some("folders") => query = query.only(Only::Folders),
        _ => {}
    }
    if let Some(kinds) = search["kinds"].as_array() {
        let kinds: Vec<&str> = kinds.iter().filter_map(Value::as_str).collect();
        query = query.allowing(&kinds);
    }
    query
}

/// The places a paired PC is not served (see `docs/multi-pc.md`, "What a paired PC may read"), as a search leaves them
/// out: the Windows folder, ProgramData, the user's AppData (Roaming, Local and LocalLow wherever each is, and the
/// profile's own AppData folder), each drive's recycle bin and System Volume Information, and the names beginning with
/// a dot directly in the user's profile folder, and each drive on no disk of this PC's (a network drive searched as its
/// user asked). (The helper checks each hit again as it answers: see its `fetch`.)
pub(super) fn not_served() -> &'static crate::search::query::Leaving {
    static NOT_SERVED: std::sync::OnceLock<crate::search::query::Leaving> = std::sync::OnceLock::new();
    NOT_SERVED.get_or_init(|| {
        use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_LocalAppDataLow, FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_RoamingAppData, FOLDERID_Windows};
        let profile = known(&FOLDERID_Profile);
        let mut folders: Vec<PathBuf> = [FOLDERID_Windows, FOLDERID_ProgramData, FOLDERID_RoamingAppData, FOLDERID_LocalAppData, FOLDERID_LocalAppDataLow].iter().filter_map(known).collect();
        folders.extend(profile.as_ref().map(|profile| profile.join("AppData")));
        crate::search::query::Leaving { folders, at_roots: vec!["$recycle.bin".into(), "system volume information".into()], dotted_in: profile, off_disks: true }
    })
}

/// The known folder `id` of this user.
pub(crate) fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        let found = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = found.to_string().ok().map(PathBuf::from);
        windows::Win32::System::Com::CoTaskMemFree(Some(found.0 as *const _));
        path
    }
}

/// A paired PC's search, found by `until` (else let go of: `busy`, which the helper tells as late), the places not
/// served left out before it is counted: its best `most` hits of all (each with its size and time as the index has them, a folder's size where it was summed in time),
/// how many were found, how many of them folders.
fn searched(search: &Value, until: Instant) -> Value {
    let query = query_of(search).leaving(not_served().clone());
    let most = (search["most"].as_u64().unwrap_or(1) as usize).clamp(1, MOST_HITS);
    crate::search::asked();
    let Some(found) = crate::search::find_while(&query, most, || Instant::now() < until) else { return json!({ "refused": "busy" }) };
    let mut hits = found.hits;
    if !query.order().other() {
        crate::search::query::sort(&mut hits);
    }
    hits.truncate(most);
    let hits: Vec<Value> = hits
        .into_iter()
        .map(|hit| {
            let size = match hit.folder {
                false => Some(hit.stat.size),
                true if Instant::now() < until => match crate::search::within(&hit.path, 0) {
                    crate::search::Holds::Told { bytes, .. } => Some(bytes),
                    _ => None,
                },
                true => None,
            };
            json!({ "path": hit.path, "name": hit.name, "folder": hit.folder, "marks": hit.marks, "rank": hit.rank, "size": size, "written": ms_of_file_time(hit.stat.written) })
        })
        .collect();
    json!({ "hits": hits, "total": found.total, "folders": found.folders })
}

/// What quick look shows of the file or folder at `look.path` (as the helper found it really is), its picture at
/// most `look.side` px a side: its name, size and time, and a JPEG of what it holds (as Explorer pictures it, made
/// smaller till it is at most `MOST_PICTURE`), else the first words of one that holds words.
fn looked(look: &Value) -> Value {
    let path = PathBuf::from(look["path"].as_str().unwrap_or_default());
    let side = look["side"].as_u64().unwrap_or(1).clamp(1, MOST_SIDE) as u32;
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let Ok(meta) = std::fs::metadata(&path) else { return json!({ "name": name, "size": null, "written": null, "folder": false, "picture": null, "words": null, "cut": false }) };
    let written = meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|since| since.as_millis() as u64);
    if meta.is_dir() {
        let size = match crate::search::within(&path, 0) {
            crate::search::Holds::Told { bytes, .. } => Some(bytes),
            _ => None,
        };
        return json!({ "name": name, "size": size, "written": written, "folder": true, "picture": null, "words": null, "cut": false });
    }
    let picture = pictured(&path, side);
    let (words, cut) = match picture {
        Some(_) => (None, false),
        None => crate::ui::look::words_within(&path, MOST_WORDS).map_or((None, false), |(words, cut)| (Some(words), cut)),
    };
    let picture = picture.map(|jpeg| crate::diagnostics::base64(&jpeg));
    json!({ "name": name, "size": meta.len(), "written": written, "folder": false, "picture": picture, "words": words, "cut": cut })
}

/// What the file at `path` holds as Explorer pictures it (a picture's, a page's, a video's frame: never its kind's
/// icon), as a JPEG of at most `side` px a side and `MOST_PICTURE`: none where it has no such picture.
fn pictured(path: &Path, side: u32) -> Option<Vec<u8>> {
    use crate::station::thumbs::{self, Made};
    if !thumbs::thumbnailed(path) {
        return None;
    }
    let picture = thumbs::made_now(path, side, Made::Thumbnail, 0)?;
    let mut jpeg = crate::ui::picture::jpeg_of_pixels(&picture.pixels, picture.size)?;
    let mut side = picture.size.0.max(picture.size.1);
    while jpeg.len() > MOST_PICTURE && side > 64 {
        side = side * 3 / 4;
        jpeg = crate::ui::picture::shrunk(&jpeg, side)?;
    }
    (jpeg.len() <= MOST_PICTURE).then_some(jpeg)
}

#[cfg(test)]
mod tests {
    /// While the file index is off, a paired PC's search and look at a drive are refused as such, and nothing else.
    #[test]
    fn a_paired_pc_is_told_the_index_is_off() {
        use super::index_refused;
        let search = json!({ "search": { "typed": "a" } });
        let disk = json!({ "disk": { "root": null } });
        let look = json!({ "look": { "path": "a.txt", "side": 64 } });
        let refused = json!({ "refused": "index off" });
        assert_eq!(index_refused(&search, false), Some(refused.clone()));
        assert_eq!(index_refused(&disk, false), Some(refused));
        assert_eq!(index_refused(&look, false), None);
        assert_eq!(index_refused(&search, true), None);
        assert_eq!(index_refused(&disk, true), None);
    }

    use super::*;

    /// A file time is told in ms since 1970, one not known as none.
    /// A sound set is done only for a PC that may control this one as its turn comes, and only while the helper waits.
    #[test]
    fn a_sound_set_is_done_only_while_allowed_and_awaited() {
        let paired = |view_me, control_me| vec![super::super::Paired { fingerprint: "AB".into(), view_me, control_me, ..Default::default() }];
        let refused = |pc: &str, within: u64, paired: &[super::super::Paired]| sound_set(&json!({}), pc, Duration::from_millis(within), true, paired)["refused"].as_str().map(str::to_string);
        assert_eq!(sound_set(&json!({}), "ab", Duration::from_millis(1000), false, &paired(true, true))["refused"], "not allowed", "remote control turned off");
        assert_eq!(refused("ab", 1000, &paired(true, false)).as_deref(), Some("not allowed"), "control turned off");
        assert_eq!(refused("ab", 1000, &paired(false, true)).as_deref(), Some("not allowed"), "view turned off");
        assert_eq!(refused("CD", 1000, &paired(true, true)).as_deref(), Some("not allowed"), "not paired");
        assert_eq!(refused("ab", 0, &paired(true, true)).as_deref(), Some("late"));
    }

    #[test]
    fn file_times_are_told_in_ms_since_1970() {
        assert_eq!(ms_of_file_time(133_800_000_000_000_000), Some(1_735_526_400_000));
        assert_eq!((ms_of_file_time(0), ms_of_file_time(-1)), (None, None));
    }

    /// A picture is laid on white as it is made a JPEG (no alpha in one), its shape kept.
    #[test]
    fn a_picture_with_alpha_is_laid_on_white() {
        let _com = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        // (Two pixels: clear, and opaque red.)
        let pixels = [0, 0, 0, 0, 0, 0, 255, 255];
        let jpeg = crate::ui::picture::jpeg_of_pixels(&pixels, (2, 1)).unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
        let back = crate::ui::picture::from_jpeg(&jpeg, (2, 1)).unwrap();
        assert_eq!(back.size, (2, 1));
    }
}
