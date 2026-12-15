//! The disk organizer between paired PCs (see `docs/multi-pc.md`, step 3): what this PC shows a paired PC of its
//! drives (the helper asks, Glance answers on a thread of its own), and what this PC's organizer asks of a paired PC's
//! (told to the helper, waited for on the organizer's reading thread). A reading goes as JSON, deflated, in base64,
//! and is checked as it comes before anything is laid out of it.

use std::path::{Component, Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::disk::act::{Drive, Read};
use crate::disk::{Detail, Filter, Light, Node, Places, QuickMap, QuickSet, Rank, Tree, What, EXTENSIONS_LISTED, ROWS};
use crate::search::index::{Index, ROOT};
use crate::ui::disk::worker::{self, Ask, Info, Kept, Shown, Told};

/// How large a map (square DIPs) a paired PC is copied a tree for, at least and at most (see `docs/multi-pc.md`).
const LEAST_AREA: f32 = 10_000.0;
const MOST_AREA: f32 = 1_000_000.0;
/// The most a reading may be as JSON (and inflated), and the most an answer may be: the link's line (8 MB) less what
/// the helpers wrap it in.
const MOST_JSON: usize = 64 << 20;
const MOST_ANSWER: usize = (8 << 20) - (4 << 10);
/// The most the paths made of a reading may be, in all (bytes).
const MOST_PATHS: usize = 64 << 20;
/// The most ranks a folder may be shown past (see `Ask::after`).
pub const MOST_AFTER: usize = 64;
/// How long the survey of a drive kept for paired PCs is kept after the last ask, and how long at least before it is
/// taken anew though the drive changed.
const KEPT_FOR: Duration = Duration::from_secs(60);
const FRESH_FOR: Duration = Duration::from_secs(5);
/// How long an answer is waited for (the PC's own 15 s, and the way there and back), and how often a wait asks
/// whether it is still wanted.
const ANSWER_FOR: Duration = Duration::from_secs(17);
const WANTED_EVERY: Duration = Duration::from_millis(50);

// ---- What a reading is, as it goes ----

/// A reading (see `worker::Shown`) as it goes to a paired PC: the nodes' paths, their folded names and the tree's
/// lookups are made again of it there (see `shown`).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Sent {
    root: String,
    focus: PathBuf,
    crumbs: Vec<(String, PathBuf)>,
    after: Vec<Rank>,
    within: Vec<(u64, bool)>,
    nodes: Vec<Node>,
    tree_after: Option<Rank>,
    area: f32,
    shut: Vec<bool>,
    onedrive: Vec<bool>,
    binned: Vec<bool>,
    infos: Vec<Option<Info>>,
    detail: Detail,
    at: i64,
    old_before: i64,
    total: u64,
    free: u64,
    bin: (u64, u64),
    replaced: u64,
}

/// Where this run's readings are numbered from (see `Sent::replaced`): a place told by a run before, or of an index
/// since put anew, is never taken for one of now.
fn run() -> u64 {
    static RUN: OnceLock<u64> = OnceLock::new();
    *RUN.get_or_init(crate::nearby::job)
}

impl Sent {
    /// `shown` as it goes (what is shut told of as `Tree::take` tells it), the folders and rests lit only of those
    /// sent, the Recycle Bin's size alone (it is shut).
    fn of(shown: &Shown) -> Sent {
        let mut detail = shown.detail.clone();
        let (drawn, rests) = (&shown.tree.by_place, &shown.tree.rests);
        let keep = |folders: &mut QuickSet<u32>, lit_rests: &mut QuickSet<u32>| {
            folders.retain(|place| drawn.contains_key(place));
            lit_rests.retain(|place| rests.contains_key(place));
        };
        keep(&mut detail.lit_folders, &mut detail.lit_rests);
        for lit in detail.by_extension.values_mut().chain(detail.by_age.iter_mut()) {
            keep(&mut lit.folders, &mut lit.rests);
        }
        Sent {
            root: shown.root.clone(),
            focus: shown.focus.clone(),
            crumbs: shown.crumbs.clone(),
            after: shown.after.clone(),
            within: shown.within.clone(),
            nodes: shown.tree.nodes.clone(),
            tree_after: shown.tree.after,
            area: shown.tree.area,
            shut: shown.shut.clone(),
            onedrive: shown.onedrive.clone(),
            binned: shown.binned.clone(),
            infos: shown.infos.clone(),
            detail,
            at: shown.at,
            old_before: shown.old_before,
            total: shown.total,
            free: shown.free,
            bin: (shown.bin.0, 0),
            replaced: run().wrapping_add(shown.replaced),
        }
    }

