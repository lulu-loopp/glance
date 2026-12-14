//! A drive's files and folders, every name in each folder the user can list: one entry for each name (a file with
//! several names, hard links, has an entry for each), each knowing its folder. Their names case folded lie in one run,
//! each ended by a 0 (which no name holds), searched whole at once; a name is kept as written apart only where it is
//! not as folded.
//!
//! What was last kept on disk is read where it lies (see `store`: its file mapped into memory, which is not Glance's
//! own: Windows reads in what a search goes through, and lets it go again as other programs want the memory), and
//! what changed since is kept in memory over it: the entries added since, after its own, their names in runs of their
//! own, and its own entries as they are now where they changed. Entries are only ever added: one gone, or renamed, is
//! marked dead (a renamed one added again), and the dead are left out as it is kept anew (see `write`).
//!
//! Each entry has when it was last written and how large it is (see `Stat`) beside it, as its folder was last listed:
//! what search is sorted by. A file written changes in it as its folder is listed again (see `journal`).

use super::readings;
use super::store::Bytes;
use memchr::memmem::Finder;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

/// The drive's root folder's place.
pub const ROOT: u32 = 0;

/// No place: the root's folder.
pub const NONE: u32 = u32::MAX;

/// Where an entry's name is as written, where it is as folded.
const AS_FOLDED: u32 = u32::MAX;

/// How deep in folders a name is kept (a path deeper is none Windows' own programs open).
const DEEPEST: u16 = 4096;

/// What an entry is.
pub mod flag {
    pub const FOLDER: u16 = 1;
    /// Gone, or renamed (and added again under its new name).
    pub const DEAD: u16 = 2;
    /// A folder whose names could not be listed (the user may not, or it failed).
    pub const UNREAD: u16 = 4;
    /// A folder that is a link to another place (a junction, a symbolic link, another drive mounted there), not
    /// followed.
    pub const LINK: u16 = 8;
    /// Its name holds Chinese characters (found by their pinyin too).
    pub const CHINESE: u16 = 16;
    pub const HIDDEN: u16 = 32;
    pub const SYSTEM: u16 = 64;
    /// A folder to be listed: found and not yet listed, changed and put off, or its listing failed. Kept with the
    /// index, so that it is listed as Glance starts again, if not before (a drive's first listing, cut short, goes on
    /// from there: see `super::super::sweep`).
    pub const STALE: u16 = 128;
    /// A file kept in the cloud alone (its drive's program brings it here as it is opened).
    pub const CLOUD: u16 = 256;
    /// All there are.
    pub const ALL: u16 = 511;
}

/// A file or folder (16 bytes, as it is kept on disk too).
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Entry {
    /// Its folder's place.
    pub parent: u32,
    /// Where its name, case folded, starts in its run of names.
    at: u32,
    /// Where its name as written (UTF-16, little-endian) starts in its run of them, and how many bytes long it is,
    /// where it is not as folded.
    written: u32,
    written_len: u16,
    pub flags: u16,
}

impl Entry {
    pub fn alive(&self) -> bool {
        self.flags & flag::DEAD == 0
    }

    pub fn folder(&self) -> bool {
        self.flags & flag::FOLDER != 0
    }
}

/// When a file or folder was last written (a FILETIME: 100 ns since 1601, UTC) and how large it is (bytes: a
/// folder's none), as its folder was listed (16 bytes, as it is kept on disk too).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Stat {
    pub written: i64,
    pub size: u64,
}

/// What a folder holds, all that is in it at any depth (see `Index::within`): how large its files are together and how
/// many there are, and what lies in it directly (a file, or a folder with all that is in it) that is largest, the
/// largest first: the place of each, and how large it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Within {
    pub bytes: u64,
    pub files: u64,
    pub largest: Vec<(u32, u64)>,
}

/// A name in a folder as listed: its file id, attributes, (for a link) what kind of link it is, and when it was last
/// written and how large it is.
pub struct Item {
    pub name: Vec<u16>,
    pub id: u64,
    pub attributes: u32,
    pub tag: u32,
    pub stat: Stat,
}

const ATTRIBUTE_HIDDEN: u32 = 0x2;
const ATTRIBUTE_SYSTEM: u32 = 0x4;
const ATTRIBUTE_DIRECTORY: u32 = 0x10;
const ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
/// What it holds is elsewhere, brought here as it is opened, or read (FILE_ATTRIBUTE_OFFLINE, RECALL_ON_OPEN,
/// RECALL_ON_DATA_ACCESS).
const ATTRIBUTE_AWAY: u32 = 0x1000 | 0x4_0000 | 0x40_0000;

impl Item {
    pub fn folder(&self) -> bool {
        self.attributes & ATTRIBUTE_DIRECTORY != 0
    }

    /// Whether the folder's own names are listed: not a link to another place (a cloud drive's folder, held here
    /// till it is opened, is followed: its names are its own).
    pub fn followed(&self) -> bool {
        self.folder() && (self.attributes & ATTRIBUTE_REPARSE_POINT == 0 || cloud(self.tag))
    }

    fn flags(&self) -> u16 {
        let mut flags = 0;
        if self.folder() {
            flags |= flag::FOLDER;
            if !self.followed() {
                flags |= flag::LINK;
            }
        }
        if self.attributes & ATTRIBUTE_HIDDEN != 0 {
            flags |= flag::HIDDEN;
        }
        if self.attributes & ATTRIBUTE_SYSTEM != 0 {
            flags |= flag::SYSTEM;
        }
        if !self.folder() && self.attributes & ATTRIBUTE_AWAY != 0 {
            flags |= flag::CLOUD;
        }
        flags
    }
}

/// Whether a link's kind is a cloud drive's file or folder held here (IO_REPARSE_TAG_CLOUD and its kinds).
fn cloud(tag: u32) -> bool {
    tag & 0xFFFF_0FFF == 0x9000_001A
}

/// What one round of listing folders again changed, to be finished once all of them are listed: folders moved
/// (their old entries' children go to the new), and folders not found where they were (gone, unless they were moved).
#[derive(Default)]
pub struct Changes {
    moved: HashMap<u32, u32>,
    missing: Vec<u32>,
    /// Folders found that are to be listed, by their places and ids.
    pub to_list: Vec<(u32, u64)>,
}

/// A folder being listed again, its names put in part by part (see `Index::relisting`): its entries as the round
/// began not yet found among them, by their names.
pub struct Relisting {
    folder: u32,
    by_name: HashMap<OsString, u32>,
}

/// The index as it was last kept, where it lies (see `store`): read in place, never copied. Each part's place in it
/// (in bytes from its start), and how many it holds.
struct Base {
    bytes: Bytes,
    entries: (usize, usize),
    /// Where the entries' stats are (as many).
    stats: usize,
    folded: (usize, usize),
    written: (usize, usize),
    /// The folders' places (in order), their ids (in the same order), and the order of those by id.
    places: (usize, usize),
    ids: usize,
    by_id: usize,
    chinese: (usize, usize),
}

/// The bytes at `at` as `count` of `T`, where they lie (none where they are not where a `T` may be).
fn cast<T: Copy>(bytes: &[u8], at: usize, count: usize) -> Option<&[T]> {
    let part = bytes.get(at..at.checked_add(count.checked_mul(size_of::<T>())?)?)?;
    // (Little-endian as it is kept, as Windows' processors are.)
    (part.as_ptr() as usize).is_multiple_of(align_of::<T>()).then(|| unsafe { std::slice::from_raw_parts(part.as_ptr().cast::<T>(), count) })
}

impl Base {
    fn entries(&self) -> &[Entry] {
        cast(self.bytes.slice(), self.entries.0, self.entries.1).unwrap()
    }

    fn stats(&self) -> &[Stat] {
        cast(self.bytes.slice(), self.stats, self.entries.1).unwrap()
    }

    fn folded(&self) -> &[u8] {
        &self.bytes.slice()[self.folded.0..][..self.folded.1]
    }

    fn written(&self) -> &[u8] {
        &self.bytes.slice()[self.written.0..][..self.written.1]
    }

    fn places(&self) -> &[u32] {
        cast(self.bytes.slice(), self.places.0, self.places.1).unwrap()
    }

    fn ids(&self) -> &[u64] {
        cast(self.bytes.slice(), self.ids, self.places.1).unwrap()
    }

    fn by_id(&self) -> &[u32] {
        cast(self.bytes.slice(), self.by_id, self.places.1).unwrap()
    }

    fn chinese(&self) -> &[u32] {
        cast(self.bytes.slice(), self.chinese.0, self.chinese.1).unwrap()
    }

    /// The place of the folder whose id is `id`.
    fn folder(&self, id: u64) -> Option<u32> {
        let (ids, by_id) = (self.ids(), self.by_id());
        let at = by_id.binary_search_by_key(&id, |&k| ids[k as usize]).ok()?;
        Some(self.places()[by_id[at] as usize])
    }

    /// The id of the folder at `place`.
    fn id(&self, place: u32) -> Option<u64> {
        let at = self.places().binary_search(&place).ok()?;
        Some(self.ids()[at])
    }
}

pub struct Index {
    base: Option<Base>,
    /// The base's entries as they are now, where they changed (gone, moved, marked), and their stats, where those did.
    changed: HashMap<u32, Entry>,
    changed_stats: HashMap<u32, Stat>,
    /// The entries added since, placed after the base's, their stats, and their runs of names.
    entries: Vec<Entry>,
    stats: Vec<Stat>,
    folded: Vec<u8>,
    written: Vec<u8>,
    /// The folders' places by their ids, where that changed since the base (none: no folder has the id any more);
    /// and the ids of the folders added since, by their places (in order).
    folders: HashMap<u64, Option<u32>>,
    ids: Vec<(u32, u64)>,
    /// The entries added since whose names hold Chinese characters.
    chinese: Vec<u32>,
    /// Entries that may be in a folder other than the one the base says (added since, or moved), by that folder:
    /// each where it went, and perhaps since gone on (each entry is looked at as it is now).
    adopted: HashMap<u32, Vec<u32>>,
    dead: usize,
    /// Whether its folders are known by their file ids (an NTFS drive's), or else by their names alone, each
    /// given an id of its own from `made`.
    by_id: bool,
    made: u64,
    /// What changed since what changed was last kept (see `write_changes`).
    since: Since,
}

/// What changed in an index since what changed in it was last kept (see `Index::write_changes`): how much of each of
/// its runs was kept then (what is after is new), the entries kept then that changed since (their folders, what they
/// are, their stats), the folders whose places by their ids changed, and the entries put in folders, in turn.
#[derive(Default)]
struct Since {
    entries: usize,
    folded: usize,
    written: usize,
    ids: usize,
    chinese: usize,
    touched: HashSet<u32>,
    folders: HashSet<u64>,
    adopted: Vec<(u32, u32)>,
    /// Whether what changed was kept since the base was (else what changes is all since the base).
    parts: bool,
}

/// How long an entry added is kept in what changed (its stat after it), one of those kept before that changed, a
/// folder's place by its id, and an entry put in a folder (bytes).
const ADDED: usize = 32;
const TOUCHED: usize = 26;
const FOLDER: usize = 13;
const ADOPTED: usize = 8;