    /// What it shows, its nodes' paths and lookups made again, where it is sound (see `docs/multi-pc.md`, "On the PC
    /// viewing"): none where anything in it is not.
    fn shown(self) -> Option<Shown> {
        let count = self.nodes.len();
        let root = drive_root(&self.root)?;
        if count == 0 || !matches!(self.nodes[0].what, What::Folder(_)) || !self.area.is_finite() || self.area <= 0.0 {
            return None;
        }
        if [self.shut.len(), self.onedrive.len(), self.binned.len(), self.infos.len()] != [count; 4] {
            return None;
        }
        if self.after.len() != self.within.len() || self.after.len() > MOST_AFTER {
            return None;
        }
        // The crumbs: from the drive's root down to the focus, a plain name each step.
        let (first, rest) = self.crumbs.split_first()?;
        if first.0 != root.trim_end_matches('\\') || first.1 != Path::new(&root) {
            return None;
        }
        let mut path = first.1.clone();
        for (name, at) in rest {
            if !plain(name) {
                return None;
            }
            path.push(name);
            if *at != path {
                return None;
            }
        }
        if path != self.focus || self.nodes[0].name != self.crumbs.last()?.0 {
            return None;
        }
        // The nodes: each a child of one node before it, as its kind wants, what its children hold summed without
        // overflowing (each sum the map and its tags make of them: what is drawn together is of one folder). (Its
        // children may hold more than it does: a survey kept a few seconds is shown with the files as they are now.)
        let mut parent = vec![usize::MAX; count];
        parent[0] = 0;
        for (at, node) in self.nodes.iter().enumerate() {
            let named = match node.what {
                What::Folder(_) | What::File { .. } => at == 0 || plain(&node.name),
                What::Rest | What::Unlisted => node.name.is_empty() && at > 0,
            };
            if !named || (!matches!(node.what, What::Folder(_)) && (!node.children.is_empty() || node.opened)) {
                return None;
            }
            // (What is in no file is the drive root's alone: its parent was told before it.)
            if node.what == What::Unlisted && (self.focus != Path::new(&root) || parent[at] != 0) {
                return None;
            }
            let mut sums = Sums::default();
            for &child in &node.children {
                if child <= at || child >= count || parent[child] != usize::MAX {
                    return None;
                }
                parent[child] = at;
                sums.add(&self.nodes[child])?;
            }
        }
        if parent.contains(&usize::MAX) {
            return None;
        }
        // The paths, as the worker makes them (a rest's and what is in no file, its folder's), 64 MB at most in all.
        let mut paths: Vec<PathBuf> = Vec::with_capacity(count);
        let mut made = 0usize;
        for (at, node) in self.nodes.iter().enumerate() {
            let path = match (at, node.what) {
                (0, _) => self.focus.clone(),
                (_, What::Rest | What::Unlisted) => paths[parent[at]].clone(),
                _ => paths[parent[at]].join(&node.name),
            };
            made = made.checked_add(path.as_os_str().len())?;
            if made > MOST_PATHS {
                return None;
            }
            paths.push(path);
        }
        // The lists: as many as they hold at most, each row's path a file's under the focus.
        let detail = self.detail;
        if detail.rows.len() > ROWS || detail.extensions.len() > EXTENSIONS_LISTED || detail.by_extension.len() > EXTENSIONS_LISTED {
            return None;
        }
        for row in &detail.rows {
            let under = row.path.strip_prefix(&self.focus).ok()?;
            let mut parts = under.components();
            if !parts.all(|part| matches!(part, Component::Normal(name) if name.to_str().is_some_and(plain))) || under.as_os_str().is_empty() || row.path.file_name()?.to_str()? != row.name {
                return None;
            }
        }
        let mut nodes = self.nodes;
        let mut by_place = QuickMap::default();
        let mut rests = QuickMap::default();
        for (at, node) in nodes.iter_mut().enumerate() {
            node.folded = fold(&node.name);
            match node.what {
                What::Rest => {
                    rests.insert(node.place, at);
                }
                What::Unlisted => {}
                _ => {
                    by_place.insert(node.place, at);
                }
            }
        }
        let tree = Tree { nodes, by_place, rests, after: self.tree_after, area: self.area };
        Some(Shown {
            serial: 0,
            root,
            focus: self.focus,
            crumbs: self.crumbs,
            after: self.after,
            within: self.within,
            tree,
            paths,
            shut: self.shut,
            onedrive: self.onedrive,
            binned: self.binned,
            infos: self.infos,
            detail,
            at: self.at,
            old_before: self.old_before,
            total: self.total,
            free: self.free,
            bin: self.bin,
            replaced: self.replaced,
            changed: false,
        })
    }
}

/// What the children of a node hold together (see `Sent::shown`): bytes, files, what is in the cloud, each kind's, and
/// how many things they are (a rest as the things it holds).
#[derive(Default)]
struct Sums {
    bytes: u64,
    files: u64,
    cloud: u64,
    kinds: [u64; 9],
    things: u64,
}

impl Sums {
    /// `node` counted in: none where a sum would overflow.
    fn add(&mut self, node: &Node) -> Option<()> {
        let held = &node.held;
        self.bytes = self.bytes.checked_add(held.bytes)?;
        self.files = self.files.checked_add(held.files)?;
        self.cloud = self.cloud.checked_add(held.cloud)?;
        for (sum, kind) in self.kinds.iter_mut().zip(held.kinds) {
            *sum = sum.checked_add(kind)?;
        }
        self.things = self.things.checked_add(if node.what == What::Rest { node.items } else { 1 })?;
        Some(())
    }
}

/// What is written of a reading, as it is written: refused past the most a reading may be as JSON (nothing more made).
struct Capped(Vec<u8>);

impl std::io::Write for Capped {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.0.len() + bytes.len() > MOST_JSON {
            return Err(std::io::Error::other("too large"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `root` where it is a drive letter's root ("C:\\"), upper case.
fn drive_root(root: &str) -> Option<String> {
    let bytes = root.as_bytes();
    (bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..] == b":\\").then(|| root.to_ascii_uppercase())
}

/// Whether `name` is one plain name of a file or folder: not empty, no separator, drive or stream mark, not `.` or
/// `..`, as long as a name may be.
fn plain(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && name.encode_utf16().count() <= 255 && !name.chars().any(|c| matches!(c, '\\' | '/' | ':' | '\0'))
}

/// A name case folded, as the index folds it.
fn fold(name: &str) -> String {
    name.chars().flat_map(char::to_lowercase).collect()
}

/// `shown` as it goes: the JSON, deflated, in base64, and the JSON's SHA-256 (its stamp). None of more than the most
/// it may be as JSON (refused as it is written).
fn sent(shown: &Shown) -> Option<(Vec<u8>, String)> {
    let mut capped = Capped(Vec::new());
    serde_json::to_writer(&mut capped, &Sent::of(shown)).ok()?;
    let json = capped.0;
    let stamp = crate::serif::hex(&crate::serif::sha256(&json)?);
    Some((json, stamp))
}

/// A reading as it came (base64 of deflated JSON), inflated (64 MB at most) and checked.
fn received(text: &str) -> Option<Shown> {
    let packed = crate::lyrics::base64_decoded(text)?;
    let json = miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, MOST_JSON).ok()?;
    serde_json::from_slice::<Sent>(&json).ok()?.shown()
}

// ---- Answering a paired PC ----

/// The disk asks of paired PCs, one answered at a time (the newest waiting).
static ASKS: super::served::Queue = super::served::Queue::new();
static STARTED: std::sync::Once = std::sync::Once::new();

/// A paired PC's disk ask `id` (`question["disk"]` as the helper checked it, `within` it lets go of it): answered.
pub fn asked(id: u64, question: Value, within: Duration) {
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("glance: disk organizer of a paired PC".into()).spawn(|| {
            crate::settle::background("disk organizer: a paired PC's");
            let places = Places::of_this_pc();
            let mut kept: Option<Kept> = None;
            let mut last = Instant::now();
            loop {
                // (A survey kept, let go of a while after the last ask.)
                let asked = match kept {
                    Some(_) => ASKS.take_until(last + KEPT_FOR),
                    None => Some(ASKS.take()),
                };
                let Some(asked) = asked else {
                    kept = None;
                    continue;
                };
                last = Instant::now();
                let answer = answer_for(drives_told(), &asked.question["disk"], &places, &mut kept);
                super::served::reply(asked.id, &answer);
            }
        });
    });
    ASKS.put(super::served::Asked { id, until: Instant::now() + within, question });
}