/// The first id given a folder by `Index` (where the drive's are not kept).
const MADE: u64 = 1 << 63;

/// The entries of a run of names (`entries`, the first of them at `first`) whose names (`run`) hold what `finder`
/// looks for, and are `alive`: looked for by `threads` threads at once, each through its share of the names.
fn look_through(finder: &Finder, run: &[u8], entries: &[Entry], first: u32, threads: usize, alive: &(dyn Fn(u32) -> bool + Sync)) -> Vec<u32> {
    let mut bounds = vec![0usize];
    for share in 1..threads.max(1) {
        let from = run.len() * share / threads;
        let start = run[from..].iter().position(|&b| b == 0).map_or(run.len(), |end| from + end + 1);
        if start > *bounds.last().unwrap() {
            bounds.push(start);
        }
    }
    bounds.push(run.len());
    let look = |from: usize, to: usize| {
        let mut found = Vec::new();
        let mut at = from;
        while let Some(hit) = finder.find(&run[at..to]) {
            let place = entries.partition_point(|entry| entry.at as usize <= at + hit) - 1;
            if alive(first + place as u32) {
                found.push(first + place as u32);
            }
            at = entries.get(place + 1).map_or(to, |next| next.at as usize);
        }
        found
    };
    if bounds.len() == 2 {
        return look(0, run.len());
    }
    std::thread::scope(|scope| {
        let looks: Vec<_> = bounds.windows(2).map(|share| scope.spawn(move || look(share[0], share[1]))).collect();
        looks.into_iter().flat_map(|looked| looked.join().unwrap()).collect()
    })
}

/// The name of the entry at `place` of `entries` in its run of names `run`, case folded.
fn folded_in<'a>(entries: &[Entry], run: &'a [u8], place: usize) -> &'a str {
    let at = entries[place].at as usize;
    let end = entries.get(place + 1).map_or(run.len(), |next| next.at as usize) - 1;
    // (Folded from a str, or checked to be UTF-8 as it was read.)
    unsafe { std::str::from_utf8_unchecked(&run[at..end]) }
}

impl Index {
    fn empty(by_id: bool) -> Self {
        Index { base: None, changed: HashMap::new(), changed_stats: HashMap::new(), entries: Vec::new(), stats: Vec::new(), folded: Vec::new(), written: Vec::new(), folders: HashMap::new(), ids: Vec::new(), chinese: Vec::new(), adopted: HashMap::new(), dead: 0, by_id, made: MADE, since: Since::default() }
    }

    /// An index of a drive whose root folder has `root_id` (a drive whose folders are known `by_id`, else by their
    /// names), with nothing in it yet: its root to be listed.
    pub fn new(root_id: u64, by_id: bool) -> Self {
        let mut index = Index::empty(by_id);
        index.add(NONE, &[], flag::FOLDER | flag::STALE, Stat::default());
        index.set_id(ROOT, root_id);
        index
    }

    fn base_len(&self) -> u32 {
        self.base.as_ref().map_or(0, |base| base.entries.1 as u32)
    }

    /// How many entries it has (the dead too). (Never none: its root is one.)
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u32 {
        self.base_len() + self.entries.len() as u32
    }

    /// The entry at `place`, as it is now.
    pub fn entry(&self, place: u32) -> Entry {
        let base_len = self.base_len();
        match &self.base {
            Some(base) if place < base_len => match self.changed.is_empty() {
                true => base.entries()[place as usize],
                false => self.changed.get(&place).copied().unwrap_or_else(|| base.entries()[place as usize]),
            },
            _ => self.entries[(place - base_len) as usize],
        }
    }

    /// When the entry at `place` was last written and how large it is, as its folder was last listed.
    pub fn stat(&self, place: u32) -> Stat {
        let base_len = self.base_len();
        match &self.base {
            Some(base) if place < base_len => match self.changed_stats.is_empty() {
                true => base.stats()[place as usize],
                false => self.changed_stats.get(&place).copied().unwrap_or_else(|| base.stats()[place as usize]),
            },
            _ => self.stats[(place - base_len) as usize],
        }
    }

    fn set_stat(&mut self, place: u32, stat: Stat) {
        self.touch(place);
        let base_len = self.base_len();
        if place < base_len {
            self.changed_stats.insert(place, stat);
        } else {
            self.stats[(place - base_len) as usize] = stat;
        }
    }

    /// The entry at `place` changed: kept again with what changed, where it was kept before.
    fn touch(&mut self, place: u32) {
        if (place as usize) < self.base_len() as usize + self.since.entries {
            self.since.touched.insert(place);
        }
    }

    fn adopt(&mut self, folder: u32, place: u32) {
        self.adopted.entry(folder).or_default().push(place);
        self.since.adopted.push((folder, place));
    }

    fn set_entry(&mut self, place: u32, entry: Entry) {
        self.touch(place);
        if self.entry(place).parent != entry.parent {
            self.adopt(entry.parent, place);
        }
        let base_len = self.base_len();
        if place < base_len {
            self.changed.insert(place, entry);
        } else {
            self.entries[(place - base_len) as usize] = entry;
        }
    }

    /// How many names it holds (the live entries but the root).
    pub fn names(&self) -> usize {
        self.len() as usize - self.dead - 1
    }

    fn add(&mut self, parent: u32, name: &[u16], flags: u16, stat: Stat) -> u32 {
        let place = self.len();
        let name = OsString::from_wide(name);
        let lossy = name.to_string_lossy();
        let at = self.folded.len();
        for c in lossy.chars().flat_map(char::to_lowercase) {
            self.folded.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        let (written, written_len) = if name.to_str().is_some_and(|name| self.folded[at..] == *name.as_bytes()) {
            (AS_FOLDED, 0)
        } else {
            let from = self.written.len();
            self.written.extend(name.encode_wide().flat_map(u16::to_le_bytes));
            (from as u32, (self.written.len() - from) as u16)
        };
        self.folded.push(0);
        let mut flags = flags;
        if lossy.chars().any(readings::read) {
            flags |= flag::CHINESE;
            self.chinese.push(place);
        }
        self.entries.push(Entry { parent, at: at as u32, written, written_len, flags });
        self.stats.push(stat);
        self.adopt(parent, place);
        place
    }

    fn make_id(&mut self) -> u64 {
        self.made += 1;
        self.made
    }

    pub fn by_id(&self) -> bool {
        self.by_id
    }

    /// The folder added at `place` known by `id`.
    fn set_id(&mut self, place: u32, id: u64) {
        self.folders.insert(id, Some(place));
        self.since.folders.insert(id);
        self.ids.push((place, id));
    }

    /// A folder's file id.
    pub fn id(&self, place: u32) -> Option<u64> {
        match &self.base {
            Some(base) if place < self.base_len() => base.id(place),
            _ => self.ids.binary_search_by_key(&place, |&(place, _)| place).ok().map(|at| self.ids[at].1),
        }
    }

    /// The folder this file id is the id of, live or dead.
    fn known(&self, id: u64) -> Option<u32> {
        match self.folders.get(&id) {
            Some(&place) => place,
            None => self.base.as_ref()?.folder(id),
        }
    }

    /// The live folder of this file id.
    pub fn folder(&self, id: u64) -> Option<u32> {
        self.known(id).filter(|&place| self.entry(place).alive())
    }

    /// The entry at `place` in its run of entries, the run of its names as folded and as written, and its place in it.
    fn run(&self, place: u32) -> (&[Entry], &[u8], &[u8], usize) {
        let base_len = self.base_len();
        match &self.base {
            Some(base) if place < base_len => (base.entries(), base.folded(), base.written(), place as usize),
            _ => (&self.entries, &self.folded, &self.written, (place - base_len) as usize),
        }
    }

    /// An entry's name as written.
    pub fn name(&self, place: u32) -> Cow<'_, OsStr> {
        let (entries, folded, written, at) = self.run(place);
        let entry = &entries[at];
        if entry.written == AS_FOLDED {
            Cow::Borrowed(OsStr::new(folded_in(entries, folded, at)))
        } else {
            let bytes = &written[entry.written as usize..][..entry.written_len as usize];
            let wide: Vec<u16> = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
            Cow::Owned(OsString::from_wide(&wide))
        }
    }

    /// An entry's name case folded.
    pub fn folded_name(&self, place: u32) -> &str {
        let (entries, folded, _, at) = self.run(place);
        folded_in(entries, folded, at)
    }

    /// An entry's whole path, from `root` (the drive's, "C:\"); none where a folder on the way is unknown or gone.
    pub fn path(&self, place: u32, root: &str) -> Option<PathBuf> {
        let mut parts = Vec::new();
        let mut at = place;
        while at != ROOT {
            if at >= self.len() {
                return None;
            }
            let entry = self.entry(at);
            if !entry.alive() || parts.len() > DEEPEST as usize {
                return None;
            }
            parts.push(self.name(at));
            at = entry.parent;
        }
        let mut path = PathBuf::from(root);
        path.extend(parts.iter().rev());
        Some(path)
    }

    /// The folder at `path` (from the root, by its names: on a drive whose folders are known so), or else the last
    /// folder on the way to it that is known.
    pub fn folder_at(&self, path: &std::path::Path) -> u32 {
        let mut folder = ROOT;
        for part in path.components() {
            let found = self.held_by(folder).into_iter().find(|&place| self.entry(place).folder() && self.name(place) == part.as_os_str());
            match found {
                Some(place) => folder = place,
                None => break,
            }
        }
        folder
    }

    pub fn set_flag(&mut self, place: u32, flag: u16, on: bool) {
        let mut entry = self.entry(place);
        let flags = if on { entry.flags | flag } else { entry.flags & !flag };
        if flags != entry.flags {
            entry.flags = flags;
            self.set_entry(place, entry);
        }
    }

    fn kill(&mut self, place: u32) {
        let mut entry = self.entry(place);
        if !entry.alive() {
            return;
        }
        entry.flags |= flag::DEAD;
        self.set_entry(place, entry);
        self.dead += 1;
        // (Its id no folder's any more, unless it is another's now: moved, it was given to where it went first.)
        if entry.folder() {
            if let Some(id) = self.id(place) {
                if self.known(id) == Some(place) {
                    self.folders.insert(id, None);
                    self.since.folders.insert(id);
                }
            }
        }
    }

    /// The live entries in each of `folders`.
    pub fn children(&self, folders: &HashSet<u32>) -> HashMap<u32, Vec<u32>> {
        folders
            .iter()
            .filter_map(|&folder| {
                let held = self.held_by(folder);
                (!held.is_empty()).then_some((folder, held))
            })
            .collect()
    }

    /// The live entries in `folder`, in order: those the base had in it and those that may have come since, each as
    /// it is now. (Looked up, never looked for through all the entries.)
    fn held_by(&self, folder: u32) -> Vec<u32> {
        let came = self.adopted.get(&folder).into_iter().flatten().copied();
        let mut held: Vec<u32> = self
            .kept_in(folder)
            .chain(came)
            .filter(|&place| {
                let entry = self.entry(place);
                entry.alive() && entry.parent == folder
            })
            .collect();
        held.sort_unstable();
        held.dedup();
        held
    }