/// This PC's drives a paired PC is shown: those on its disks that search reads.
fn drives_told() -> Vec<Value> {
    let system = std::env::var("SystemDrive").map(|drive| format!("{}\\", drive.to_ascii_uppercase())).unwrap_or_default();
    crate::disk::act::drives()
        .into_iter()
        .filter(|drive| drive.backing == crate::drives::Backing::Disk && drive.read != Read::Not)
        .map(|drive| {
            let (found, ready) = match drive.read {
                Read::Reading { found, .. } => (found, false),
                _ => (0, true),
            };
            json!({ "root": drive.root, "label": drive.label, "total": drive.total, "free": drive.free, "found": found, "ready": ready, "system": drive.root.eq_ignore_ascii_case(&system) })
        })
        .collect()
}

/// The ask a paired PC's `disk` is (as the helper checked it), its area taken within what is copied for one.
fn ask_of(disk: &Value) -> Option<Ask> {
    let root = drive_root(disk["root"].as_str()?)?;
    let focus = PathBuf::from(disk["focus"].as_str()?);
    let after: Vec<Rank> = serde_json::from_value(disk["after"].clone()).ok()?;
    let filter: Filter = serde_json::from_value(disk["filter"].clone()).ok()?;
    let light: Option<Light> = serde_json::from_value(disk["light"].clone()).ok()?;
    let area = (disk["area"].as_f64()? as f32).clamp(LEAST_AREA, MOST_AREA);
    (after.len() <= MOST_AFTER).then_some(())?;
    Some(Ask { pc: None, root, focus, after, filter, light, area, serial: 0 })
}

/// What a paired PC is shown of `disk` (see `docs/multi-pc.md`, the `/disk` route), told it may read the `drives` told
/// (see `drives_told`), the survey for paired PCs `kept`. A drive not among them (a network drive searched here, asked
/// by its letter) is nowhere for it, not read.
fn answer_for(drives: Vec<Value>, disk: &Value, places: &Places, kept: &mut Option<Kept>) -> Value {
    if disk["root"].is_null() {
        return json!({ "drives": drives, "state": "drives" });
    }
    let Some(ask) = ask_of(disk) else { return json!({ "refused": "not understood" }) };
    if !drives.iter().any(|drive| drive["root"].as_str().is_some_and(|root| root.eq_ignore_ascii_case(&ask.root))) {
        return json!({ "drives": drives, "state": "nowhere" });
    }
    let root = ask.root.clone();
    let reading = worker::read(&ask, places, kept, true, &mut |_| {}, &|index| shut_on(index, &root), FRESH_FOR);
    answer_of_reading(drives, reading, disk["known"].as_str())
}