    /// Each live entry in `folder` given to `each` once, in no order: as `held_by`, with nothing made where nothing came
    /// to the folder since it was kept.
    pub fn each_in(&self, folder: u32, mut each: impl FnMut(u32, Entry)) {
        let kept = self.kept_in(folder);
        let mut came: Vec<u32> = self.adopted.get(&folder).into_iter().flatten().copied().filter(|place| !kept.contains(place)).collect();
        came.sort_unstable();
        came.dedup();
        for place in kept.chain(came) {
            let entry = self.entry(place);
            if entry.alive() && entry.parent == folder {
                each(place, entry);
            }
        }
    }

    /// What `folder` holds at any depth, with its `most` largest (see `Within`): its files as large as listed (as
    /// Explorer tells a folder's size), but those kept in the cloud alone, and nothing through links.
    pub fn within(&self, folder: u32, most: usize) -> Within {
        let (mut all, mut direct, mut inner) = (Within::default(), Vec::new(), Vec::new());
        self.each_in(folder, |place, entry| direct.push((place, entry)));
        for (place, entry) in direct {
            let (mut bytes, mut files) = (0, 0);
            let mut count = |place: u32, entry: Entry| match entry.flags & (flag::FOLDER | flag::LINK | flag::CLOUD) {
                0 => {
                    files += 1;
                    bytes += self.stat(place).size;
                    None
                }
                flag::FOLDER => Some(place),
                _ => None,
            };
            inner.extend(count(place, entry));
            while let Some(folder) = inner.pop() {
                self.each_in(folder, |place, entry| inner.extend(count(place, entry)));
            }
            all.bytes += bytes;
            all.files += files;
            let at = all.largest.partition_point(|&(_, larger)| larger >= bytes);
            if bytes > 0 && at < most {
                all.largest.truncate(most - 1);
                all.largest.insert(at, (place, bytes));
            }
        }
        all
    }

    /// The place of the folder at `path` (from the root, by its names, their case let be): none where a name on the way
    /// is not known, or no folder's, or a link's.
    pub fn place_of(&self, path: &std::path::Path) -> Option<u32> {
        let mut folder = ROOT;
        for part in path.components() {
            let name = part.as_os_str().to_string_lossy().to_lowercase();
            let mut found = None;
            self.each_in(folder, |place, entry| {
                if entry.flags & (flag::FOLDER | flag::LINK) == flag::FOLDER && found.is_none() && self.name(place).to_string_lossy().to_lowercase() == name {
                    found = Some(place);
                }
            });
            folder = found?;
        }
        Some(folder)
    }

    /// The place of the file or folder at `path` (as `place_of` finds a folder's): none where it is not known.
    pub fn found_at(&self, path: &std::path::Path) -> Option<u32> {
        let name = path.file_name()?.to_string_lossy().to_lowercase();
        let folder = self.place_of(path.parent()?)?;
        let mut found = None;
        self.each_in(folder, |place, _| {
            if found.is_none() && self.name(place).to_string_lossy().to_lowercase() == name {
                found = Some(place);
            }
        });
        found
    }

    /// Whether the entry at `place` is in `folder`, at any depth (not it itself).
    pub fn lies_in(&self, place: u32, folder: u32) -> bool {
        let mut at = place;
        while at != ROOT && at < self.len() {
            at = self.entry(at).parent;
            if at == folder {
                return true;
            }
        }
        false
    }

    /// Whether what changes in `folder` may change what `other` holds: it is it, or in it, or it is on the way to it.
    pub fn concerns(&self, folder: u32, other: u32) -> bool {
        let within = |mut at: u32, of: u32| loop {
            if at == of {
                return true;
            }
            if at == ROOT || at >= self.len() {
                return false;
            }
            at = self.entry(at).parent;
        };
        within(folder, other) || within(other, folder)
    }

    /// The base's entries that were in `folder` as it was kept: together, as the base's entries (but the root, the
    /// first) are in order of their folders' places (see `write`).
    fn kept_in(&self, folder: u32) -> std::ops::Range<u32> {
        let Some(base) = &self.base else { return 0..0 };
        let entries = &base.entries()[1..];
        let from = entries.partition_point(|entry| entry.parent < folder);
        let to = from + entries[from..].partition_point(|entry| entry.parent == folder);
        from as u32 + 1..to as u32 + 1
    }

    /// `folder` as it is listed now, against `before`, its entries when the round began: names gone marked dead
    /// (a folder only once the round is finished, as it may have moved), new ones added, folders found that are to
    /// be listed noted in `changes` (and marked so till they are). (All its names at once: see `relisting` for them
    /// part by part.)
    pub fn list(&mut self, folder: u32, items: &[Item], before: &[u32], changes: &mut Changes) {
        let mut relisting = self.relisting(folder, before);
        self.list_part(&mut relisting, items, changes);
        self.listed(relisting, changes);
    }

    /// `folder` begun to be listed again, against `before` (see `list`), its names put in part by part as they are
    /// listed (`list_part`), and those it had not found marked gone once all are (`listed`).
    pub fn relisting(&self, folder: u32, before: &[u32]) -> Relisting {
        let by_name = before.iter().filter(|&&place| self.entry(place).alive()).map(|&place| (self.name(place).into_owned(), place)).collect();
        Relisting { folder, by_name }
    }

    /// A part of the names of a folder being listed again put in (see `list`). Its entries are matched as they are now,
    /// not as they were as it was begun: one marked dead since, as another folder's listing between two parts found it
    /// moved there, is matched by none (as it is by none in a folder listed whole after that one).
    pub fn list_part(&mut self, relisting: &mut Relisting, items: &[Item], changes: &mut Changes) {
        let (folder, by_name) = (relisting.folder, &mut relisting.by_name);
        for item in items {
            let name = OsString::from_wide(&item.name);
            let flags = item.flags();
            let child = by_name.remove(&name).filter(|&child| self.entry(child).alive());
            // (Where the drive keeps no ids, a folder is the one of its name.)
            let id = if self.by_id { item.id } else { child.and_then(|child| self.id(child)).unwrap_or_else(|| self.make_id()) };
            if let Some(child) = child {
                let was = self.entry(child);
                let same = match (was.folder(), item.folder()) {
                    (true, true) => self.id(child) == Some(id),
                    (false, false) => true,
                    _ => false,
                };
                if same {
                    let kept = was.flags & (flag::FOLDER | flag::CHINESE | flag::UNREAD | flag::STALE);
                    if kept | flags != was.flags {
                        self.set_entry(child, Entry { flags: kept | flags, ..was });
                    }
                    if self.stat(child) != item.stat {
                        self.set_stat(child, item.stat);
                    }
                    // (A link before, its names are listed now.)
                    if was.flags & flag::LINK != 0 && item.followed() {
                        self.set_flag(child, flag::STALE, true);
                        changes.to_list.push((child, id));
                    }
                    continue;
                }
                if was.folder() {
                    changes.missing.push(child);
                } else {
                    self.kill(child);
                }
            }
            if item.folder() && self.by_id {
                if let Some(old) = self.folder(id) {
                    // Moved here, or renamed: its entries go with it.
                    let place = self.add(folder, &item.name, flags | (self.entry(old).flags & (flag::UNREAD | flag::STALE)), item.stat);
                    self.set_id(place, id);
                    self.kill(old);
                    changes.moved.insert(old, place);
                    continue;
                }
            }
            let place = self.add(folder, &item.name, if item.followed() { flags | flag::STALE } else { flags }, item.stat);
            if item.folder() {
                self.set_id(place, id);
                if item.followed() {
                    changes.to_list.push((place, id));
                }
            }
        }
    }

    /// A folder being listed again listed whole: the entries it held that it was not found to hold marked gone (see
    /// `list`).
    pub fn listed(&mut self, relisting: Relisting, changes: &mut Changes) {
        for (_, place) in relisting.by_name {
            if self.entry(place).folder() {
                changes.missing.push(place);
            } else {
                self.kill(place);
            }
        }
    }

    /// The round finished: moved folders' entries put in them where they are now, and folders gone marked dead
    /// with all they held.
    pub fn finish(&mut self, changes: Changes) {
        if !changes.moved.is_empty() {
            let moved = |mut place: u32| {
                while let Some(&to) = changes.moved.get(&place) {
                    place = to;
                }
                place
            };
            for (_, held) in self.children(&changes.moved.keys().copied().collect()) {
                for place in held {
                    let entry = self.entry(place);
                    self.set_entry(place, Entry { parent: moved(entry.parent), ..entry });
                }
            }
        }
        let mut gone: HashSet<u32> = HashSet::new();
        for place in changes.missing {
            if self.entry(place).alive() {
                self.kill(place);
                gone.insert(place);
            }
        }
        self.kill_within(gone);
    }

    /// Everything within `folders` (marked dead already) marked dead.
    pub fn kill_within(&mut self, mut folders: HashSet<u32>) {
        while !folders.is_empty() {
            let mut within = HashSet::new();
            for (_, held) in self.children(&folders) {
                for place in held {
                    let folder = self.entry(place).folder();
                    self.kill(place);
                    if folder {
                        within.insert(place);
                    }
                }
            }
            folders = within;
        }
    }

    /// `folder` could not be listed as the user may not: what it held is not shown any more.
    pub fn denied(&mut self, folder: u32, before: &[u32]) {
        let mut gone = HashSet::new();
        for &place in before {
            if self.entry(place).alive() {
                self.kill(place);
                if self.entry(place).folder() {
                    gone.insert(place);
                }
            }
        }
        self.kill_within(gone);
        self.set_flag(folder, flag::UNREAD, true);
    }

    /// Whether enough is dead to be left out (see `write`).
    pub fn untidy(&self) -> bool {
        self.dead > 65_536 && self.dead * 4 > self.len() as usize
    }

    /// The places of the live entries whose folded names hold `words` (folded), in order, looked for by `threads`
    /// threads at once, each through its share of the names.
    pub fn holding(&self, words: &str, threads: usize) -> Vec<u32> {
        let finder = Finder::new(words.as_bytes());
        let alive = |place: u32| self.entry(place).alive();
        let mut found = match &self.base {
            Some(base) => look_through(&finder, base.folded(), base.entries(), 0, threads, &alive),
            None => Vec::new(),
        };
        found.extend(look_through(&finder, &self.folded, &self.entries, self.base_len(), threads, &alive));
        found
    }

    /// The places of the live files (not folders) named `name`, or `name` and one of `extensions` after a dot, case
    /// folded, looked for by `threads` threads at once (see `holding`).
    pub fn files_named(&self, name: &str, extensions: &[&str], threads: usize) -> Vec<u32> {
        let folded: String = name.chars().flat_map(char::to_lowercase).collect();
        let named = |place: u32| {
            let named = self.folded_name(place);
            named == folded || named.strip_prefix(folded.as_str()).and_then(|rest| rest.strip_prefix('.')).is_some_and(|extension| extensions.iter().any(|one| one.eq_ignore_ascii_case(extension)))
        };
        self.holding(&folded, threads).into_iter().filter(|&place| !self.entry(place).folder() && named(place)).collect()
    }