/// The answer a paired PC is given of `reading`, with `drives`, where it showed it `known` last.
fn answer_of_reading(drives: Vec<Value>, reading: Told, known: Option<&str>) -> Value {
    match reading {
        Told::Shown(shown) => {
            let Some((json, stamp)) = sent(&shown) else { return json!({ "refused": "too large" }) };
            if known == Some(stamp.as_str()) {
                return json!({ "drives": drives, "state": "same", "stamp": stamp });
            }
            let packed = crate::diagnostics::base64(&miniz_oxide::deflate::compress_to_vec(&json, 6));
            let answer = json!({ "drives": drives, "state": "shown", "shown": packed, "stamp": stamp });
            match answer.to_string().len() <= MOST_ANSWER {
                true => answer,
                false => json!({ "refused": "too large" }),
            }
        }
        Told::Listing(_) => json!({ "drives": drives, "state": "listing" }),
        _ => json!({ "drives": drives, "state": "nowhere" }),
    }
}

/// What of the drive at `root` (its index `index`) a paired PC is not shown (see `docs/multi-pc.md`, "What a paired PC
/// may read"), by their places: the folders not served on it, its root's names not served, and the names beginning
/// with a dot directly in the user's profile folder where that is on it.
fn shut_on(index: &Index, root: &str) -> QuickSet<u32> {
    let leaving = super::served::not_served();
    let mut shut = QuickSet::default();
    for folder in &leaving.folders {
        if let Some(place) = crate::disk::on_drive(folder, root).and_then(|rest| index.place_of(rest)) {
            shut.insert(place);
        }
    }
    index.each_in(ROOT, |place, _| {
        if leaving.at_roots.iter().any(|name| *name == index.folded_name(place)) {
            shut.insert(place);
        }
    });
    if let Some(profile) = leaving.dotted_in.as_deref().and_then(|profile| crate::disk::on_drive(profile, root)).and_then(|rest| index.place_of(rest)) {
        index.each_in(profile, |place, _| {
            if index.folded_name(place).starts_with('.') {
                shut.insert(place);
            }
        });
    }
    shut
}

// ---- Asking a paired PC ----

/// Why a paired PC's drives were not read: as the helper tells it, or what came not sound (`Unreadable`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unread {
    NotReached,
    Late,
    Refused,
    NotRunning,
    Elevated,
    /// Its file index turned off (see `search::on`).
    IndexOff,
    TooLarge,
    Unreadable,
    /// Its Glance older than what was asked (it does not know the way it was asked).
    Old,
}

/// How a paired PC answered: its drives (and which is its system's), and what it showed of the drive asked.
pub struct Answer {
    pub drives: Vec<Drive>,
    pub system: Option<String>,
    pub state: State,
}

pub enum State {
    /// Its drives alone (none asked).
    Drives,
    /// What it shows now, and its stamp.
    Shown(Box<Shown>, String),
    /// As it showed last (the stamp asked with).
    Same,
    Listing,
    Nowhere,
}

/// The ask waited for last, and what came of it (none yet).
static ASKING: Mutex<Option<(u64, Option<Result<Value, Unread>>)>> = Mutex::new(None);
static CAME: Condvar = Condvar::new();