    /// The places of the live entries whose names hold Chinese characters.
    pub fn chinese(&self) -> impl Iterator<Item = u32> + '_ {
        let base = self.base.as_ref().map_or(&[][..], Base::chinese);
        base.iter().chain(&self.chinese).copied().filter(|&place| self.entry(place).alive())
    }

    /// About how much memory it holds of its own (what is mapped in of the base is not its own: see the top).
    pub fn held(&self) -> usize {
        self.entries.capacity() * size_of::<Entry>()
            + self.stats.capacity() * size_of::<Stat>()
            + self.changed_stats.capacity() * (size_of::<(u32, Stat)>() + 1)
            + self.folded.capacity()
            + self.written.capacity()
            + self.changed.capacity() * (size_of::<(u32, Entry)>() + 1)
            + self.folders.capacity() * (size_of::<(u64, Option<u32>)>() + 1)
            + self.ids.capacity() * size_of::<(u32, u64)>()
            + self.chinese.capacity() * 4
            + self.adopted.capacity() * (size_of::<(u32, Vec<u32>)>() + 1)
            + self.adopted.values().map(|places| places.capacity() * 4).sum::<usize>()
    }

    /// How deep each entry is (the root 0, what is in it 1, ...), `LEFT` for those left out as it is kept: the dead,
    /// what is in a dead folder (or one unknown), and what lies deeper than `DEEPEST`.
    fn depths(&self) -> Vec<u16> {
        const UNKNOWN: u16 = u16::MAX;
        let len = self.len();
        let mut depth = vec![UNKNOWN; len as usize];
        let mut chain = Vec::new();
        for place in 0..len {
            let mut at = place;
            let top = loop {
                if depth[at as usize] != UNKNOWN {
                    break depth[at as usize];
                }
                let entry = self.entry(at);
                if at == ROOT {
                    depth[0] = 0;
                    break 0;
                }
                // (A folder that is in itself, at last, is that deep too.)
                if !entry.alive() || entry.parent >= len || chain.len() >= DEEPEST as usize {
                    depth[at as usize] = LEFT;
                    break LEFT;
                }
                chain.push(at);
                at = entry.parent;
            };
            let mut deep = top;
            for &place in chain.iter().rev() {
                deep = if deep >= DEEPEST { LEFT } else { deep + 1 };
                depth[place as usize] = deep;
            }
            chain.clear();
        }
        depth
    }

    /// It as kept on disk (see `read`): the dead left out, and the rest placed anew, each after its folder (by how
    /// deep it is, then by its folder's new place, then as it was: the entries of a folder together, and all but the
    /// root in order of their folders' places). How many entries, bytes of names folded, bytes of names as written, folders with
    /// ids and names holding Chinese there are, then the entries, their stats, the names folded, the names as written, the
    /// folders' places, their ids, their order by id, and the places of those holding Chinese: each part from a
    /// multiple of 8 bytes, all little-endian, written as it is made (never all of it at once in memory).
    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let depth = self.depths();
        // The places anew: the old places in their new order, and the new place of each old one.
        let mut order = Vec::new();
        // Where each depth's entries start in it (and the last ends).
        let bounds = {
            let mut starts = vec![0u32; DEEPEST as usize + 2];
            for &deep in &depth {
                if deep != LEFT {
                    starts[deep as usize + 1] += 1;
                }
            }
            for at in 1..starts.len() {
                starts[at] += starts[at - 1];
            }
            let bounds = starts.clone();
            order.resize(starts[DEEPEST as usize + 1] as usize, 0u32);
            for (place, &deep) in depth.iter().enumerate() {
                if deep != LEFT {
                    order[starts[deep as usize] as usize] = place as u32;
                    starts[deep as usize] += 1;
                }
            }
            bounds
        };
        drop(depth);
        // Each depth's entries by their folders' new places (those of the depth before, placed already), then as they
        // were; and placed so.
        let parents: Vec<u32> = (0..self.len()).map(|place| self.entry(place).parent).collect();
        let mut placed = vec![NONE; self.len() as usize];
        for deep in 0..=DEEPEST as usize {
            let (from, to) = (bounds[deep] as usize, bounds[deep + 1] as usize);
            let run = &mut order[from..to];
            run.sort_by_key(|&old| if old == ROOT { 0 } else { placed[parents[old as usize] as usize] });
            for (new, &old) in (from..).zip(run.iter()) {
                placed[old as usize] = new as u32;
            }
        }
        drop(parents);
        // The folders kept with their ids (each id one folder's: the one it is known for), and those holding Chinese.
        let mut ids: Vec<(u32, u64)> = Vec::new();
        let mut chinese = 0usize;
        let (mut folded, mut written) = (0usize, 0usize);
        for &old in &order {
            let entry = self.entry(old);
            let (entries, _, _, at) = self.run(old);
            folded += self.folded_name(old).len() + 1;
            if entries[at].written != AS_FOLDED {
                written += entries[at].written_len as usize;
            }
            if entry.flags & flag::CHINESE != 0 {
                chinese += 1;
            }
            if entry.folder() {
                if let Some(id) = self.id(old).filter(|&id| self.known(id) == Some(old)) {
                    ids.push((placed[old as usize], id));
                }
            }
        }
        if folded > u32::MAX as usize || written > u32::MAX as usize {
            return Err(io::Error::other("too many names to keep"));
        }
        let mut out = Counted { out, wrote: 0 };
        for count in [order.len(), folded, written, ids.len(), chinese] {
            out.write_all(&(count as u64).to_le_bytes())?;
        }
        // The entries.
        let (mut name_at, mut written_at) = (0u32, 0u32);
        for &old in &order {
            let entry = self.entry(old);
            let (entries, _, _, at) = self.run(old);
            let parent = if old == ROOT { NONE } else { placed[entry.parent as usize] };
            let (written_from, written_len) = match entries[at].written {
                AS_FOLDED => (AS_FOLDED, 0),
                _ => (written_at, entries[at].written_len),
            };
            written_at += u32::from(written_len);
            for part in [parent, name_at, written_from] {
                out.write_all(&part.to_le_bytes())?;
            }
            out.write_all(&written_len.to_le_bytes())?;
            out.write_all(&(entry.flags & !flag::DEAD).to_le_bytes())?;
            name_at += self.folded_name(old).len() as u32 + 1;
        }
        // Their stats.
        for &old in &order {
            let stat = self.stat(old);
            out.write_all(&stat.written.to_le_bytes())?;
            out.write_all(&stat.size.to_le_bytes())?;
        }
        // The names, folded, then as written.
        for &old in &order {
            out.write_all(self.folded_name(old).as_bytes())?;
            out.write_all(&[0])?;
        }
        out.pad()?;
        for &old in &order {
            let (entries, _, run, at) = self.run(old);
            let entry = entries[at];
            if entry.written != AS_FOLDED {
                out.write_all(&run[entry.written as usize..][..entry.written_len as usize])?;
            }
        }
        out.pad()?;
        // The folders: their places, their ids, their order by id.
        for &(place, _) in &ids {
            out.write_all(&place.to_le_bytes())?;
        }
        out.pad()?;
        for &(_, id) in &ids {
            out.write_all(&id.to_le_bytes())?;
        }
        let mut by_id: Vec<u32> = (0..ids.len() as u32).collect();
        by_id.sort_unstable_by_key(|&at| ids[at as usize].1);
        for at in by_id {
            out.write_all(&at.to_le_bytes())?;
        }
        out.pad()?;
        // Those holding Chinese.
        for (new, &old) in order.iter().enumerate() {
            if self.entry(old).flags & flag::CHINESE != 0 {
                out.write_all(&(new as u32).to_le_bytes())?;
            }
        }
        out.pad()?;
        Ok(())
    }

    /// It as `write` kept it in `bytes`, from `at` to `end` (where its parts are, a multiple of 8 bytes from where
    /// `bytes` start), of a drive whose folders are known `by_id`, given ids up to `made`: each part checked to be
    /// what it can be, and all of them to agree (none where one is not).
    pub fn read(bytes: Bytes, at: usize, end: usize, by_id: bool, made: u64) -> Option<Index> {
        let slice = bytes.slice();
        let mut counts = [0usize; 5];
        for (n, count) in counts.iter_mut().enumerate() {
            *count = usize::try_from(u64::from_le_bytes(slice.get(at + n * 8..at + n * 8 + 8)?.try_into().ok()?)).ok()?;
        }
        let [entries, folded, written, folders, chinese] = counts;
        if entries == 0 || entries >= NONE as usize || folded > u32::MAX as usize || written > u32::MAX as usize || folders > entries || chinese > entries {
            return None;
        }
        // Where each part is.
        let mut next = at + 40;
        let mut part = |len: usize| -> Option<usize> {
            let from = next;
            next = from.checked_add(len)?.next_multiple_of(8);
            Some(from)
        };
        let base = Base {
            entries: (part(entries.checked_mul(16)?)?, entries),
            stats: part(entries.checked_mul(16)?)?,
            folded: (part(folded)?, folded),
            written: (part(written)?, written),
            places: (part(folders * 4)?, folders),
            ids: part(folders * 8)?,
            by_id: part(folders * 4)?,
            chinese: (part(chinese * 4)?, chinese),
            bytes,
        };
        if next != end || end > base.bytes.slice().len() {
            return None;
        }
        let (all, names, run) = (cast::<Entry>(base.bytes.slice(), base.entries.0, entries)?, base.folded(), base.written());
        cast::<Stat>(base.bytes.slice(), base.stats, entries)?;
        let (places, ids, order, held) = (cast::<u32>(base.bytes.slice(), base.places.0, folders)?, cast::<u64>(base.bytes.slice(), base.ids, folders)?, cast::<u32>(base.bytes.slice(), base.by_id, folders)?, cast::<u32>(base.bytes.slice(), base.chinese.0, chinese)?);
        // Names: each where the one before ended, ended by a 0 and nowhere else, as UTF-8; as written within what is
        // kept, whole UTF-16 units. Each entry after its folder, which is a folder; none dead, the root first.
        std::str::from_utf8(names).ok()?;
        let root = all[ROOT as usize];
        if root.parent != NONE || !root.folder() || root.flags & flag::LINK != 0 {
            return None;
        }
        let mut name_at = 0usize;
        let mut holding = 0usize;
        for (place, entry) in all.iter().enumerate() {
            let name_end = all.get(place + 1).map_or(names.len(), |after| after.at as usize);
            if entry.at as usize != name_at || name_end <= name_at || name_end > names.len() || names[name_end - 1] != 0 || names[name_at..name_end - 1].contains(&0) {
                return None;
            }
            name_at = name_end;
            if entry.written != AS_FOLDED && (entry.written_len == 0 || entry.written_len % 2 != 0 || (entry.written as usize).checked_add(entry.written_len as usize)? > run.len()) {
                return None;
            }
            if entry.written == AS_FOLDED && entry.written_len != 0 {
                return None;
            }
            if entry.flags & !flag::ALL != 0 || !entry.alive() {
                return None;
            }
            if place != ROOT as usize && (entry.parent as usize >= place || !all[entry.parent as usize].folder()) {
                return None;
            }
            // (Those of a folder together, in order of their folders: see `kept_in`.)
            if place > 1 && entry.parent < all[place - 1].parent {
                return None;
            }
            if entry.flags & flag::CHINESE != 0 {
                holding += 1;
            }
        }
        if name_at != names.len() || holding != chinese {
            return None;
        }
        // Folders: in order of their places, each a folder; by id, in order of their ids, each id one folder's.
        if places.windows(2).any(|two| two[0] >= two[1]) || places.iter().any(|&place| place as usize >= entries || !all[place as usize].folder()) {
            return None;
        }
        if order.iter().any(|&at| at as usize >= folders) || order.windows(2).any(|two| ids[two[0] as usize] >= ids[two[1] as usize]) {
            return None;
        }
        if !by_id && ids.iter().any(|&id| id > made) {
            return None;
        }
        if held.windows(2).any(|two| two[0] >= two[1]) || held.iter().any(|&place| place as usize >= entries || all[place as usize].flags & flag::CHINESE == 0) {
            return None;
        }
        Some(Index { base: Some(base), made, ..Index::empty(by_id) })
    }

    /// The base it changed over (as it was last kept whole), told by the sum its file ends with: none where it has
    /// none.
    pub fn base_sum(&self) -> Option<u64> {
        let bytes = self.base.as_ref()?.bytes.slice();
        Some(u64::from_le_bytes(bytes.get(bytes.len().checked_sub(8)?..)?.try_into().ok()?))
    }

    /// How large the base is, in bytes (none where it has none).
    pub fn base_bytes(&self) -> usize {
        self.base.as_ref().map_or(0, |base| base.bytes.slice().len())
    }

    /// How many bytes what changed since what changed was last kept takes, kept (see `write_changes`).
    pub fn changes_len(&self) -> usize {
        let since = &self.since;
        CHANGES_HEADER
            + (self.entries.len() - since.entries) * ADDED
            + (self.folded.len() - since.folded)
            + (self.written.len() - since.written)
            + (self.ids.len() - since.ids) * 12
            + (self.chinese.len() - since.chinese) * 4
            + since.touched.len() * TOUCHED
            + since.folders.len() * FOLDER
            + since.adopted.len() * ADOPTED
    }

    /// What changed since what changed was last kept (since the base, the first time), to be kept after it (see
    /// `take_changes`): how much of each run was kept before (what it is kept after must have as much), how much is
    /// added to each, how many kept before changed, folders' places changed and entries put in folders there are,
    /// how many are dead and the ids given so far; then the entries added (their stats after each), their names folded
    /// and as written, the folders added with their ids, those holding Chinese, the entries kept before that changed
    /// (their folders, what they are, their stats: their names never change in place), the folders' places by their
    /// ids where they changed (none: no folder has the id any more), and the entries put in folders, in turn. All
    /// little-endian.
    pub fn write_changes(&self, out: &mut impl Write) -> io::Result<()> {
        let since = &self.since;
        let counts = [
            since.entries,
            since.folded,
            since.written,
            since.ids,
            since.chinese,
            self.entries.len() - since.entries,
            self.folded.len() - since.folded,
            self.written.len() - since.written,
            self.ids.len() - since.ids,
            self.chinese.len() - since.chinese,
            since.touched.len(),
            since.folders.len(),
            since.adopted.len(),
            self.dead,
        ];
        for count in counts {
            out.write_all(&(count as u64).to_le_bytes())?;
        }
        out.write_all(&self.made.to_le_bytes())?;
        for (entry, stat) in self.entries[since.entries..].iter().zip(&self.stats[since.entries..]) {
            for part in [entry.parent, entry.at, entry.written] {
                out.write_all(&part.to_le_bytes())?;
            }
            out.write_all(&entry.written_len.to_le_bytes())?;
            out.write_all(&entry.flags.to_le_bytes())?;
            out.write_all(&stat.written.to_le_bytes())?;
            out.write_all(&stat.size.to_le_bytes())?;
        }
        out.write_all(&self.folded[since.folded..])?;
        out.write_all(&self.written[since.written..])?;
        for &(place, id) in &self.ids[since.ids..] {
            out.write_all(&place.to_le_bytes())?;
            out.write_all(&id.to_le_bytes())?;
        }
        for &place in &self.chinese[since.chinese..] {
            out.write_all(&place.to_le_bytes())?;
        }
        for &place in &since.touched {
            let (entry, stat) = (self.entry(place), self.stat(place));
            out.write_all(&place.to_le_bytes())?;
            out.write_all(&entry.parent.to_le_bytes())?;
            out.write_all(&entry.flags.to_le_bytes())?;
            out.write_all(&stat.written.to_le_bytes())?;
            out.write_all(&stat.size.to_le_bytes())?;
        }
        for &id in &since.folders {
            let place = self.folders.get(&id).copied().flatten();
            out.write_all(&id.to_le_bytes())?;
            out.write_all(&[u8::from(place.is_some())])?;
            out.write_all(&place.unwrap_or(NONE).to_le_bytes())?;
        }
        for &(folder, place) in &since.adopted {
            out.write_all(&folder.to_le_bytes())?;
            out.write_all(&place.to_le_bytes())?;
        }
        Ok(())
    }

    /// What changed, as `write_changes` kept it, kept: what changes from now is kept after it.
    pub fn changes_kept(&mut self) {
        self.since = Since { entries: self.entries.len(), folded: self.folded.len(), written: self.written.len(), ids: self.ids.len(), chinese: self.chinese.len(), parts: true, ..Since::default() };
    }

    /// Whether what changed since the base was kept, a part of it or more (what changes now is kept after it).
    pub fn parts_kept(&self) -> bool {
        self.since.parts
    }

    /// What `write_changes` kept in `bytes` held over it again, after what it held already, as it was when that was
    /// kept; whether it was (not where it is not what it can be: kept after something else, or not as written; it
    /// is then as it was).
    pub fn take_changes(&mut self, bytes: &[u8]) -> bool {
        let taken = self.changes_from(bytes).is_some();
        if taken {
            self.changes_kept();
        }
        taken
    }

    fn changes_from(&mut self, bytes: &[u8]) -> Option<()> {
        let mut reading = Reading { bytes, at: 0 };
        let mut counts = [0usize; 14];
        for count in counts.iter_mut() {
            *count = usize::try_from(u64::from_le_bytes(reading.take(8)?.try_into().ok()?)).ok()?;
        }
        let [had_entries, had_folded, had_written, had_ids, had_chinese, added, folded_len, written_len, ids_len, chinese_len, touched_len, folders_len, adopted_len, dead] = counts;
        let made = u64::from_le_bytes(reading.take(8)?.try_into().ok()?);
        // (Kept after what it holds, and only that.)
        if [had_entries, had_folded, had_written, had_ids, had_chinese] != [self.entries.len(), self.folded.len(), self.written.len(), self.ids.len(), self.chinese.len()] {
            return None;
        }
        let base_len = self.base_len() as usize;
        let was_len = self.len() as usize;
        let len = was_len.checked_add(added)?;
        if len >= NONE as usize || dead > len || made < self.made || (self.by_id && made != self.made) {
            return None;
        }
        let u16_of = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        let u32_of = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let u64_of = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        let part = reading.take(added.checked_mul(ADDED)?)?;
        let added_entries: Vec<(Entry, Stat)> = part
            .chunks_exact(ADDED)
            .map(|one| (Entry { parent: u32_of(one, 0), at: u32_of(one, 4), written: u32_of(one, 8), written_len: u16_of(one, 12), flags: u16_of(one, 14) }, Stat { written: u64_of(one, 16) as i64, size: u64_of(one, 24) }))
            .collect();
        let folded = reading.take(folded_len)?;
        let written = reading.take(written_len)?;
        // Names: each where the one before ended, ended by a 0 and nowhere else, as UTF-8; as written within what is
        // held, whole UTF-16 units. Each entry in a folder there is (the root alone in none), and what it can be.
        std::str::from_utf8(folded).ok()?;
        let (folded_all, written_all) = (had_folded + folded_len, had_written + written_len);
        let mut name_at = had_folded;
        for (n, (entry, _)) in added_entries.iter().enumerate() {
            let name_end = added_entries.get(n + 1).map_or(folded_all, |(after, _)| after.at as usize);
            if entry.at as usize != name_at || name_end <= name_at || name_end > folded_all || folded[name_end - 1 - had_folded] != 0 || folded[name_at - had_folded..name_end - 1 - had_folded].contains(&0) {
                return None;
            }
            name_at = name_end;
            if entry.written != AS_FOLDED && (entry.written_len == 0 || entry.written_len % 2 != 0 || (entry.written as usize).checked_add(entry.written_len as usize)? > written_all) {
                return None;
            }
            if (entry.written == AS_FOLDED && entry.written_len != 0) || entry.flags & !flag::ALL != 0 {
                return None;
            }
            if entry.parent as usize >= len && !(entry.parent == NONE && was_len + n == ROOT as usize) {
                return None;
            }
        }
        if name_at != folded_all {
            return None;
        }
        let part = reading.take(ids_len.checked_mul(12)?)?;
        let ids: Vec<(u32, u64)> = part.chunks_exact(12).map(|one| (u32_of(one, 0), u64_of(one, 4))).collect();
        let last_id = self.ids.last().map(|&(place, _)| place);
        if ids.windows(2).any(|two| two[0].0 >= two[1].0) || ids.first().is_some_and(|&(place, _)| last_id.is_some_and(|last| place <= last)) || ids.iter().any(|&(place, _)| (place as usize) < base_len || place as usize >= len) {
            return None;
        }
        let part = reading.take(chinese_len.checked_mul(4)?)?;
        let chinese: Vec<u32> = part.chunks_exact(4).map(|one| u32_of(one, 0)).collect();
        if chinese.iter().any(|&place| (place as usize) < base_len || place as usize >= len) {
            return None;
        }
        let part = reading.take(touched_len.checked_mul(TOUCHED)?)?;
        let touched: Vec<(u32, u32, u16, Stat)> = part.chunks_exact(TOUCHED).map(|one| (u32_of(one, 0), u32_of(one, 4), u16_of(one, 8), Stat { written: u64_of(one, 10) as i64, size: u64_of(one, 18) })).collect();
        if touched.iter().any(|&(place, parent, flags, _)| place as usize >= was_len || (parent as usize >= len && !(place == ROOT && parent == NONE)) || flags & !flag::ALL != 0) {
            return None;
        }
        let part = reading.take(folders_len.checked_mul(FOLDER)?)?;
        let folders: Vec<(u64, Option<u32>)> = part.chunks_exact(FOLDER).map(|one| (u64_of(one, 0), (one[8] == 1).then(|| u32_of(one, 9)), one[8])).filter_map(|(id, place, some)| (some <= 1).then_some((id, place))).collect();
        if folders.len() != folders_len || folders.iter().any(|&(_, place)| place.is_some_and(|place| place as usize >= len)) {
            return None;
        }
        let part = reading.take(adopted_len.checked_mul(ADOPTED)?)?;
        let adopted: Vec<(u32, u32)> = part.chunks_exact(ADOPTED).map(|one| (u32_of(one, 0), u32_of(one, 4))).collect();
        if adopted.iter().any(|&(folder, place)| folder as usize >= len || place as usize >= len) || reading.at != bytes.len() {
            return None;
        }
        // All of it what it can be: held.
        self.folded.extend_from_slice(folded);
        self.written.extend_from_slice(written);
        for (entry, stat) in added_entries {
            self.entries.push(entry);
            self.stats.push(stat);
        }
        self.ids.extend(ids);
        self.chinese.extend(chinese);
        for (place, parent, flags, stat) in touched {
            let entry = Entry { parent, flags, ..self.entry(place) };
            if (place as usize) < base_len {
                self.changed.insert(place, entry);
                match self.base.as_ref().is_some_and(|base| base.stats()[place as usize] == stat) {
                    true => self.changed_stats.remove(&place),
                    false => self.changed_stats.insert(place, stat),
                };
            } else {
                self.entries[place as usize - base_len] = entry;
                self.stats[place as usize - base_len] = stat;
            }
        }
        self.folders.extend(folders);
        for (folder, place) in adopted {
            self.adopted.entry(folder).or_default().push(place);
        }
        (self.dead, self.made) = (dead, made);
        Some(())
    }

    /// The ids given folders so far (where the drive keeps none).
    pub fn made(&self) -> u64 {
        self.made
    }
}

/// How long what `Index::write_changes` writes before its parts is (bytes).
const CHANGES_HEADER: usize = 15 * 8;

/// Bytes read on from the first, a part at a time.
struct Reading<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reading<'a> {
    /// The next `len` bytes, none where fewer are left.
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let part = self.bytes.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(part)
    }
}

/// How deep an entry left out as it is kept is (see `Index::depths`).
const LEFT: u16 = u16::MAX - 1;

/// What is written, and how much of it.
struct Counted<'a, W: Write> {
    out: &'a mut W,
    wrote: usize,
}

impl<W: Write> Counted<'_, W> {
    /// Zeros up to the next multiple of 8 bytes.
    fn pad(&mut self) -> io::Result<()> {
        let more = self.wrote.next_multiple_of(8) - self.wrote;
        self.write_all(&[0; 8][..more])
    }
}

impl<W: Write> Write for Counted<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let wrote = self.out.write(bytes)?;
        self.wrote += wrote;
        Ok(wrote)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: u32 = 0x20;
    const FOLDER: u32 = ATTRIBUTE_DIRECTORY;

    fn item(name: &str, id: u64, attributes: u32) -> Item {
        Item { name: name.encode_utf16().collect(), id, attributes, tag: 0, stat: Stat::default() }
    }

    /// One round of listing `folders` again, each as `listed` says it is now (as `walk::round` does it).
    fn round(index: &mut Index, folders: &[(u32, Vec<Item>)]) -> Vec<(u32, u64)> {
        let before = index.children(&folders.iter().map(|(folder, _)| *folder).collect());
        let mut changes = Changes::default();
        for (folder, items) in folders {
            index.list(*folder, items, before.get(folder).map_or(&[], Vec::as_slice), &mut changes);
        }
        let to_list = std::mem::take(&mut changes.to_list);
        index.finish(changes);
        to_list
    }

    fn paths(index: &Index) -> Vec<String> {
        let mut paths: Vec<String> = (1..index.len()).filter(|&place| index.entry(place).alive()).filter_map(|place| index.path(place, "C:\\")).map(|path| path.display().to_string()).collect();
        paths.sort();
        paths
    }

    fn place_of(index: &Index, path: &str) -> u32 {
        (0..index.len()).find(|&place| index.entry(place).alive() && index.path(place, "C:\\").is_some_and(|at| at.display().to_string() == path)).unwrap()
    }

    /// `index` as kept, and read again.
    fn kept(index: &Index) -> Index {
        let mut bytes = Vec::new();
        index.write(&mut bytes).unwrap();
        let end = bytes.len();
        Index::read(Bytes::owned(&bytes), 0, end, index.by_id, index.made).unwrap()
    }

    /// C:\Docs\Plan.txt, C:\Docs\Old\a.txt, C:\Music\歌.mp3.
    fn drive() -> Index {
        let mut index = Index::new(5, true);
        let found = round(&mut index, &[(ROOT, vec![item("Docs", 10, FOLDER), item("Music", 11, FOLDER), item("boot.ini", 12, FILE | ATTRIBUTE_HIDDEN)])]);
        assert_eq!(found.len(), 2);
        let docs = place_of(&index, "C:\\Docs");
        let music = place_of(&index, "C:\\Music");
        round(&mut index, &[(docs, vec![item("Plan.txt", 20, FILE), item("Old", 21, FOLDER)]), (music, vec![item("歌.mp3", 22, FILE)])]);
        let old = place_of(&index, "C:\\Docs\\Old");
        round(&mut index, &[(old, vec![item("a.txt", 30, FILE)])]);
        index
    }

    /// The drive's folders changed as each round says, on `index` (as built, or as kept and read again: the same).
    fn folders_listed_again_change_as_the_drive_did(mut index: Index) {
        assert_eq!(paths(&index), ["C:\\Docs", "C:\\Docs\\Old", "C:\\Docs\\Old\\a.txt", "C:\\Docs\\Plan.txt", "C:\\Music", "C:\\Music\\歌.mp3", "C:\\boot.ini"]);
        assert!(index.entry(place_of(&index, "C:\\boot.ini")).flags & flag::HIDDEN != 0);
        assert!(index.entry(place_of(&index, "C:\\Music\\歌.mp3")).flags & flag::CHINESE != 0);

        // Old moved into Music as Older, Plan.txt renamed, Music's song deleted: Old's file goes with it.
        let (docs, music) = (place_of(&index, "C:\\Docs"), place_of(&index, "C:\\Music"));
        let found = round(&mut index, &[(docs, vec![item("plan v2.txt", 20, FILE)]), (music, vec![item("Older", 21, FOLDER)])]);
        assert!(found.is_empty(), "a folder moved keeps what it holds, and is not listed again");
        assert_eq!(paths(&index), ["C:\\Docs", "C:\\Docs\\plan v2.txt", "C:\\Music", "C:\\Music\\Older", "C:\\Music\\Older\\a.txt", "C:\\boot.ini"]);
        assert_eq!(index.folder(21), Some(place_of(&index, "C:\\Music\\Older")));

        // Moved in a round listing only where it went (its old folder listed after): the same.
        let (docs, music) = (place_of(&index, "C:\\Docs"), place_of(&index, "C:\\Music"));
        round(&mut index, &[(docs, vec![item("plan v2.txt", 20, FILE), item("Older", 21, FOLDER)]), (music, vec![])]);
        assert_eq!(paths(&index), ["C:\\Docs", "C:\\Docs\\Older", "C:\\Docs\\Older\\a.txt", "C:\\Docs\\plan v2.txt", "C:\\Music", "C:\\boot.ini"]);

        // A folder deleted, and another made with its name: what it held is gone, the new one is listed.
        let docs = place_of(&index, "C:\\Docs");
        let found = round(&mut index, &[(docs, vec![item("plan v2.txt", 20, FILE), item("Older", 40, FOLDER)])]);
        assert_eq!(found, [(place_of(&index, "C:\\Docs\\Older"), 40)]);
        assert_eq!(paths(&index), ["C:\\Docs", "C:\\Docs\\Older", "C:\\Docs\\plan v2.txt", "C:\\Music", "C:\\boot.ini"]);
        assert_eq!(index.folder(21), None);

        // Docs gone whole.
        round(&mut index, &[(ROOT, vec![item("Music", 11, FOLDER), item("boot.ini", 12, FILE)])]);
        assert_eq!(paths(&index), ["C:\\Music", "C:\\boot.ini"]);
        assert_eq!(index.names(), 2);
        assert_eq!(index.folder(10), None);
        assert_eq!(index.folder(11), Some(place_of(&index, "C:\\Music")));
    }

    #[test]
    fn folders_listed_again_change_as_the_drive_did_in_memory() {
        folders_listed_again_change_as_the_drive_did(drive());
    }

    /// What changes since it was kept is kept over it, and found as the rest is.
    #[test]
    fn folders_listed_again_change_as_the_drive_did_over_what_was_kept() {
        let index = kept(&drive());
        assert!(index.entries.is_empty(), "all of it read where it lies");
        folders_listed_again_change_as_the_drive_did(index);
    }

    /// What each folder holds, looked through every entry.
    fn held_looked_through(index: &Index, folders: &HashSet<u32>) -> HashMap<u32, Vec<u32>> {
        let mut held: HashMap<u32, Vec<u32>> = HashMap::new();
        for place in 0..index.len() {
            let entry = index.entry(place);
            if entry.alive() && folders.contains(&entry.parent) {
                held.entry(entry.parent).or_default().push(place);
            }
        }
        held
    }

    /// What a folder holds is looked up, not looked for through every entry (each round of listing asked it of the
    /// whole drive, a million entries, every second something changed): the same as looked through, in memory, as
    /// kept (each folder's entries together there, though added to it at different times), and over what was kept.
    #[test]
    fn what_a_folder_holds_is_looked_up_as_it_is_now() {
        let mut index = Index::new(5, true);
        round(&mut index, &[(ROOT, vec![item("A", 10, FOLDER), item("B", 11, FOLDER)])]);
        let (a, b) = (place_of(&index, "C:\\A"), place_of(&index, "C:\\B"));
        round(&mut index, &[(a, vec![item("a1", 20, FILE), item("Deep", 21, FOLDER)]), (b, vec![item("b1", 22, FILE)])]);
        // (a2 added after b1: A's entries are not together in memory.)
        round(&mut index, &[(a, vec![item("a1", 20, FILE), item("Deep", 21, FOLDER), item("a2", 23, FILE)])]);
        let deep = place_of(&index, "C:\\A\\Deep");
        round(&mut index, &[(deep, vec![item("d1", 30, FILE)])]);
        let all = |index: &Index| (0..index.len()).filter(|&place| index.entry(place).alive() && index.entry(place).folder()).collect::<HashSet<u32>>();
        assert_eq!(index.children(&all(&index)), held_looked_through(&index, &all(&index)));

        let mut index = kept(&index);
        let parents: Vec<u32> = (1..index.len()).map(|place| index.entry(place).parent).collect();
        assert!(parents.windows(2).all(|two| two[0] <= two[1]), "kept in order of their folders");
        assert_eq!(index.children(&all(&index)), held_looked_through(&index, &all(&index)));

        // Over what was kept: Deep moved into B, a1 gone, b2 added, then B deleted with all it holds.
        let (a, b) = (place_of(&index, "C:\\A"), place_of(&index, "C:\\B"));
        round(&mut index, &[(a, vec![item("a2", 23, FILE)]), (b, vec![item("b1", 22, FILE), item("Deep", 21, FOLDER), item("b2", 24, FILE)])]);
        assert_eq!(paths(&index), ["C:\\A", "C:\\A\\a2", "C:\\B", "C:\\B\\Deep", "C:\\B\\Deep\\d1", "C:\\B\\b1", "C:\\B\\b2"]);
        assert_eq!(index.children(&all(&index)), held_looked_through(&index, &all(&index)));
        assert_eq!(index.folder_at(std::path::Path::new("B\\Deep")), place_of(&index, "C:\\B\\Deep"));
        round(&mut index, &[(ROOT, vec![item("A", 10, FOLDER)])]);
        assert_eq!(paths(&index), ["C:\\A", "C:\\A\\a2"]);
        assert_eq!(index.children(&all(&index)), held_looked_through(&index, &all(&index)));
        assert_eq!(paths(&kept(&index)), ["C:\\A", "C:\\A\\a2"]);
    }

    #[test]
    fn a_drive_keeping_no_ids_knows_its_folders_by_name() {
        let mut index = Index::new(5, false);
        round(&mut index, &[(ROOT, vec![item("Docs", 0, FOLDER)])]);
        let docs = place_of(&index, "C:\\Docs");
        round(&mut index, &[(docs, vec![item("a.txt", 0, FILE)])]);
        let found = round(&mut index, &[(ROOT, vec![item("Docs", 0, FOLDER), item("New", 0, FOLDER)])]);
        assert_eq!(found.len(), 1, "only the new folder is listed");
        assert_eq!(paths(&index), ["C:\\Docs", "C:\\Docs\\a.txt", "C:\\New"]);
        assert_eq!(index.folder_at(std::path::Path::new("Docs")), docs);
        assert_ne!(index.id(docs), index.id(place_of(&index, "C:\\New")));
        // Kept and read again, the ids given before are not given again.
        let mut index = kept(&index);
        let docs = place_of(&index, "C:\\Docs");
        round(&mut index, &[(docs, vec![item("a.txt", 0, FILE), item("Sub", 0, FOLDER)])]);
        let ids: HashSet<u64> = ["C:\\Docs", "C:\\New", "C:\\Docs\\Sub"].iter().filter_map(|path| index.id(place_of(&index, path))).collect();
        assert_eq!(ids.len(), 3);
    }

    /// A folder put in part by part, one of its folders moved and put in where it went by another folder's listing
    /// between two of its parts (that part read before the move), comes to what it came to listed whole after that
    /// other folder: the entry the move marked dead is not matched by the later part and brought back, where it was,
    /// the folder then in both places and its dead counted among the names.
    #[test]
    fn a_folder_put_in_part_by_part_brings_back_none_of_what_another_listing_marked_dead() {
        let made = || {
            let mut index = Index::new(5, true);
            round(&mut index, &[(ROOT, vec![item("A", 10, FOLDER), item("B", 11, FOLDER)])]);
            let (a, b) = (place_of(&index, "C:\\A"), place_of(&index, "C:\\B"));
            round(&mut index, &[(a, vec![item("a1", 20, FILE), item("Z", 21, FOLDER)])]);
            let z = place_of(&index, "C:\\A\\Z");
            round(&mut index, &[(z, vec![item("z.txt", 30, FILE)])]);
            let before = index.children(&HashSet::from([a, b]));
            (index, a, b, before)
        };
        let alive = |index: &Index| (1..index.len()).filter(|&place| index.entry(place).alive()).count();

        // In parts: A's first part put in, B listed (Z found there, moved from A), then A's part holding Z.
        let (mut parts, a, b, before) = made();
        let mut changes = Changes::default();
        let mut relisting = parts.relisting(a, &before[&a]);
        parts.list_part(&mut relisting, &[item("a1", 20, FILE)], &mut changes);
        parts.list(b, &[item("Z", 21, FOLDER)], before.get(&b).map_or(&[], Vec::as_slice), &mut changes);
        parts.list_part(&mut relisting, &[item("Z", 21, FOLDER)], &mut changes);
        parts.listed(relisting, &mut changes);
        parts.finish(changes);

        // Whole: B listed, then A.
        let (mut whole, a, b, before) = made();
        let mut changes = Changes::default();
        whole.list(b, &[item("Z", 21, FOLDER)], before.get(&b).map_or(&[], Vec::as_slice), &mut changes);
        whole.list(a, &[item("a1", 20, FILE), item("Z", 21, FOLDER)], &before[&a], &mut changes);
        whole.finish(changes);

        assert_eq!(paths(&parts), paths(&whole));
        assert_eq!(paths(&parts).iter().filter(|path| path.ends_with("\\Z")).count(), 1, "in one place: {:?}", paths(&parts));
        assert_eq!(parts.names(), alive(&parts), "the dead not counted among the names");
        assert_eq!(parts.folder(21), Some(place_of(&parts, &paths(&parts).into_iter().find(|path| path.ends_with("\\Z")).unwrap())));
    }

    #[test]
    fn denied_folders_hold_nothing() {
        let mut index = drive();
        let docs = place_of(&index, "C:\\Docs");
        let before = index.children(&HashSet::from([docs]));
        index.denied(docs, &before[&docs]);
        assert_eq!(paths(&index), ["C:\\Docs", "C:\\Music", "C:\\Music\\歌.mp3", "C:\\boot.ini"]);
        assert!(index.entry(docs).flags & flag::UNREAD != 0);
    }

    /// What `index` changed since what changed was last kept, as kept: taken to be kept.
    fn part(index: &mut Index) -> Vec<u8> {
        let mut part = Vec::new();
        index.write_changes(&mut part).unwrap();
        assert_eq!(part.len(), index.changes_len(), "as long as it was said to be");
        index.changes_kept();
        part
    }

    /// What changed since an index was kept whole, kept a part at a time (each what changed since the last) and held
    /// over it again in turn, is the index as it was: searched and changed on the same, kept whole the same. A part not
    /// as written, or not kept after what is held, is not taken, and the index stays as it was.
    #[test]
    fn what_changed_kept_part_by_part_is_the_same() {
        let whole = drive();
        let mut base = Vec::new();
        whole.write(&mut base).unwrap();
        let fresh = || Index::read(Bytes::owned(&base), 0, base.len(), true, whole.made).unwrap();
        let mut index = fresh();
        let nothing = part(&mut index);
        assert_eq!(nothing.len(), CHANGES_HEADER, "nothing changed");
        // Old moved into Music as Older, Plan.txt renamed, Music's song deleted, a file added with a stat.
        let (docs, music) = (place_of(&index, "C:\\Docs"), place_of(&index, "C:\\Music"));
        round(&mut index, &[(docs, vec![item("plan v2.txt", 20, FILE)]), (music, vec![item("Older", 21, FOLDER), Item { stat: Stat { written: 9, size: 3 }, ..item("新.txt", 23, FILE) }])]);
        let first = part(&mut index);
        // Changed on: entries kept in the first part changed again (one added there gone, a stat changed), more added.
        let music = place_of(&index, "C:\\Music");
        round(&mut index, &[(music, vec![item("Older", 21, FOLDER), Item { stat: Stat { written: 10, size: 4 }, ..item("新.txt", 23, FILE) }])]);
        let older = place_of(&index, "C:\\Music\\Older");
        round(&mut index, &[(older, vec![item("b.txt", 31, FILE)])]);
        let second = part(&mut index);

        let mut read = fresh();
        assert!(read.take_changes(&nothing));
        assert!(!read.take_changes(&second), "not kept after what it holds");
        assert!(read.take_changes(&first));
        assert!(!read.take_changes(&first), "held already");
        assert!(read.take_changes(&second));
        assert_eq!(paths(&read), paths(&index));
        assert_eq!(paths(&read), ["C:\\Docs", "C:\\Docs\\plan v2.txt", "C:\\Music", "C:\\Music\\Older", "C:\\Music\\Older\\b.txt", "C:\\Music\\新.txt", "C:\\boot.ini"]);
        assert_eq!((read.names(), read.dead, read.chinese().count()), (index.names(), index.dead, index.chinese().count()));
        assert_eq!(read.folder(21), index.folder(21));
        assert_eq!(read.stat(place_of(&read, "C:\\Music\\新.txt")), Stat { written: 10, size: 4 });
        let older = place_of(&read, "C:\\Music\\Older");
        assert_eq!(read.children(&HashSet::from([older])), index.children(&HashSet::from([older])));
        assert_eq!(paths(&kept(&read)), paths(&kept(&index)));
        // Changed on, the same as the one it was kept from, and so kept again.
        for one in [&mut index, &mut read] {
            let music = place_of(one, "C:\\Music");
            round(one, &[(music, vec![item("Older", 21, FOLDER)])]);
        }
        assert_eq!(paths(&read), paths(&index));
        let (from_index, from_read) = (part(&mut index), part(&mut read));
        assert_eq!(from_index.len(), from_read.len());

        // Not as written.
        for cut in [first.len() - 1, CHANGES_HEADER, 3] {
            let mut read = fresh();
            assert!(!read.take_changes(&first[..cut]), "cut short at {cut}");
            assert_eq!(paths(&read), paths(&whole), "as it was");
        }
        // (A name's end moved.)
        let mut moved = first.clone();
        moved[CHANGES_HEADER + 4] ^= 1;
        let mut read = fresh();
        assert!(!read.take_changes(&moved));
        assert_eq!(paths(&read), paths(&whole), "as it was");
    }

    /// Kept, the dead are left out, each entry is placed after its folder (one moved was placed after what it holds),
    /// names are as written, and what was read is the same as what was kept, but where its parts do not agree.
    #[test]
    fn kept_and_read_it_is_the_same() {
        let mut index = drive();
        let (docs, music) = (place_of(&index, "C:\\Docs"), place_of(&index, "C:\\Music"));
        round(&mut index, &[(docs, vec![item("Plan.txt", 20, FILE)]), (music, vec![item("歌.mp3", 22, FILE), item("Older", 21, FOLDER)])]);
        let was = paths(&index);
        assert!(index.entry(place_of(&index, "C:\\Music\\Older\\a.txt")).parent > place_of(&index, "C:\\Music\\Older\\a.txt"));
        let read = kept(&index);
        assert_eq!(paths(&read), was);
        assert_eq!(read.len() as usize, read.names() + 1);
        assert!((1..read.len()).all(|place| read.entry(place).parent < place));
        assert_eq!(read.folder(21), Some(place_of(&read, "C:\\Music\\Older")));
        assert_eq!(read.name(place_of(&read, "C:\\Music\\Older")), OsStr::new("Older"));
        assert_eq!(read.name(place_of(&read, "C:\\Docs\\Plan.txt")), OsStr::new("Plan.txt"));
        assert_eq!(read.chinese().count(), 1);
        // Kept again (read where it lies, and changed over it), the same again.
        assert_eq!(paths(&kept(&read)), was);

        let mut bytes = Vec::new();
        index.write(&mut bytes).unwrap();
        let end = bytes.len();
        assert!(Index::read(Bytes::owned(&bytes), 0, end - 8, true, 0).is_none(), "cut short");
        // (A name's end moved: the names are not where they were.)
        let mut moved = bytes.clone();
        moved[40 + 16 + 4] ^= 1;
        assert!(Index::read(Bytes::owned(&moved), 0, end, true, 0).is_none());
        // (An entry placed before its folder.)
        let mut before = bytes.clone();
        before[40 + 16..40 + 20].copy_from_slice(&3u32.to_le_bytes());
        assert!(Index::read(Bytes::owned(&before), 0, end, true, 0).is_none());
    }

    /// Each name has when it was written and how large it is as its folder was listed: changed as it is listed again
    /// (written since), kept and read again with it, and changed again over what was read (as a file is written after
    /// Glance starts).
    #[test]
    fn when_each_name_was_written_and_its_size_are_as_last_listed() {
        let with = |name: &str, id: u64, attributes: u32, written: i64, size: u64| Item { stat: Stat { written, size }, ..item(name, id, attributes) };
        let mut index = Index::new(5, true);
        round(&mut index, &[(ROOT, vec![with("Docs", 10, FOLDER, 50, 0), with("a.txt", 11, FILE, 100, 4096)])]);
        let docs = place_of(&index, "C:\\Docs");
        round(&mut index, &[(docs, vec![with("b.txt", 20, FILE, 200, 9)])]);
        let stat = |index: &Index, path: &str| index.stat(place_of(index, path));
        assert_eq!(stat(&index, "C:\\a.txt"), Stat { written: 100, size: 4096 });
        assert_eq!(stat(&index, "C:\\Docs"), Stat { written: 50, size: 0 });
        assert_eq!(stat(&index, "C:\\Docs\\b.txt"), Stat { written: 200, size: 9 });
        // a.txt written since: listed again, it is as it is now (the others as they were).
        round(&mut index, &[(ROOT, vec![with("Docs", 10, FOLDER, 60, 0), with("a.txt", 11, FILE, 300, 5000)])]);
        assert_eq!(stat(&index, "C:\\a.txt"), Stat { written: 300, size: 5000 });
        assert_eq!(stat(&index, "C:\\Docs"), Stat { written: 60, size: 0 });
        // Kept and read: the same; written again after, listed again over what was read.
        let mut read = kept(&index);
        assert_eq!((stat(&read, "C:\\a.txt"), stat(&read, "C:\\Docs\\b.txt")), (Stat { written: 300, size: 5000 }, Stat { written: 200, size: 9 }));
        let docs = place_of(&read, "C:\\Docs");
        round(&mut read, &[(docs, vec![with("b.txt", 20, FILE, 400, 12), with("c.txt", 21, FILE, 410, 1)])]);
        assert_eq!(stat(&read, "C:\\Docs\\b.txt"), Stat { written: 400, size: 12 });
        assert_eq!(stat(&read, "C:\\Docs\\c.txt"), Stat { written: 410, size: 1 });
        assert_eq!(stat(&read, "C:\\a.txt"), Stat { written: 300, size: 5000 });
        // And kept again (those changed over what was read among what is kept).
        let again = kept(&read);
        assert_eq!(stat(&again, "C:\\Docs\\b.txt"), Stat { written: 400, size: 12 });
        assert_eq!(stat(&again, "C:\\Docs\\c.txt"), Stat { written: 410, size: 1 });
    }

    /// What a folder holds at any depth is told: how large its files are together, how many there are, and what lies in
    /// it directly that is largest. Files kept in the cloud alone, and what is through links, are not counted; what
    /// changed since it was kept is (a file written, come, gone, a folder moved in), each once.
    #[test]
    fn what_a_folder_holds_is_told_whole() {
        let with = |name: &str, id: u64, attributes: u32, size: u64| Item { stat: Stat { written: 1, size }, ..item(name, id, attributes) };
        let mut index = Index::new(5, true);
        round(&mut index, &[(ROOT, vec![with("Docs", 10, FOLDER, 0), with("Away", 11, FOLDER, 0), with("a.txt", 12, FILE, 1000)])]);
        let (docs, away) = (place_of(&index, "C:\\Docs"), place_of(&index, "C:\\Away"));
        round(&mut index, &[(docs, vec![with("Old", 20, FOLDER, 0), with("b.txt", 21, FILE, 30), with("c.txt", 22, FILE, 70), with("cloud.txt", 23, FILE | 0x40_0000, 5000), with("Link", 24, FOLDER | 0x400, 0)]), (away, vec![with("Moves", 30, FOLDER, 0)])]);
        let old = place_of(&index, "C:\\Docs\\Old");
        let moves = place_of(&index, "C:\\Away\\Moves");
        round(&mut index, &[(old, vec![with("Older", 40, FOLDER, 0), with("d.txt", 41, FILE, 5)]), (moves, vec![with("m.txt", 50, FILE, 400)])]);
        let older = place_of(&index, "C:\\Docs\\Old\\Older");
        round(&mut index, &[(older, vec![with("e.txt", 60, FILE, 60)])]);
        let told = |index: &Index| {
            let within = index.within(index.place_of(std::path::Path::new("docs")).unwrap(), 2);
            let names: Vec<(String, u64)> = within.largest.iter().map(|&(place, bytes)| (index.name(place).to_string_lossy().into_owned(), bytes)).collect();
            (within.bytes, within.files, names)
        };
        let named = |names: &[(&str, u64)]| names.iter().map(|&(name, bytes)| (name.to_string(), bytes)).collect::<Vec<_>>();
        let first = (165, 4, named(&[("c.txt", 70), ("Old", 65)]));
        assert_eq!(told(&index), first);
        // Kept and read, the same; then one written, one come, one gone, and a folder moved in.
        let mut read = kept(&index);
        assert_eq!(told(&read), first);
        let docs = place_of(&read, "C:\\Docs");
        let away = place_of(&read, "C:\\Away");
        round(&mut read, &[(away, vec![]), (docs, vec![with("Old", 20, FOLDER, 0), with("b.txt", 21, FILE, 500), with("new.txt", 25, FILE, 1), with("cloud.txt", 23, FILE | 0x40_0000, 5000), with("Moves", 30, FOLDER, 0)])]);
        assert_eq!(told(&read), (966, 5, named(&[("b.txt", 500), ("Moves", 400)])));
        // And it brought here from the cloud.
        round(&mut read, &[(docs, vec![with("Old", 20, FOLDER, 0), with("b.txt", 21, FILE, 500), with("new.txt", 25, FILE, 1), with("cloud.txt", 23, FILE, 5000), with("Moves", 30, FOLDER, 0)])]);
        assert_eq!(told(&read), (5966, 6, named(&[("cloud.txt", 5000), ("b.txt", 500)])));
        assert_eq!(read.place_of(std::path::Path::new("Docs\\None")), None);
        // What changes in it, in what is in it or on the way to it may change what it holds.
        let (docs, old, away) = (place_of(&read, "C:\\Docs"), place_of(&read, "C:\\Docs\\Old"), place_of(&read, "C:\\Away"));
        assert!(read.concerns(docs, docs) && read.concerns(old, docs) && read.concerns(ROOT, docs));
        assert!(!read.concerns(away, docs) && !read.concerns(docs, away));
    }

    /// How long telling what a folder holds takes, of a drive as it was kept (its folder `GLANCE_INDEX`, its serial
    /// `GLANCE_SERIAL` in hex): its root, and each folder in it. Said, not judged.
    #[test]
    #[ignore = "reads a drive's kept index: GLANCE_INDEX, GLANCE_SERIAL"]
    fn telling_what_a_folder_holds_is_timed() {
        let folder = std::env::var("GLANCE_INDEX").expect("GLANCE_INDEX: the folder indexes are kept in");
        let serial = u32::from_str_radix(&std::env::var("GLANCE_SERIAL").expect("GLANCE_SERIAL: the drive's serial, in hex"), 16).unwrap();
        let (index, _) = super::super::store::kept_in(std::path::Path::new(&folder), serial).expect("kept");
        println!("{} names", index.names());
        let mut within = vec![ROOT];
        index.each_in(ROOT, |place, entry| if entry.folder() { within.push(place) });
        for folder in within {
            for _ in 0..2 {
                let begun = std::time::Instant::now();
                let held = index.within(folder, 3);
                println!("{:>9.1} ms  {:>8} files  {:>14} bytes  place {folder}", begun.elapsed().as_secs_f64() * 1000.0, held.files, held.bytes);
            }
        }
    }

    /// A name that is not whole Unicode (an unpaired surrogate, as NTFS allows) is kept as it is written.
    #[test]
    fn names_are_kept_as_written() {
        let mut index = Index::new(5, true);
        let odd = Item { name: vec![0x41, 0xD800, 0x62], id: 9, attributes: FILE, tag: 0, stat: Stat::default() };
        let mut changes = Changes::default();
        index.list(ROOT, &[odd, item("ÄBC.txt", 10, FILE)], &[], &mut changes);
        index.finish(changes);
        let read = kept(&index);
        let names: Vec<Vec<u16>> = (1..read.len()).map(|place| read.name(place).encode_wide().collect()).collect();
        assert!(names.contains(&vec![0x41, 0xD800, 0x62]));
        assert!(names.contains(&"ÄBC.txt".encode_utf16().collect()));
    }

    /// Files are found by their whole names, in any case, as a player tells what it plays (its file's name, with or
    /// without its extension): named so, or so and one of the extensions given; not a folder named so, nor a file whose
    /// name holds it among more.
    #[test]
    fn files_are_found_by_their_whole_names() {
        let mut index = Index::new(5, true);
        let items = vec![
            item("05. S.H.E - 河滨公园.flac", 3, FILE),
            item("05. S.H.E - 河滨公园.flac.bak", 4, FILE),
            item("05. s.h.e - 河滨公园.MP3", 5, FILE),
            item("05. S.H.E - 河滨公园", 6, FOLDER),
            item("x 05. S.H.E - 河滨公园.flac", 7, FILE),
            item("05. S.H.E - 河滨公园.txt", 8, FILE),
        ];
        round(&mut index, &[(ROOT, items)]);
        let named = |name: &str, threads: usize| {
            let mut found: Vec<String> = index.files_named(name, &["flac", "mp3"], threads).into_iter().map(|place| index.name(place).to_string_lossy().into_owned()).collect();
            found.sort();
            found
        };
        for threads in [1, 3] {
            assert_eq!(named("05. S.H.E - 河滨公园.flac", threads), ["05. S.H.E - 河滨公园.flac"]);
            assert_eq!(named("05. s.h.e - 河滨公园", threads), ["05. S.H.E - 河滨公园.flac", "05. s.h.e - 河滨公园.MP3"]);
            assert!(named("河滨公园", threads).is_empty());
        }
    }

    #[test]
    fn names_are_found_on_any_number_of_threads() {
        let mut index = Index::new(5, true);
        let items: Vec<Item> = (0..5000).map(|n| item(&format!("File {n}.TXT"), n, FILE)).collect();
        round(&mut index, &[(ROOT, items)]);
        let one = index.holding("12", 1);
        assert_eq!(one.len(), (0..5000).filter(|n| n.to_string().contains("12")).count());
        for threads in [2, 3, 7, 16] {
            assert_eq!(index.holding("12", threads), one);
        }
        assert_eq!(index.holding("file 4999.txt", 4).len(), 1);
        assert_eq!(index.name(index.holding("file 4999.txt", 4)[0]), OsStr::new("File 4999.TXT"));
        // Kept, and more added over it: found in both.
        let mut index = kept(&index);
        let more: Vec<Item> = (0..5000).map(|n| item(&format!("File {n}.TXT"), n, FILE)).chain((5000..5100).map(|n| item(&format!("File {n}.TXT"), n, FILE))).collect();
        round(&mut index, &[(ROOT, more)]);
        assert_eq!(index.holding("file 50", 4).len(), (0..5100).filter(|n| n.to_string().starts_with("50")).count());
    }
}