/// What the paired PC `pc` shows of `ask` (none asked: its drives alone), what it showed last for it stamped `known`,
/// waited for while `wanted`: none where it is no longer.
pub fn ask(pc: &str, ask: Option<&Ask>, known: Option<&str>, wanted: impl Fn() -> bool) -> Option<Result<Answer, Unread>> {
    let job = crate::nearby::job();
    *ASKING.lock().unwrap() = Some((job, None));
    let body = match ask {
        None => json!({ "root": null }),
        Some(ask) => json!({ "root": ask.root, "focus": ask.focus, "after": ask.after, "filter": ask.filter, "light": ask.light, "area": ask.area, "known": known }),
    };
    if !crate::nearby::command(&json!({ "kind": "disk", "job": job, "pc": pc, "ask": body })) {
        return Some(Err(Unread::NotReached));
    }
    let until = Instant::now() + ANSWER_FOR;
    let came = {
        let mut asking = ASKING.lock().unwrap();
        loop {
            match asking.as_mut() {
                Some((asked, came @ Some(_))) if *asked == job => break came.take().expect("come"),
                Some((asked, _)) if *asked == job => {}
                _ => return None,
            }
            let now = Instant::now();
            if !wanted() {
                return None;
            }
            if now >= until {
                break Err(Unread::Late);
            }
            asking = CAME.wait_timeout(asking, WANTED_EVERY.min(until - now)).unwrap().0;
        }
    };
    Some(came.and_then(|answer| answer_of(&answer, ask.map(|ask| ask.root.as_str()), known)))
}

/// The answer the helper told for `job` (`disk_read`), or why there was none (`disk_unread`).
pub fn answered(job: u64, answer: Result<Value, Unread>) {
    let mut asking = ASKING.lock().unwrap();
    if let Some((_, came)) = asking.as_mut().filter(|(asked, _)| *asked == job) {
        *came = Some(answer);
        CAME.notify_all();
    }
}

/// The link gone: what is waited for comes to nothing.
pub fn gone() {
    if let Some((_, came @ None)) = ASKING.lock().unwrap().as_mut() {
        *came = Some(Err(Unread::NotReached));
        CAME.notify_all();
    }
}

/// An answer as it came, read: its drives, and what it showed of the drive at `root` (where one was asked), having
/// shown it last what is stamped `known`.
fn answer_of(answer: &Value, root: Option<&str>, known: Option<&str>) -> Result<Answer, Unread> {
    let (drives, system) = drives_of(&answer["drives"]).ok_or(Unread::Unreadable)?;
    let state = match (answer["state"].as_str(), root) {
        (Some("drives"), None) => State::Drives,
        (Some("shown"), Some(root)) => {
            let shown = answer["shown"].as_str().and_then(received).filter(|shown| shown.root.eq_ignore_ascii_case(root)).ok_or(Unread::Unreadable)?;
            let stamp = answer["stamp"].as_str().filter(|stamp| stamp.len() == 64 && stamp.bytes().all(|byte| byte.is_ascii_hexdigit())).ok_or(Unread::Unreadable)?;
            State::Shown(Box::new(shown), stamp.to_string())
        }
        // (The same only as what it was asked with: what is held.)
        (Some("same"), Some(_)) if known.is_some() && answer["stamp"].as_str() == known => State::Same,
        (Some("listing"), Some(_)) => State::Listing,
        (Some("nowhere"), Some(_)) => State::Nowhere,
        _ => return Err(Unread::Unreadable),
    };
    Ok(Answer { drives, system, state })
}

/// The drives a paired PC told, as the organizer offers them (by their letters), and its system's: none where any is
/// not as one is told.
fn drives_of(drives: &Value) -> Option<(Vec<Drive>, Option<String>)> {
    let mut read: Vec<Drive> = Vec::new();
    let mut system = None;
    for drive in drives.as_array()?.iter().take(26) {
        let root = drive_root(drive["root"].as_str()?)?;
        let label: String = drive["label"].as_str()?.chars().take(64).collect();
        let found = drive["found"].as_u64()?;
        let state = if drive["ready"].as_bool()? { Read::Whole } else { Read::Reading { found, stalled: false } };
        if read.iter().any(|known| known.root == root) {
            return None;
        }
        if drive["system"].as_bool()? {
            system = Some(root.clone());
        }
        read.push(Drive { root, label, total: drive["total"].as_u64()?, free: drive["free"].as_u64()?, backing: crate::drives::Backing::Disk, read: state });
    }
    read.sort_by(|a, b| a.root.cmp(&b.root));
    Some((read, system))
}

#[cfg(test)]
mod tests;
