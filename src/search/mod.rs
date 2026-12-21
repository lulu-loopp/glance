//! Searching this PC's files by name, as quickly as Everything does, with the user's own rights: every drive's
//! folders listed once (kept on disk after, and read from there: see `store`), then kept current as its change
//! journal says which folders changed (or, on a drive with none, as Windows tells of names changed while it is
//! watched). The user finds what they may list, and nothing else: no drive is opened whole, nothing is asked of the
//! sensors.
//!
//! Each drive's index is changed by one thread alone, its own (see `follow`), which keeps it anew on disk between
//! its rounds of listing (never in one, whose entries' places it holds), as what changed since it was last kept
//! grows, now and then, and as Glance quits: what changed since it was kept whole alone, till that grows large (see
//! `whole`).
//!
//! Not begun till the machine has settled after it started (see `settle`), or till search is called up, all of it on
//! threads in the background, listing through the machine's one pool (see `walk::Pool`).
//!
//! A drive listed whole (its first listing, or again, its changes lost) is listed in rounds (see `sweep`), its index
//! kept between them with where its journal was before the listing began (taken before it began, and kept with each
//! round's index: every folder listed since that place, or marked to be), and every folder not yet listed marked to be
//! (`flag::STALE`, as each folder found is till it is listed). The PC turned off as it is listed, Glance started again
//! reads the index kept on from there while the journal still holds all since that place (else it is listed whole
//! again, from where the journal is then): the folders marked are listed, those listed are not again, and what
//! changed in those meanwhile is read from the journal after, from that place. A change in a folder the index does not
//! know is passed over (a path is never made through a folder it does not know): the folder is in one not yet listed,
//! or was made since in one listed, whose change marks it, and is found whole as that one is listed.

pub mod content;
pub mod documents;
pub mod filtered;
mod windows_index;
pub mod drive;
pub mod index;
pub mod journal;
pub mod query;
mod radicals;
mod readings;
mod store;
pub mod walk;
mod watch;

use drive::Drive;
use index::{flag, Index};
pub use query::{Hit, Only, Order, Query, Sort};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, LazyLock, Mutex, Once, RwLock};
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};

/// GetDriveTypeW's removable, fixed and network drives (CDs are not looked at). Of these, only a drive that lies on a
/// disk is searched unless asked (see `searched`).
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;

/// How often the drives there are looked at again, the journal read (or what was told of a drive with none), and an
/// index kept that changed.
const DRIVES_EVERY: Duration = Duration::from_secs(5);
/// How long the drives there are first looked at, at most, before search is told they were (one slow to answer comes
/// as it does), and how often they are looked at meanwhile.
const FIRST_LOOK: Duration = Duration::from_secs(10);
const FIRST_LOOK_EVERY: Duration = Duration::from_millis(100);
const JOURNAL_EVERY: Duration = Duration::from_secs(1);
const KEEP_EVERY: Duration = Duration::from_secs(10 * 60);
/// How much of a journal's records is read at once (the rest at the next turn, a second after).
const JOURNAL_BATCH: usize = 4 << 20;
/// How much memory what changed since an index was kept may hold before it is kept anew.
const HELD_MOST: usize = 16 << 20;
/// How long an index not kept (the disk full, or failing) waits to be tried again: twice as long after each time it
/// fails, up to `KEEP_EVERY`.
const KEEP_RETRY: Duration = Duration::from_secs(60);
/// How long a drive being listed finds nothing before it is told as not answering (see `Standing::stalled`).
const NOT_ANSWERING: Duration = Duration::from_secs(30);
/// The shortest round of a drive's listing whole (see `sweep`).
const ROUND_LEAST: Duration = Duration::from_secs(30);
/// How long Glance quitting waits for the indexes to be kept.
const QUIT_WAIT: Duration = Duration::from_secs(3);

/// A drive being searched.
pub struct Volume {
    pub drive: Arc<Drive>,
    index: RwLock<Index>,
    /// How many names it held as it was last asked (told while its index is being changed: see `standing`).
    names: AtomicUsize,
    ready: AtomicBool,
    gone: AtomicBool,
    /// What its index is kept with (its journal and where it has come to, where it has one).
    kept: Mutex<Option<store::Kept>>,
    /// Asked to be kept (Glance quitting), and how many times it was kept or found to have nothing to keep since.
    keep_asked: AtomicBool,
    kept_times: AtomicU64,
    /// Whether its index holds its sizes as they are now, or as they were since Glance started: listed whole, or read
    /// as kept and all that changed since found.
    current: AtomicBool,
    /// The folders whose sizes were told (see `within`), by their ids.
    told: Mutex<HashMap<u64, Told>>,
    /// How many times its index was put anew in its place (read as kept, or kept anew and read back): its entries'
    /// places are not what they were before (see `read_drive`).
    replaced: AtomicU64,
}

/// A folder whose size was told: the number what it held then goes by (another each time it may have changed, never
/// given again), and whether anything in it may have changed since it was told last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Told {
    stamp: u64,
    changed: bool,
}

/// A number never given before.
fn stamp() -> u64 {
    static STAMPS: AtomicU64 = AtomicU64::new(0);
    STAMPS.fetch_add(1, Ordering::Relaxed)
}

impl Volume {
    fn new(drive: Arc<Drive>, index: Index) -> Volume {
        Volume { drive, index: RwLock::new(index), names: AtomicUsize::new(0), ready: AtomicBool::new(false), gone: AtomicBool::new(false), kept: Mutex::new(None), keep_asked: AtomicBool::new(false), kept_times: AtomicU64::new(0), current: AtomicBool::new(false), told: Mutex::new(HashMap::new()), replaced: AtomicU64::new(0) }
    }

    /// `index` put in its place, its entries' places not those of the one before.
    fn put(&self, index: Index) {
        // (Counted while it is held: no reader takes the new index with the count of the old.)
        let mut held = self.index.write().unwrap();
        *held = index;
        self.replaced.fetch_add(1, Ordering::Relaxed);
    }

    /// Its index holding all its names as they are now (see `current`): once more of the drives listed (see `listed`).
    fn caught_up(&self) {
        if !self.current.swap(true, Ordering::Relaxed) {
            LISTED.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Whether it is no longer followed: gone, or let go of as Windows asked to take it out.
    fn away(&self) -> bool {
        self.gone.load(Ordering::Relaxed) || self.drive.left()
    }

    /// Whether what was read of its index may no longer be so (see `search::read_since`).
    fn read_since(&self, replaced: u64, watch: &Watch) -> bool {
        self.away() || self.replaced.load(Ordering::Relaxed) != replaced || self.changed(watch)
    }

    /// Whether anything in the folder `watch` is of may have changed since its size was told.
    fn changed(&self, watch: &Watch) -> bool {
        self.told.lock().unwrap().get(&watch.id).is_none_or(|told| told.stamp != watch.stamp)
    }

    /// The folders at `listed` (by their places) listed again: those told that they are, are in, or are on the way to
    /// may have changed.
    fn relisted(&self, listed: &[u32]) {
        // (The index held before what was told, as `read_volume` holds them.)
        let index = self.index.read().unwrap();
        let mut told = self.told.lock().unwrap();
        if told.values().all(|told| told.changed) {
            return;
        }
        for (id, told) in told.iter_mut().filter(|(_, told)| !told.changed) {
            if index.folder(*id).is_none_or(|place| listed.iter().any(|&folder| index.concerns(folder, place))) {
                *told = Told { stamp: stamp(), changed: true };
            }
        }
    }
}

/// What tells whether anything in a folder whose size was told may have changed since (see `changed`): its drive, its
/// id there, and the number what it held then goes by (see `Told`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watch {
    root: String,
    id: u64,
    stamp: u64,
}

#[cfg(test)]
impl Watch {
    /// One of nothing.
    pub fn none() -> Watch {
        Watch { root: String::new(), id: 0, stamp: 0 }
    }
}

/// What a folder holds, as far as it is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holds {
    /// Its drive is not listed whole yet.
    Listing,
    /// It is not there, or on a drive search finds no names on (a network drive).
    Nowhere,
    /// How large the files in it at any depth are together and how many there are (see `index::Within`), and what lies
    /// in it directly that is largest, by name; and what tells whether that may have changed since: none where it may
    /// be what it held as Glance last ran (its drive's index read as kept, what changed since not found yet).
    Told { bytes: u64, files: u64, largest: Vec<(String, u64)>, watch: Option<Watch> },
}

/// What the folder at `path` holds, with its `most` largest (a folder by its path, or by where that leads through
/// links).
pub fn within(path: &Path, most: usize) -> Holds {
    match held_at(path, most) {
        Holds::Nowhere => match std::fs::canonicalize(path) {
            Ok(real) if rooted(&real) != rooted(path) => held_at(&real, most),
            _ => Holds::Nowhere,
        },
        holds => holds,
    }
}

/// `path` as its drive's root ("C:\\") and what follows it: none where it is not on a drive by its letter.
pub fn rooted(path: &Path) -> Option<(String, PathBuf)> {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else { return None };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else { return None };
    (parts.next() == Some(Component::RootDir)).then(|| (format!("{}:\\", letter.to_ascii_uppercase() as char), parts.as_path().to_path_buf()))
}

/// Whether `path` is on a drive whose names are found, by its letter (nothing of the drive asked: a server that does
/// not answer is waited for a long while): one fixed in this PC or that can be taken out, not looked at yet or
/// searched.
pub fn local(path: &Path) -> bool {
    rooted(path).is_some_and(|(root, _)| {
        matches!(unsafe { GetDriveTypeW(&HSTRING::from(&root)) }, DRIVE_FIXED | DRIVE_REMOVABLE)
            && SEATS.lock().unwrap().get(&root).is_none_or(|seat| !seat.decided.load(Ordering::Relaxed) || seat.searched.load(Ordering::Relaxed))
    })
}

/// Whether the drive at `root` is looked at (see `drives`): one fixed in this PC, one that can be taken out, or one on
/// the network.
fn found_on(root: &str) -> bool {
    matches!(unsafe { GetDriveTypeW(&HSTRING::from(root)) }, DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_REMOTE)
}

/// Whether a drive at `letter` with `label`, lying on what `backing` tells, is searched (see `wanted`).
fn searched(letter: char, label: &str, backing: crate::drives::Backing) -> bool {
    on() && wanted(&crate::app().settings.lock().unwrap().search_added_drives, letter, label, backing)
}

/// Whether, the file index on, a drive at `letter` with `label`, lying on what `backing` tells, is searched: one on a
/// disk, else as asked (as `added`, see `settings::AddedDrive`).
fn wanted(added: &[crate::settings::AddedDrive], letter: char, label: &str, backing: crate::drives::Backing) -> bool {
    backing == crate::drives::Backing::Disk || added.iter().any(|added| added.letter == letter && added.label == label)
}

/// Whether the file index is on, as the settings were last told (see `follow_settings`, `Settings::file_index`): no
/// drive is searched while it is off.
static ON: AtomicBool = AtomicBool::new(true);

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The file index turned on or off as `settings` say: each drive's thread woken to open its drive, or let it go, at
/// once (else as it next looks, within `DRIVES_EVERY`).
pub fn follow_settings(settings: &crate::settings::Settings) {
    turn(&ON, settings.file_index, &SEATS);
}

/// `on` turned to `to`, and each of `seats` roused where that changes it.
fn turn(on: &AtomicBool, to: bool, seats: &Mutex<HashMap<String, Arc<Seat>>>) {
    if on.swap(to, Ordering::Relaxed) != to {
        for seat in seats.lock().unwrap().values() {
            seat.rouse();
        }
    }
}

fn held_at(path: &Path, most: usize) -> Holds {
    let Some((root, rest)) = rooted(path) else { return Holds::Nowhere };
    let volume = VOLUMES.lock().unwrap().iter().find(|volume| volume.drive.path == root).cloned();
    let Some(volume) = volume else { return if looking(&root) { Holds::Listing } else { Holds::Nowhere } };
    if !volume.ready.load(Ordering::Relaxed) {
        return Holds::Listing;
    }
    held_on(&volume, &rest, most)
}

/// Whether the file or folder at `path` is there, as its drive's index tells it (nothing of the drive asked, so that a
/// window may ask, however slow the drive is to answer): none where its drive is not listed whole, or not searched.
pub fn there(path: &Path) -> Option<bool> {
    let (root, rest) = rooted(path)?;
    let volume = VOLUMES.lock().unwrap().iter().find(|volume| volume.drive.path == root).cloned()?;
    if !volume.ready.load(Ordering::Relaxed) {
        return None;
    }
    let index = volume.index.read().unwrap();
    Some(index.found_at(&rest).is_some())
}

/// What the folder at `rest` of `volume` holds, and told from then on whether it changed.
fn held_on(volume: &Volume, rest: &Path, most: usize) -> Holds {
    let index = volume.index.read().unwrap();
    let Some((place, id)) = index.place_of(rest).and_then(|place| Some((place, index.id(place)?))) else { return Holds::Nowhere };
    // (Before it is counted, the index as it is meanwhile: what changes it after is told. Several paths may lead to it,
    // each told by what it held as that one was told.)
    let stamp = {
        let mut told = volume.told.lock().unwrap();
        let told = told.entry(id).or_insert_with(|| Told { stamp: stamp(), changed: false });
        told.changed = false;
        told.stamp
    };
    let current = volume.current.load(Ordering::Relaxed);
    let held = index.within(place, most);
    let largest = held.largest.iter().map(|&(place, bytes)| (index.name(place).to_string_lossy().into_owned(), bytes)).collect();
    Holds::Told { bytes: held.bytes, files: held.files, largest, watch: current.then(|| Watch { root: volume.drive.path.clone(), id, stamp }) }
}

/// What reading a drive's index whole came to (see `read_drive`).
pub enum Reading<R> {
    /// Its drive is not listed whole yet.
    Listing,
    /// No drive by that root is searched (a network drive, or one gone).
    Nowhere,
    /// What was read, and what tells whether it may no longer be so (see `read_since`): how many times its index had
    /// been put anew (its entries' places), and what tells whether anything on the drive changed since.
    Read { read: R, replaced: u64, watch: Watch },
}

/// How a drive's index is, held to be read, against when it was read before (see `read_drive`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Since {
    /// Nothing on the drive changed since.
    Same,
    /// Something changed, its entries kept their places (an entry's place is never another's while the index is not
    /// put anew: what comes takes new ones).
    Changed,
    /// Put anew (its entries' places others), its drive gone and come again, or never read before.
    Anew,
}

/// The index of the drive at `root` ("C:\\") read by `read` as it is now, held from being changed meanwhile (what
/// changes on the drive is taken in after): an index's entries are known by their places only while it is not put
/// anew, which `Reading::Read` tells the number of (see `read_since`). `read` is told how it is against when it was
/// read as `since` tells (anew, with none), as it is held.
pub fn read_drive<R>(root: &str, since: Option<(u64, &Watch)>, read: impl FnOnce(&Index, Since) -> R) -> Reading<R> {
    #[cfg(test)]
    if let Some(drives) = PRETENDED.lock().unwrap().as_ref() {
        let Some((path, _, index)) = drives.iter().find(|(path, ..)| path.eq_ignore_ascii_case(root)) else { return Reading::Nowhere };
        let Some(id) = index.id(index::ROOT) else { return Reading::Nowhere };
        // (Never changed: read anew only where nothing of it was read before.)
        let read = read(index, if since.is_some() { Since::Same } else { Since::Anew });
        return Reading::Read { read, replaced: 0, watch: Watch { root: path.clone(), id, stamp: 0 } };
    }
    let volume = VOLUMES.lock().unwrap().iter().find(|volume| volume.drive.path.eq_ignore_ascii_case(root)).cloned();
    match volume {
        Some(volume) => read_volume(&volume, since, read),
        None if looking(&root.to_ascii_uppercase()) => Reading::Listing,
        None => Reading::Nowhere,
    }
}

/// `volume`'s index read by `read` (see `read_drive`).
fn read_volume<R>(volume: &Volume, since: Option<(u64, &Watch)>, read: impl FnOnce(&Index, Since) -> R) -> Reading<R> {
    if !volume.ready.load(Ordering::Relaxed) {
        return Reading::Listing;
    }
    let index = volume.index.read().unwrap();
    let Some(id) = index.id(index::ROOT) else { return Reading::Nowhere };
    // (Its count read under the hold of its index: put anew, both change together.)
    let replaced = volume.replaced.load(Ordering::Relaxed);
    // Whether it changed since, and its root told before it is read, under one hold: what changes it after is told.
    let (changed, stamp) = {
        let mut told = volume.told.lock().unwrap();
        let changed = match since {
            Some((before, _)) if volume.away() || replaced != before => Since::Anew,
            Some((_, watch)) if told.get(&watch.id).is_none_or(|told| told.stamp != watch.stamp) => Since::Changed,
            Some(_) => Since::Same,
            None => Since::Anew,
        };
        let told = told.entry(id).or_insert_with(|| Told { stamp: stamp(), changed: false });
        told.changed = false;
        (changed, told.stamp)
    };
    let read = read(&index, changed);
    Reading::Read { read, replaced, watch: Watch { root: volume.drive.path.clone(), id, stamp } }
}

/// Whether what was read of a drive's index (`replaced` and `watch`, as `read_drive` told them) may no longer be so:
/// its drive gone, its index put anew, or anything on it changed since.
pub fn read_since(replaced: u64, watch: &Watch) -> bool {
    #[cfg(test)]
    if PRETENDED.lock().unwrap().is_some() {
        return false;
    }
    let volumes = VOLUMES.lock().unwrap();
    volumes.iter().find(|volume| volume.drive.path == watch.root).is_none_or(|volume| volume.read_since(replaced, watch))
}

/// Whether anything in the folder `watch` is of may have changed since its size was told (its drive gone, or come again
/// since, too).
pub fn changed(watch: &Watch) -> bool {
    #[cfg(test)]
    if PRETENDED.lock().unwrap().is_some() {
        return false;
    }
    let volumes = VOLUMES.lock().unwrap();
    let Some(volume) = volumes.iter().find(|volume| volume.drive.path == watch.root) else { return true };
    volume.changed(watch)
}

/// How a drive's search stands.
#[derive(Clone, Debug)]
pub struct Standing {
    pub root: String,
    /// Its label (see `Drive::label`), and what it lies on.
    pub label: String,
    pub backing: crate::drives::Backing,
    /// Whether it is listed whole (else names are still being found), and how many were found as it was listed.
    pub ready: bool,
    pub names: usize,
    pub found: u64,
    /// Whether, listed still, it found nothing for `NOT_ANSWERING` (a drive whose server does not answer, as it may
    /// later).
    pub stalled: bool,
    /// Whether its index holds its names as they are now, or as they were as Glance last ran (read as kept, what
    /// changed since not found yet).
    pub current: bool,
}

/// What was found.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// How many names meet what was typed, and how many of them are folders' (the best of them in `hits`).
    pub total: usize,
    pub folders: usize,
    pub hits: Vec<Hit>,
}

static VOLUMES: Mutex<Vec<Arc<Volume>>> = Mutex::new(Vec::new());

/// Drives as if they were this PC's, in place of its own (each its root, "C:\\", its label, and its index, on a disk
/// of this PC's, listed whole and never changing): for the studio's pictures of the disk organizer. None: its own.
#[cfg(test)]
static PRETENDED: Mutex<Option<Vec<(String, String, Index)>>> = Mutex::new(None);

/// The drives searched taken to be `drives` (see `PRETENDED`), and the only drive letters seen; none: this PC's own
/// again.
#[cfg(test)]
pub fn pretend_drives(drives: Option<Vec<(String, String, Index)>>) {
    *PRETENDED.lock().unwrap() = drives;
}
/// Whether the drives there are have been found (as `drives` first looked).
static DRIVES_FOUND: AtomicBool = AtomicBool::new(false);

/// Whether the drives there are have been found yet (search started late, once the machine has settled, they are
/// not for a while: see `start`).
pub fn drives_found() -> bool {
    DRIVES_FOUND.load(Ordering::Relaxed)
}

/// How many times a drive's index has come to hold all its names as they are now (listed whole, or read as kept and
/// all that changed since found: see `Volume::caught_up`): more, where more may be found by name since.
static LISTED: AtomicU64 = AtomicU64::new(0);

/// Whether every drive there is holds all its names as they are now (see `Volume::current`): a file not found by its
/// name then is on none of them, as far as they are known (not before the drives are first found; a drive kept whole
/// as Glance last ran, not till all that changed since is found). And how many times a drive has come to (see
/// `LISTED`): a file not found then may be found once it is more (a drive listed whole, or another come).
pub fn listed() -> (bool, u64) {
    let whole = DRIVES_FOUND.load(Ordering::Relaxed) && VOLUMES.lock().unwrap().iter().all(|volume| volume.ready.load(Ordering::Relaxed) && volume.current.load(Ordering::Relaxed));
    (whole, LISTED.load(Ordering::Relaxed))
}

/// Starts finding the names on every drive, and keeping them current, on threads of its own, once the machine has
/// settled (once, and again it does nothing).
pub fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("glance: search drives".into()).spawn(|| {
            crate::settle::background("search: drives");
            crate::settle::wait(crate::settle::Work::Search);
            drives();
        });
    });
}

/// Search called up: its drives found now, settled or not.
pub fn asked() {
    crate::settle::want(crate::settle::Work::Search);
    start();
}

/// The drives there are, looked at now and then: each by a thread of its own (see `seat`), so that a drive slow to
/// answer (a server on the network that does not) holds none of the others, nor this one, which only sees which
/// letters there are.
fn drives() {
    let begun = Instant::now();
    loop {
        let present = unsafe { GetLogicalDrives() };
        let roots: Vec<String> = (0..26u8)
            .filter(|bit| present & (1 << bit) != 0)
            .map(|bit| format!("{}:\\", (b'A' + bit) as char))
            .filter(|root| found_on(root))
            .collect();
        let all_decided = {
            let mut seats = SEATS.lock().unwrap();
            for seat in seats.values() {
                seat.there.store(roots.contains(&seat.root), Ordering::Relaxed);
            }
            for root in &roots {
                if !seats.contains_key(root) {
                    let seat = Arc::new(Seat::new(root));
                    let started = std::thread::Builder::new().name(format!("glance: search drive {}", &root[..1])).spawn({
                        let seat = seat.clone();
                        move || sit(&seat)
                    });
                    if started.is_ok() {
                        seats.insert(root.clone(), seat);
                    }
                }
            }
            seats.values().all(|seat| seat.decided.load(Ordering::Relaxed))
        };
        // (Found once each drive was looked at, or, one slow to answer, after a while: search not held up by it.)
        if all_decided || begun.elapsed() >= FIRST_LOOK {
            DRIVES_FOUND.store(true, Ordering::Relaxed);
        }
        std::thread::sleep(if DRIVES_FOUND.load(Ordering::Relaxed) { DRIVES_EVERY } else { FIRST_LOOK_EVERY });
    }
}

/// The label of the drive at `root`, none where it has none or does not tell it.
fn label_of(root: &str) -> String {
    let mut label = [0u16; 261];
    let _ = unsafe { windows::Win32::Storage::FileSystem::GetVolumeInformationW(&HSTRING::from(root), Some(&mut label), None, None, None, None) };
    String::from_utf16_lossy(&label[..label.iter().position(|&c| c == 0).unwrap_or(label.len())])
}

/// Whether the drive at `root` may yet be searched: the drives not found yet, it not looked at yet, or asked to be read
/// and not opened yet (see `read_drive_asked`).
fn looking(root: &str) -> bool {
    !DRIVES_FOUND.load(Ordering::Relaxed) || SEATS.lock().unwrap().get(root).is_some_and(|seat| !seat.decided.load(Ordering::Relaxed) || seat.asked_at.lock().unwrap().is_some())
}

/// A drive's letter, as its thread follows it (see `sit`).
struct Seat {
    root: String,
    /// Whether the letter is there, as `drives` last looked.
    there: AtomicBool,
    /// Whether its drive was looked at once, and whether it is searched (see `searched`).
    decided: AtomicBool,
    searched: AtomicBool,
    /// What it lies on, and its label, as it was last looked at.
    backing: Mutex<Option<crate::drives::Backing>>,
    label: Mutex<String>,
    /// Since when it is asked to be read (see `read_drive_asked`), till it is opened, or no longer asked. And how many
    /// times it was asked to be read no more (see `stop_reading`, counted under `VOLUMES`' hold): a drive opened as
    /// it was is not followed.
    asked_at: Mutex<Option<Instant>>,
    stops: AtomicU64,
    /// Whether its thread is to look again at once (asked to be read, or no longer), and its waking.
    woken: Mutex<bool>,
    wake: Condvar,
}

impl Seat {
    fn new(root: &str) -> Seat {
        Seat { root: root.to_string(), there: AtomicBool::new(true), decided: AtomicBool::new(false), searched: AtomicBool::new(false), backing: Mutex::new(None), label: Mutex::new(String::new()), asked_at: Mutex::new(None), stops: AtomicU64::new(0), woken: Mutex::new(false), wake: Condvar::new() }
    }

    /// Its thread woken to look again at once.
    fn rouse(&self) {
        *self.woken.lock().unwrap() = true;
        self.wake.notify_all();
    }

    /// `DRIVES_EVERY` waited, or till it is roused.
    fn rest(&self) {
        let woken = self.woken.lock().unwrap();
        let (mut woken, _) = self.wake.wait_timeout_while(woken, DRIVES_EVERY, |woken| !*woken).unwrap();
        *woken = false;
    }
}

/// A drive letter as search sees it (see `seen`): its root, its label and what it lies on as it was last looked at,
/// whether it is searched or asked to be (see `searched`), and whether, asked and not opened yet, it has not answered
/// for `NOT_ANSWERING`.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub root: String,
    pub label: String,
    pub backing: crate::drives::Backing,
    pub asked: bool,
    pub stalled: bool,
}

/// Every drive letter looked at once, searched or not (nothing of a drive asked: see `drives`), by its root.
pub fn seen() -> Vec<Seen> {
    #[cfg(test)]
    if let Some(drives) = PRETENDED.lock().unwrap().as_ref() {
        return drives.iter().map(|(root, label, _)| Seen { root: root.clone(), label: label.clone(), backing: crate::drives::Backing::Disk, asked: true, stalled: false }).collect();
    }
    let seats: Vec<Arc<Seat>> = SEATS.lock().unwrap().values().cloned().collect();
    let mut seen: Vec<Seen> = seats
        .iter()
        // (Looked at, or being: its backing known, it may be held opening it, a server slow to answer.)
        .filter(|seat| seat.there.load(Ordering::Relaxed))
        .filter_map(|seat| {
            let backing = (*seat.backing.lock().unwrap())?;
            let label = seat.label.lock().unwrap().clone();
            let letter = seat.root.chars().next()?;
            let asked_at = *seat.asked_at.lock().unwrap();
            let asked = seat.searched.load(Ordering::Relaxed) || asked_at.is_some() || searched(letter, &label, backing);
            Some(Seen { root: seat.root.clone(), label, backing, asked, stalled: asked_at.is_some_and(|at| at.elapsed() >= NOT_ANSWERING) })
        })
        .collect();
    seen.sort_by(|a, b| a.root.cmp(&b.root));
    seen
}

/// The drive at `root`, one on no disk of this PC's (see `searched`), searched from now on as its user asked: kept in
/// the settings by its letter and label, its thread roused to open it.
pub fn read_drive_asked(root: &str) {
    let Some(seat) = SEATS.lock().unwrap().get(root).cloned() else { return };
    let Some(letter) = root.chars().next() else { return };
    let label = seat.label.lock().unwrap().clone();
    crate::app().change(|settings| {
        if !settings.search_added_drives.iter().any(|added| added.letter == letter && added.label == label) {
            settings.search_added_drives.push(crate::settings::AddedDrive { letter, label: label.clone() });
        }
    });
    *seat.asked_at.lock().unwrap() = Some(Instant::now());
    seat.rouse();
}

/// The drive at `root` searched no more, as its user asked: taken out of the settings, and let go of at once (its
/// thread, held by a drive slow to answer, lets go of it as it answers).
pub fn stop_reading(root: &str) {
    let Some(letter) = root.chars().next() else { return };
    let seat = SEATS.lock().unwrap().get(root).cloned();
    let label = seat.as_ref().map(|seat| seat.label.lock().unwrap().clone());
    crate::app().change(|settings| settings.search_added_drives.retain(|added| !(added.letter == letter && label.as_ref().is_none_or(|label| *label == added.label))));
    let gone: Vec<Arc<Volume>> = {
        let mut volumes = VOLUMES.lock().unwrap();
        if let Some(seat) = &seat {
            seat.stops.fetch_add(1, Ordering::SeqCst);
        }
        let gone = volumes.iter().filter(|volume| volume.drive.path == root).cloned().collect();
        volumes.retain(|volume| volume.drive.path != root);
        gone
    };
    for volume in &gone {
        volume.gone.store(true, Ordering::Relaxed);
    }
    // (Let go of, and closed, on a thread of its own: closing what is held of a drive that answers nothing may wait.)
    if !gone.is_empty() {
        let _ = std::thread::Builder::new().name(format!("glance: search lets {} go", &root[..1])).spawn(move || {
            for volume in gone {
                volume.drive.let_go();
            }
        });
    }
    if let Some(seat) = seat {
        *seat.asked_at.lock().unwrap() = None;
        seat.searched.store(false, Ordering::Relaxed);
        seat.rouse();
    }
}

/// The letters followed, by their roots.
static SEATS: LazyLock<Mutex<HashMap<String, Arc<Seat>>>> = LazyLock::new(Default::default);

/// A letter's thread: its drive searched as it comes, where it is (see `searched`: opened, and followed, see `follow`),
/// looked at again now and then (another put at the letter, let go of as Windows asked to take it out, or no longer
/// to be searched), and forgotten once the letter is gone.
fn sit(seat: &Seat) {
    crate::settle::background("search: a drive");
    let root = &seat.root;
    let letter = root.chars().next().unwrap_or('C');
    let mut followed: Option<Arc<Volume>> = None;
    loop {
        if let Some(volume) = followed.take() {
            // (One let go of as Windows asked to take it out is not opened again while it is there: the asking failed,
            // it is followed anew, and taken out, it is forgotten, to be followed anew as it comes back.)
            let staying = if volume.drive.left() {
                !volume.drive.stays() && !volume.drive.removed() && seat.there.load(Ordering::Relaxed)
            } else {
                // (Asked through the root it holds, not opened anew: what letting it go closes is all it holds. Its
                // label kept as it is now, for what shows the drive.)
                let label = seat.label.lock().unwrap().clone();
                seat.there.load(Ordering::Relaxed)
                    && seat.backing.lock().unwrap().is_some_and(|backing| searched(letter, &label, backing))
                    && match volume.drive.with_root(drive::volume) {
                        Some(Some((serial, label))) if serial == volume.drive.serial => {
                            *volume.drive.label.lock().unwrap() = label.clone();
                            *seat.label.lock().unwrap() = label.clone();
                            seat.backing.lock().unwrap().is_some_and(|backing| searched(letter, &label, backing))
                        }
                        _ => false,
                    }
            };
            if staying {
                followed = Some(volume);
            } else {
                volume.gone.store(true, Ordering::Relaxed);
                VOLUMES.lock().unwrap().retain(|other| !Arc::ptr_eq(other, &volume));
                // (What it held let go of: its watching, waiting on a change that may not come, ended.)
                volume.drive.let_go();
            }
        }
        {
            // (Its letter gone: the thread ends, under the hold `drives` looks under, so that the letter come back
            // has another.)
            let mut seats = SEATS.lock().unwrap();
            if !seat.there.load(Ordering::Relaxed) && followed.is_none() {
                seats.remove(root);
                return;
            }
        }
        if followed.is_none() {
            let backing = crate::drives::backing(letter);
            let label = label_of(root);
            *seat.backing.lock().unwrap() = Some(backing);
            *seat.label.lock().unwrap() = label.clone();
            // (Whether it is wanted asked under the hold its asking is set under, so that one asked meanwhile is not
            // taken as not. One on no disk asked to be read and not opened yet: since when, so that one slow to answer
            // is told as not answering.)
            let stops = seat.stops.load(Ordering::SeqCst);
            let wanted = {
                let mut asked_at = seat.asked_at.lock().unwrap();
                let wanted = searched(letter, &label, backing);
                *asked_at = if wanted && backing != crate::drives::Backing::Disk { Some(asked_at.unwrap_or_else(Instant::now)) } else { None };
                wanted
            };
            let open = if wanted { Drive::open(root).ok() } else { None };
            if let Some(mut drive) = open {
                drive.backing = backing;
                if !drive.hear_removal() {
                    crate::journal::note(format!("search: {root} followed, its removal not heard (it may not be taken out safely while Glance runs)"));
                }
                let index = Index::new(drive.root_id, drive.by_id());
                let volume = Arc::new(Volume::new(Arc::new(drive), index));
                // (Asked to be read no more as it was opened: not followed, and let go of here.)
                let followed_now = {
                    let mut volumes = VOLUMES.lock().unwrap();
                    let still = seat.stops.load(Ordering::SeqCst) == stops;
                    if still {
                        volumes.push(volume.clone());
                    }
                    still
                };
                if followed_now {
                    let following = volume.clone();
                    let _ = std::thread::Builder::new().name(format!("glance: search {}", &root[..1])).spawn(move || follow(&following));
                    followed = Some(volume);
                } else {
                    volume.drive.let_go();
                }
            }
        }
        // (Asked to be read and let go of meanwhile: not searched, whatever it found as it was slow to answer.)
        if followed.as_ref().is_some_and(|volume| volume.gone.load(Ordering::Relaxed)) {
            followed = None;
        }
        if followed.is_some() {
            *seat.asked_at.lock().unwrap() = None;
        }
        seat.searched.store(followed.is_some(), Ordering::Relaxed);
        seat.decided.store(true, Ordering::Relaxed);
        seat.rest();
    }
}

/// A drive's names found (or read as kept, a listing cut short gone on with), then kept current till it is gone, or
/// let go of.
fn follow(volume: &Arc<Volume>) {
    crate::settle::background("search: following a drive");
    let drive = &volume.drive;
    let pool = walk::pool();
    let journal = if drive.by_id() { journal::query(drive).ok() } else { None };
    let elevated = elevated();
    // (One listed with other rights than this Glance's: not taken where it may hold names they may not list, else
    // listed again whole behind it.)
    let kept = store::kept(drive.serial).and_then(|(index, kept)| match rights(kept.elevated, elevated) {
        Rights::Same => Some((index, kept, false)),
        Rights::Fewer => Some((index, kept, true)),
        Rights::More => None,
    });
    let mut keeping = Keeping::new();
    if let Some(journal) = journal {
        // (Where the journal is now, for an index not read on from where it was kept: what changes while its folders
        // are listed is read after.)
        let from_now = store::Kept { serial: drive.serial, journal: Some(store::Cursor { journal: journal.id, next: journal.next }), whole: false, elevated: Some(elevated) };
        let kept = kept.filter(|(index, ..)| index.by_id());
        let relisted = kept.as_ref().is_some_and(|&(_, _, relisted)| relisted);
        let kept = kept.map(|(index, kept, _)| (index, kept));
        let begun = match begun(kept.as_ref().map(|(_, kept)| kept), &journal) {
            Begun::ReadOn if relisted => Begun::Relisted,
            begun => begun,
        };
        let whole = match (begun, kept) {
            // (Its folders marked to be listed listed first: a first listing cut short goes on.)
            (Begun::ReadOn, Some((index, kept))) => {
                volume.put(index);
                *volume.kept.lock().unwrap() = Some(kept);
                volume.ready.store(kept.whole, Ordering::Relaxed);
                !kept.whole
            }
            // Searched at once as it was kept, every folder listed again behind it.
            (Begun::Relisted, Some((index, kept))) => {
                volume.put(index);
                *volume.kept.lock().unwrap() = Some(store::Kept { whole: kept.whole, ..from_now });
                volume.ready.store(kept.whole, Ordering::Relaxed);
                mark_all(volume);
                true
            }
            _ => {
                *volume.kept.lock().unwrap() = Some(from_now);
                true
            }
        };
        sweep(volume, pool, &mut keeping, whole);
        follow_journal(volume, pool, keeping);
    } else {
        let (tell, told) = mpsc::channel();
        let watched = volume.clone();
        let _ = std::thread::Builder::new().name(format!("glance: search watch {}", &drive.path[..1])).spawn(move || {
            crate::settle::background("search: watching a drive");
            watch::watch(&watched.drive, tell);
        });
        // What was kept found at once, and listed again (nothing kept says what changed while Glance was not
        // running); else all of it listed.
        let whole = match kept.filter(|(index, kept, _)| index.by_id() == drive.by_id() && kept.journal.is_none()) {
            Some((index, kept, _)) => {
                volume.put(index);
                volume.ready.store(kept.whole, Ordering::Relaxed);
                mark_all(volume);
                kept.whole
            }
            None => false,
        };
        *volume.kept.lock().unwrap() = Some(store::Kept { serial: drive.serial, journal: None, whole, elevated: Some(elevated) });
        sweep(volume, pool, &mut keeping, true);
        follow_watch(volume, &told, pool, keeping);
    }
}

/// Whether this Glance runs with an administrator's rights: what it lists, its index holds.
fn elevated() -> bool {
    static ELEVATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ELEVATED.get_or_init(crate::elevation::is_elevated)
}

/// The rights an index kept was listed with, against those of this Glance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rights {
    Same,
    /// Fewer, or perhaps fewer: it may lack names this Glance lists.
    Fewer,
    /// More, or perhaps more: it may hold names this Glance's user may not list.
    More,
}

/// The rights an index kept by a Glance elevated or not (`kept`: none where it did not say) was listed with, against
/// those of this one, `elevated` or not.
fn rights(kept: Option<bool>, elevated: bool) -> Rights {
    match kept {
        Some(kept) if kept == elevated => Rights::Same,
        _ if elevated => Rights::Fewer,
        _ => Rights::More,
    }
}

/// How a drive with a journal is begun on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Begun {
    /// Its kept index read on from where it was kept, its journal holding all that changed since.
    ReadOn,
    /// Its kept index searched at once and every folder listed again: the journal no longer holds all that changed
    /// since it was kept (Glance not running for long, or the journal made anew).
    Relisted,
    /// Listed whole: nothing of it kept.
    Listed,
}

/// How a drive is begun on, by what was kept of its index (one kept as the drive lists by id) and its journal now.
fn begun(kept: Option<&store::Kept>, journal: &journal::Journal) -> Begun {
    match kept {
        None => Begun::Listed,
        Some(kept) if kept.journal.is_some_and(|cursor| cursor.journal == journal.id && cursor.next >= journal.first && cursor.next <= journal.next) => Begun::ReadOn,
        Some(_) => Begun::Relisted,
    }
}

/// The live folders (followed: no links, each known by its id) marked to be listed, by their places, but those whose
/// listing `failed`.
fn marked(index: &Index, failed: &HashSet<u64>) -> Vec<u32> {
    (0..index.len())
        .filter(|&place| index.entry(place).alive() && index.entry(place).flags & (flag::FOLDER | flag::LINK | flag::STALE) == flag::FOLDER | flag::STALE)
        .filter(|&place| index.id(place).is_some_and(|id| !failed.contains(&id)))
        .collect()
}

/// Every live folder of the drive (followed: no links) marked to be listed: its changes lost, it is listed whole
/// again (see `sweep`).
fn mark_all(volume: &Volume) {
    volume.current.store(false, Ordering::Relaxed);
    let mut index = volume.index.write().unwrap();
    let folders: Vec<u32> = (0..index.len()).filter(|&place| index.entry(place).alive() && index.entry(place).flags & (flag::FOLDER | flag::LINK) == flag::FOLDER).collect();
    for place in folders {
        index.set_flag(place, flag::STALE, true);
    }
}

/// Every folder marked to be listed listed (`whole`: the drive's first listing, or its listing again whole, or else
/// those left marked as the index was kept), and what is found in them in turn, in rounds: each as long as all before
/// it together (`ROUND_LEAST` at least, `KEEP_EVERY` at most), so that keeping the index between them costs at most about
/// as much again as keeping it once at the end, and a listing cut short loses at most about half of what it had done.
/// The index is kept between rounds on a drive with a journal (see the module's note: a drive without one is listed
/// whole again as Glance starts, whatever was kept), then whole, and kept so where it was listed whole (else as it is
/// due). Folders whose listing failed are not tried again in it (they are after: see `Pacing`). How many folders it
/// listed.
///
/// The journal is read between rounds (see `mark_changed`), so that it need not hold all that changes while the drive
/// is listed: a listing slower than the journal fills (a full PC paging, its drive busy) lost its changes as it ended,
/// and was begun again whole, again and again. What changed in a folder listed already is marked to be listed again,
/// after this listing, not in it: a folder changing every second, listed again in each round, would never let it end.
fn sweep(volume: &Volume, pool: &Arc<walk::Pool>, keeping: &mut Keeping, whole: bool) -> usize {
    let mut failed: HashSet<u64> = HashSet::new();
    // (Folders listed in it that changed since: listed after it, see `Pacing::new`.)
    let mut changed: HashSet<u64> = HashSet::new();
    let (mut spent, mut listed) = (Duration::ZERO, 0);
    loop {
        let folders = marked(&volume.index.read().unwrap(), &(&failed | &changed));
        if folders.is_empty() {
            break;
        }
        let begun = Instant::now();
        let round = walk::round(&volume.index, &volume.drive, &folders, pool, Some(begun + spent.clamp(ROUND_LEAST, KEEP_EVERY)));
        volume.relisted(&folders);
        spent += begun.elapsed();
        listed += round.folders;
        failed.extend(round.failed);
        keeping.changed = true;
        if volume.away() {
            return listed;
        }
        let journaled = volume.kept.lock().unwrap().is_some_and(|kept| kept.journal.is_some());
        if journaled {
            match mark_changed(volume, &mut changed) {
                Some(true) => keeping.changed = true,
                Some(false) => {}
                // Changes missed even so: everything listed again, from where the journal is now.
                None => {
                    mark_all(volume);
                    changed.clear();
                    failed.clear();
                    continue;
                }
            }
            if !marked(&volume.index.read().unwrap(), &(&failed | &changed)).is_empty() {
                keeping.keep(volume, true);
            }
        }
    }
    if let Some(kept) = volume.kept.lock().unwrap().as_mut() {
        kept.whole = true;
    }
    volume.ready.store(true, Ordering::Relaxed);
    keeping.keep(volume, whole);
    listed
}

/// The drive's journal read on from where it was kept to its end, as it is listed whole (see `sweep`): each folder that
/// changed and was listed already marked to be listed again (and put in `changed`), the journal read on from its end.
/// Whether any was marked, or none where the changes asked for are no longer kept (the place to read on from is then
/// where the journal is now). A folder not yet listed is listed as it is (what changed in it is found then), one the
/// index does not know is in one not yet listed, or was made in one that changed.
fn mark_changed(volume: &Volume, changed: &mut HashSet<u64>) -> Option<bool> {
    let mut marked = false;
    loop {
        let Some(cursor) = volume.kept.lock().unwrap().and_then(|kept| kept.journal) else { return Some(marked) };
        match journal::read(&volume.drive, cursor.journal, cursor.next, JOURNAL_BATCH) {
            Ok(journal::Read::Changed { folders, next, more }) => {
                {
                    let mut index = volume.index.write().unwrap();
                    for id in folders {
                        let Some(place) = index.folder(id) else { continue };
                        if index.entry(place).flags & flag::STALE == 0 {
                            index.set_flag(place, flag::STALE, true);
                            changed.insert(id);
                            marked = true;
                        }
                    }
                }
                // (Only once what changed is marked in the index: kept now, it holds all before `next`.)
                if let Some(kept) = volume.kept.lock().unwrap().as_mut() {
                    kept.journal = Some(store::Cursor { next, ..cursor });
                }
                if !more {
                    return Some(marked);
                }
            }
            Ok(journal::Read::Lost) => {
                if let Ok(journal) = journal::query(&volume.drive) {
                    if let Some(kept) = volume.kept.lock().unwrap().as_mut() {
                        kept.journal = Some(store::Cursor { journal: journal.id, next: journal.next });
                    }
                    return None;
                }
                return Some(marked);
            }
            // (The drive going, or its journal stopped: read on after the listing.)
            Err(_) => return Some(marked),
        }
    }
}

/// What changed since an index was kept whole is kept beside it, a part at a time (each only what changed since the
/// last), till all of it is this share of the whole (or what it holds in memory `HELD_MOST`): the index kept whole
/// then, and what changed begun anew. Kept so, what is written over a while is what changed and the whole once for
/// each half of it that changed in all.
const CHANGES_SHARE: usize = 2;

/// Why `index` of the drive of `serial` is to be kept whole, where it is: never kept whole yet, or what changed since
/// is large (see `CHANGES_SHARE`), or holds much memory or many dead, or what of it was kept is no longer where it was
/// (its file could not be written to).
fn whole(index: &Index, serial: u32) -> Option<String> {
    let kept = store::changes_bytes(serial, index.base_sum());
    let changes = kept + index.changes_len();
    let mb = |bytes: usize| bytes as f64 / (1 << 20) as f64;
    if index.base_sum().is_none() {
        Some("never kept whole".into())
    } else if index.untidy() {
        Some("many dead".into())
    } else if index.held() > HELD_MOST {
        Some(format!("what changed holding {:.1} MB", mb(index.held())))
    } else if changes * CHANGES_SHARE > index.base_bytes() {
        Some(format!("what changed {:.1} MB of {:.1} MB", mb(changes), mb(index.base_bytes())))
    } else if index.parts_kept() && kept == 0 {
        Some("what changed before not where it was kept".into())
    } else {
        None
    }
}

/// When a drive's index was last kept, whether it changed since, and, where keeping it failed, when it is tried
/// again and how long that waited.
struct Keeping {
    at: Instant,
    changed: bool,
    retry: Option<(Instant, Duration)>,
}

impl Keeping {
    fn new() -> Keeping {
        Keeping { at: Instant::now(), changed: false, retry: None }
    }

    /// Whether it is to be kept `now`: Glance quitting (`asked`), whatever failed before, or else, not before it is
    /// tried again after failing, where that is asked for (`forced`), it is a while since, or what changed since
    /// holds much memory (`held`) or many dead.
    fn due(&self, now: Instant, forced: bool, asked: bool, held: usize, untidy: bool) -> bool {
        if asked {
            return true;
        }
        if self.retry.is_some_and(|(after, _)| now < after) {
            return false;
        }
        forced || now.duration_since(self.at) >= KEEP_EVERY || held > HELD_MOST || untidy
    }

    /// Keeping it failed `now`: tried again after `KEEP_RETRY`, twice as long each time it failed since it was last
    /// kept, `KEEP_EVERY` at most.
    fn failed(&mut self, now: Instant) {
        let wait = self.retry.map_or(KEEP_RETRY, |(_, wait)| (wait * 2).min(KEEP_EVERY));
        self.retry = Some((now + wait, wait));
    }

    fn kept(&mut self, now: Instant) {
        (self.at, self.changed, self.retry) = (now, false, None);
    }

    /// The index kept anew (it is between rounds of listing), where it changed and that is due (see `due`, `now`
    /// asked for).
    fn keep(&mut self, volume: &Volume, now: bool) {
        // (A drive let go of is not kept anew: what was listed as it went may be partly listed. What was kept before
        // stands, and what changed since is read from its journal as it comes back.)
        if volume.drive.left() {
            return;
        }
        let asked = volume.keep_asked.swap(false, Ordering::Relaxed);
        let due = {
            let index = volume.index.read().unwrap();
            self.due(Instant::now(), now, asked, index.held(), index.untidy())
        };
        if self.changed && due {
            if let Some(kept) = *volume.kept.lock().unwrap() {
                // (Written while it is searched, as nothing else changes it: in its place once read back. What changed
                // alone, where that is little beside the whole: it stays as it is.)
                let written = {
                    let index = volume.index.read().unwrap();
                    match whole(&index, volume.drive.serial) {
                        Some(why) => {
                            // (Rare: said each time.)
                            crate::journal::note(format!("search: {} kept whole ({why})", volume.drive.path));
                            store::keep(&index, kept).map(Some)
                        }
                        None => store::keep_changes(&index, kept).map(|()| None),
                    }
                };
                match written {
                    Ok(index) => {
                        match index {
                            Some(index) => {
                                volume.put(index);
                                store::let_go(volume.drive.serial);
                            }
                            None => volume.index.write().unwrap().changes_kept(),
                        }
                        self.kept(Instant::now());
                    }
                    Err(error) => {
                        crate::journal::note(format!("search: {} not kept: {error}", volume.drive.path));
                        self.failed(Instant::now());
                    }
                }
            }
        }
        if asked {
            volume.kept_times.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// A drive kept current as its journal says which folders changed.
fn follow_journal(volume: &Volume, pool: &Arc<walk::Pool>, mut keeping: Keeping) {
    let drive = &volume.drive;
    let mut pacing = Pacing::new(volume);
    while !volume.away() {
        std::thread::sleep(JOURNAL_EVERY);
        let Some(cursor) = volume.kept.lock().unwrap().and_then(|kept| kept.journal) else { return };
        match journal::read(drive, cursor.journal, cursor.next, JOURNAL_BATCH) {
            Ok(journal::Read::Changed { folders, next, more }) => {
                if pacing.list(volume, folders, pool) {
                    keeping.changed = true;
                }
                // (Read to its end: all that changed while Glance was not running is found.)
                if !more {
                    volume.caught_up();
                }
                // (Only once what changed is in the index, or marked in it to be listed again: kept now, it holds all
                // before `next`.)
                if let Some(kept) = volume.kept.lock().unwrap().as_mut() {
                    kept.journal = Some(store::Cursor { next, ..cursor });
                }
            }
            Ok(journal::Read::Lost) => {
                // Changes missed: everything listed again, from where the journal is now.
                if let Ok(journal) = journal::query(drive) {
                    if let Some(kept) = volume.kept.lock().unwrap().as_mut() {
                        kept.journal = Some(store::Cursor { journal: journal.id, next: journal.next });
                    }
                    mark_all(volume);
                    sweep(volume, pool, &mut keeping, true);
                    pacing = Pacing::new(volume);
                }
            }
            // (The drive going, or its journal stopped: looked at again next time.)
            Err(_) => {}
        }
        keeping.keep(volume, false);
    }
}

/// What was seen, with all told since that waits: the names changed in all their folders, or, where more changed
/// than Windows kept in any, the drive to be listed whole again (once, for all of them: what was told before it is
/// found as it is listed).
fn coalesce(seen: watch::Seen, told: &mpsc::Receiver<watch::Seen>) -> watch::Seen {
    let mut seen = seen;
    while let Ok(more) = told.try_recv() {
        seen = match (seen, more) {
            (watch::Seen::Folders(mut paths), watch::Seen::Folders(more)) => {
                paths.extend(more);
                watch::Seen::Folders(paths)
            }
            _ => watch::Seen::Lost,
        };
    }
    if let watch::Seen::Folders(paths) = &mut seen {
        paths.sort();
        paths.dedup();
    }
    seen
}

/// A drive with no journal kept current as Windows tells of names changed in its folders.
/// One whose changes are not all told (its watching failed, or it lies on no disk) listed whole again now and then.
fn follow_watch(volume: &Volume, told: &mpsc::Receiver<watch::Seen>, pool: &Arc<walk::Pool>, mut keeping: Keeping) {
    // (Listed whole since it was watched.)
    volume.caught_up();
    let mut pacing = Pacing::new(volume);
    let mut watched = true;
    let mut relist_at = (volume.drive.backing != crate::drives::Backing::Disk).then(|| Instant::now() + RELIST_EVERY);
    while !volume.away() {
        let seen = if watched {
            told.recv_timeout(JOURNAL_EVERY).map(|seen| coalesce(seen, told))
        } else {
            std::thread::sleep(JOURNAL_EVERY);
            Err(mpsc::RecvTimeoutError::Timeout)
        };
        let changed = match seen {
            Ok(watch::Seen::Folders(paths)) => {
                let folders: Vec<u64> = {
                    let index = volume.index.read().unwrap();
                    paths.iter().filter_map(|path| index.id(index.folder_at(path))).collect()
                };
                pacing.list(volume, folders, pool)
            }
            // (Kept as it is listed.)
            Ok(watch::Seen::Lost) => {
                mark_all(volume);
                sweep(volume, pool, &mut keeping, true);
                volume.caught_up();
                pacing = Pacing::new(volume);
                false
            }
            Err(mpsc::RecvTimeoutError::Timeout) => pacing.list(volume, Vec::new(), pool),
            // (Its watching ended: the drive let go of, or Windows does not tell its changes, as of a drive whose file
            // system tells none.)
            Err(mpsc::RecvTimeoutError::Disconnected) if volume.away() => return,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                crate::journal::note(format!("search: {} not watched (its changes not told): listed whole again every {} minutes", volume.drive.path, RELIST_EVERY.as_secs() / 60));
                watched = false;
                relist_at.get_or_insert_with(|| Instant::now() + RELIST_EVERY);
                false
            }
        };
        if changed {
            keeping.changed = true;
        }
        if relist_at.is_some_and(|at| Instant::now() >= at) {
            mark_all(volume);
            sweep(volume, pool, &mut keeping, true);
            volume.caught_up();
            pacing = Pacing::new(volume);
            relist_at = Some(Instant::now() + RELIST_EVERY);
        }
        keeping.keep(volume, false);
    }
}

/// How often a drive whose changes are not all told is listed whole again (see `follow_watch`): one on a server,
/// which listing whole asks much of.
const RELIST_EVERY: Duration = Duration::from_secs(60 * 60);

/// How many names a second a large folder that keeps changing is listed again at, at most: one of 110,000 names
/// here (the user's temporary files, written to every second) took a tenth of a core listed every second.
const NAMES_A_SECOND: u64 = 10_000;
/// The longest a folder that changed waits to be listed again.
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// Folders that changed, each listed again as soon as it may be: a large one only a while after it was last listed
/// (the longer, the more names it holds), what changes in it meanwhile listed with it then.
#[derive(Default)]
struct Pacing {
    /// The large folders listed lately, by their ids, and when each may be listed again.
    not_before: HashMap<u64, Instant>,
    /// Those waiting (put off, or their listing failed), by their ids.
    waiting: HashSet<u64>,
}

impl Pacing {
    /// Begun with the folders that were waiting as the index was kept (marked in it).
    fn new(volume: &Volume) -> Self {
        let index = volume.index.read().unwrap();
        let waiting = (0..index.len()).filter(|&place| index.entry(place).alive() && index.entry(place).flags & flag::STALE != 0).filter_map(|place| index.id(place)).collect();
        Pacing { not_before: HashMap::new(), waiting }
    }

    /// How long a folder of `names` names waits to be listed again.
    fn wait(names: usize) -> Duration {
        Duration::from_millis(names as u64 * 1000 / NAMES_A_SECOND).min(LONGEST_WAIT)
    }

    /// The folders that `changed` (by their ids) put with those waiting: those that may be listed `now`, and those
    /// left waiting.
    fn take(&mut self, changed: Vec<u64>, now: Instant) -> (Vec<u64>, Vec<u64>) {
        self.not_before.retain(|_, at| *at > now);
        self.waiting.extend(changed);
        let (later, due): (Vec<u64>, Vec<u64>) = self.waiting.drain().partition(|id| self.not_before.contains_key(id));
        self.waiting.extend(&later);
        (due, later)
    }

    /// What a round of listing begun `now` found: the large folders it listed wait, those that failed are tried again.
    fn listed(&mut self, now: Instant, listed: walk::Listed) {
        for (id, names) in listed.large {
            self.not_before.insert(id, now + Pacing::wait(names));
        }
        self.waiting.extend(listed.failed);
    }

    /// The folders that `changed` (by their ids) and those waiting listed, those that may be now: the rest left
    /// waiting, marked in the index (kept so, they are listed as Glance starts again). Whether the index changed.
    fn list(&mut self, volume: &Volume, changed: Vec<u64>, pool: &Arc<walk::Pool>) -> bool {
        let now = Instant::now();
        let (due, later) = self.take(changed, now);
        let mut marked = false;
        {
            let mut index = volume.index.write().unwrap();
            let places: Vec<u32> = later.iter().filter_map(|&id| index.folder(id)).collect();
            for place in places {
                if index.entry(place).flags & flag::STALE == 0 {
                    index.set_flag(place, flag::STALE, true);
                    marked = true;
                }
            }
        }
        if due.is_empty() {
            return marked;
        }
        let places: Vec<u32> = {
            let index = volume.index.read().unwrap();
            due.iter().filter_map(|&id| index.folder(id)).collect()
        };
        let listed = walk::round(&volume.index, &volume.drive, &places, pool, None);
        volume.relisted(&places);
        self.listed(now, listed);
        true
    }
}

/// Every index that changed kept on disk (as Glance quits): asked of each drive's own thread, and waited for a
/// while (one in a round of listing keeps it after it; one not kept in time has its journal read again from where it
/// was last kept).
pub fn keep_all() {
    let volumes: Vec<(Arc<Volume>, u64)> = VOLUMES.lock().unwrap().iter().filter(|volume| volume.ready.load(Ordering::Relaxed)).map(|volume| (volume.clone(), volume.kept_times.load(Ordering::Relaxed))).collect();
    for (volume, _) in &volumes {
        volume.keep_asked.store(true, Ordering::Relaxed);
    }
    let until = Instant::now() + QUIT_WAIT;
    while Instant::now() < until && volumes.iter().any(|(volume, times)| volume.kept_times.load(Ordering::Relaxed) == *times && !volume.away()) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How each drive's search stands: its names counted as it is now, or, while its index is being changed (its thread
/// in the background, maybe waiting for the processors: the window asking is not held for it), as last counted.
pub fn standing() -> Vec<Standing> {
    #[cfg(test)]
    if let Some(drives) = PRETENDED.lock().unwrap().as_ref() {
        return drives
            .iter()
            .map(|(root, label, index)| Standing { root: root.clone(), label: label.clone(), backing: crate::drives::Backing::Disk, ready: true, names: index.names(), found: index.names() as u64, stalled: false, current: true })
            .collect();
    }
    let volumes = VOLUMES.lock().unwrap().clone();
    volumes
        .iter()
        .map(|volume| {
            let names = match volume.index.try_read() {
                Ok(index) => {
                    let names = index.names();
                    volume.names.store(names, Ordering::Relaxed);
                    names
                }
                Err(_) => volume.names.load(Ordering::Relaxed),
            };
            let ready = volume.ready.load(Ordering::Relaxed);
            let (found, since) = volume.drive.progress.told();
            Standing { root: volume.drive.path.clone(), label: volume.drive.label.lock().unwrap().clone(), backing: volume.drive.backing, ready, names, found, stalled: !ready && since >= NOT_ANSWERING, current: volume.current.load(Ordering::Relaxed) }
        })
        .collect()
}

/// The files on every drive, as far as each is listed, named `name`, or `name` and one of `extensions` (see
/// `Index::files_named`): their paths.
pub fn files_named(name: &str, extensions: &[&str]) -> Vec<PathBuf> {
    let volumes = VOLUMES.lock().unwrap().clone();
    let mut found = Vec::new();
    for volume in &volumes {
        let index = volume.index.read().unwrap();
        let threads = (index.len() as usize).div_ceil(1 << 20).clamp(1, 4);
        found.extend(index.files_named(name, extensions, threads).into_iter().filter_map(|place| index.path(place, &volume.drive.path)));
    }
    found
}

/// The names meeting `query` on every drive: how many there are, how many are folders', and the best `most` folders
/// and the best `most` files, best first.
pub fn find(query: &Query, most: usize) -> Found {
    find_while(query, most, || true).unwrap_or_default()
}

/// As `find`, `going` asked before each drive is searched: none once it says to stop.
pub fn find_while(query: &Query, most: usize, going: impl Fn() -> bool) -> Option<Found> {
    if query.is_empty() {
        return Some(Found::default());
    }
    let volumes = VOLUMES.lock().unwrap().clone();
    let mut found = Found::default();
    for volume in volumes.iter().filter(|volume| query.searches(volume.drive.backing)) {
        if !going() {
            return None;
        }
        let index = volume.index.read().unwrap();
        let (total, folders, hits) = query.find(&index, &volume.drive.path, most);
        found.total += total;
        found.folders += folders;
        found.hits.extend(hits);
    }
    // (Asked once more after the last drive's names are gone through, as it may take a while.)
    if !going() {
        return None;
    }
    // In another order: the first `most` of all, folders and files together.
    if query.order().other() {
        query::in_order(&mut found.hits, query.order());
        found.hits.truncate(most);
        return Some(found);
    }
    query::sort(&mut found.hits);
    let (mut folders, mut files) = (0, 0);
    found.hits.retain(|hit| {
        let shown = if hit.folder { &mut folders } else { &mut files };
        *shown += 1;
        *shown <= most
    });
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use index::ROOT;
    use journal::Journal;
    use std::path::PathBuf;
    use walk::tests::{indexed, on_disk, tree};

    /// What search's first listing of this PC's drives costs (by hand, as on a PC Glance never ran on: this test's own
    /// folder holds no index): every two seconds, how far each drive is, and this process's processor time and bytes
    /// read since it began, till every drive is listed whole.
    #[test]
    #[ignore = "lists every drive of this PC"]
    fn times_a_first_listing_of_this_pcs_drives() {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters, GetProcessTimes, IO_COUNTERS};
        let spent = || {
            let (mut made, mut ended, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            let mut io = IO_COUNTERS::default();
            unsafe {
                GetProcessTimes(GetCurrentProcess(), &mut made, &mut ended, &mut kernel, &mut user).unwrap();
                GetProcessIoCounters(GetCurrentProcess(), &mut io).unwrap();
            }
            let time = |t: FILETIME| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 1e7;
            (time(kernel) + time(user), io.ReadTransferCount, io.OtherTransferCount, io.ReadOperationCount + io.OtherOperationCount, time(kernel))
        };
        let begun = Instant::now();
        let first = spent();
        asked();
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let (cpu, read, other, ops, kernel) = spent();
            let drives: Vec<String> = standing().iter().map(|drive| format!("{} {:?} {} {} names", drive.root, drive.backing, if drive.ready { "whole" } else { "listing" }, drive.found)).collect();
            println!(
                "{:6.1} s  cpu {:7.1} s (kernel {:7.1})  read {:7.1} MB  other {:7.1} MB  ops {:9}  {}",
                begun.elapsed().as_secs_f64(),
                cpu - first.0,
                kernel - first.4,
                (read - first.1) as f64 / 1e6,
                (other - first.2) as f64 / 1e6,
                ops - first.3,
                drives.join(" | ")
            );
            if listed().0 {
                break;
            }
        }
    }

    /// How long files are found by name in a drive's index as it was kept on a PC (by hand: a copy of its kept file in
    /// the folder `GLANCE_TEST_INDEX` names, its drive's serial in hex in `GLANCE_TEST_SERIAL`): each of a few names,
    /// as the lyrics of what plays ask, a few times over.
    #[test]
    #[ignore = "reads the index GLANCE_TEST_INDEX names"]
    fn times_finding_files_by_name_in_a_kept_index() {
        let folder = PathBuf::from(std::env::var("GLANCE_TEST_INDEX").expect("GLANCE_TEST_INDEX"));
        let serial = u32::from_str_radix(&std::env::var("GLANCE_TEST_SERIAL").expect("GLANCE_TEST_SERIAL"), 16).expect("a serial in hex");
        let (index, _) = store::kept_in(&folder, serial).expect("an index kept there");
        let threads = (index.len() as usize).div_ceil(1 << 20).clamp(1, 4);
        println!("{} names, {threads} threads", index.names());
        for name in ["05. S.H.E - 河滨公园.flac", "hello", "a", "readme.md"] {
            for _ in 0..3 {
                let at = Instant::now();
                let found = index.files_named(name, &["mp3", "flac"], threads);
                println!("{name}: {} in {:?}", found.len(), at.elapsed());
            }
        }
    }

    /// A drive on a disk is searched, one on none as asked, and none while the file index is off, asked or not: each
    /// drive's thread lets go of its drive as it is turned off, and opens it again as it is turned on.
    #[test]
    fn no_drive_is_searched_while_the_file_index_is_off() {
        use crate::drives::Backing;
        let added = [crate::settings::AddedDrive { letter: 'Z', label: "share".into() }];
        assert!(wanted(&added, 'C', "", Backing::Disk));
        assert!(wanted(&added, 'Z', "share", Backing::Network));
        assert!(!wanted(&added, 'Y', "other", Backing::Network));
        let seat = Arc::new(Seat::new("Q:\\"));
        let seats = Mutex::new(HashMap::from([(seat.root.clone(), seat.clone())]));
        let on = AtomicBool::new(true);
        for (to, woken) in [(true, false), (false, true), (false, false), (true, true)] {
            *seat.woken.lock().unwrap() = false;
            turn(&on, to, &seats);
            assert_eq!(on.load(Ordering::Relaxed), to);
            assert_eq!(*seat.woken.lock().unwrap(), woken, "turned {to}: its drive's thread woken only as that changes it");
        }
    }

    /// An index listed with an administrator's rights is never searched by a Glance without them: it holds names its user
    /// may not list. One kept before the rights it was listed with were kept with it may be such: not searched either.
    /// One listed with fewer rights than this Glance's is searched, and listed again whole behind it.
    #[test]
    fn an_index_listed_with_other_rights_is_not_searched_as_it_was() {
        assert_eq!(rights(Some(false), false), Rights::Same);
        assert_eq!(rights(Some(true), true), Rights::Same);
        assert_eq!(rights(Some(true), false), Rights::More);
        assert_eq!(rights(None, false), Rights::More);
        assert_eq!(rights(Some(false), true), Rights::Fewer);
        assert_eq!(rights(None, true), Rights::Fewer);
    }

    /// An index kept is read on from where it was kept while the journal still holds all since. Kept before what the
    /// journal holds now (Glance not running while it went on), or with another journal, it is searched as it was kept
    /// and listed again behind it, not listed whole from nothing: two drives here were listed from nothing as search
    /// was called up after Glance had run hours without it.
    #[test]
    fn a_kept_index_the_journal_has_gone_past_is_searched_as_it_was_and_listed_again() {
        let journal = Journal { id: 7, first: 1000, next: 5000 };
        let kept = |id: u64, next: i64| store::Kept { serial: 1, journal: Some(store::Cursor { journal: id, next }), whole: true, elevated: Some(false) };
        assert_eq!(begun(Some(&kept(7, 1000)), &journal), Begun::ReadOn);
        assert_eq!(begun(Some(&kept(7, 5000)), &journal), Begun::ReadOn);
        assert_eq!(begun(Some(&kept(7, 999)), &journal), Begun::Relisted);
        assert_eq!(begun(Some(&kept(8, 3000)), &journal), Begun::Relisted);
        assert_eq!(begun(Some(&store::Kept { serial: 1, journal: None, whole: true, elevated: Some(false) }), &journal), Begun::Relisted);
        assert_eq!(begun(None, &journal), Begun::Listed);
    }

    /// A large folder that keeps changing (the user's temporary files: 110,000 names, written to every second) is
    /// listed again only a while after it was last listed, the longer the larger, and then with all that changed in it
    /// meanwhile. A small one is listed as it changes, and one whose listing failed is tried again.
    #[test]
    fn a_large_folder_that_keeps_changing_waits_to_be_listed_again() {
        let mut pacing = Pacing::default();
        let start = Instant::now();
        let second = |n: u64| start + Duration::from_secs(n);
        assert_eq!(pacing.take(vec![1, 2], start).0.len(), 2);
        pacing.listed(start, walk::Listed { large: vec![(1, 110_000)], failed: vec![3], ..walk::Listed::default() });
        assert_eq!(Pacing::wait(110_000), Duration::from_secs(11));
        assert_eq!(Pacing::wait(5_000_000), LONGEST_WAIT);

        let (mut due, later) = pacing.take(vec![1, 2], second(1));
        due.sort_unstable();
        assert_eq!((due, later), (vec![2, 3], vec![1]), "the large one waits, the small one and the failed one are listed");
        pacing.listed(second(1), walk::Listed::default());
        assert_eq!(pacing.take(vec![], second(5)), (vec![], vec![1]), "still waiting, though nothing else changed");
        pacing.listed(second(5), walk::Listed::default());
        assert_eq!(pacing.take(vec![], second(12)), (vec![1], vec![]), "listed once its wait is over");
    }

    /// A drive's first listing cut short (the PC turned off after its first round) goes on as Glance starts again: the
    /// index kept between its rounds is read on, its journal holding all since, searched at once for what was listed.
    /// The folders not yet listed are listed, those listed are not again, and it is whole as if listed at one go.
    #[test]
    fn a_first_listing_cut_short_goes_on_from_where_it_was_kept() {
        let root = tree("resume", 3, 2, 3);
        let kept_in = std::env::temp_dir().join(format!("glance-resume-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&kept_in);
        let mut drive = Drive::open(&format!("{}\\", root.display())).unwrap();
        // (A serial of its own: kept apart from any other test's.)
        drive.serial = 0x5E5E_0000 | (std::process::id() & 0xFFFF);
        let drive = Arc::new(drive);
        let pool = Arc::new(walk::Pool::new(2, 1 << 20));
        let cursor = store::Cursor { journal: 7, next: 1000 };

        // Begun: one round, cut short at once (its time over as it began), kept with where the journal was before it.
        let index = RwLock::new(Index::new(drive.root_id, true));
        let first = walk::round(&index, &drive, &[ROOT], &pool, Some(Instant::now()));
        assert_eq!(first.folders, 1, "the root alone listed");
        let kept = store::Kept { serial: drive.serial, journal: Some(cursor), whole: false, elevated: Some(false) };
        drop(store::keep_in(&kept_in, &index.read().unwrap(), kept).unwrap());
        drop(index);

        // Started again.
        let (index, kept) = store::kept_in(&kept_in, drive.serial).unwrap();
        assert_eq!((kept.journal, kept.whole), (Some(cursor), false));
        assert_eq!(begun(Some(&kept), &Journal { id: 7, first: 0, next: 2000 }), Begun::ReadOn);
        assert_eq!(indexed(&index), ["file 0.txt", "file 1.txt", "folder 0", "folder 1", "folder 2"], "what was listed searched at once");
        let volume = Volume::new(drive, index);
        // (Kept with no journal: not read here, nor kept between rounds.)
        *volume.kept.lock().unwrap() = Some(store::Kept { journal: None, ..kept });
        let listed = sweep(&volume, &pool, &mut Keeping::new(), true);
        assert_eq!(listed, 3 + 9 + 27, "the folders not yet listed, and none listed before");
        assert_eq!(indexed(&volume.index.read().unwrap()), on_disk(&root));
        assert!(volume.ready.load(Ordering::Relaxed) && volume.kept.lock().unwrap().is_some_and(|kept| kept.whole));
        assert!(marked(&volume.index.read().unwrap(), &HashSet::new()).is_empty());

        drop(volume);
        let _ = std::fs::remove_dir_all(&kept_in);
        let _ = std::fs::remove_dir_all(crate::settings::local_dir().join("Search"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A drive whose changes were lost (more changed than Windows kept) is listed again whole once for all the losses
    /// told meanwhile, and the names changed told with them are found as it is listed: each told was a listing whole.
    #[test]
    fn losses_told_together_are_one_listing_again() {
        let (tell, told) = mpsc::channel();
        for seen in [watch::Seen::Lost, watch::Seen::Folders(vec![PathBuf::from("a")]), watch::Seen::Lost] {
            tell.send(seen).unwrap();
        }
        let first = told.recv().unwrap();
        assert!(matches!(coalesce(first, &told), watch::Seen::Lost));
        assert!(told.try_recv().is_err(), "none left to list it again");

        for seen in [watch::Seen::Folders(vec![PathBuf::from("b"), PathBuf::from("a")]), watch::Seen::Folders(vec![PathBuf::from("a")])] {
            tell.send(seen).unwrap();
        }
        let first = told.recv().unwrap();
        assert!(matches!(coalesce(first, &told), watch::Seen::Folders(paths) if paths == [PathBuf::from("a"), PathBuf::from("b")]));
    }

    /// An index not kept (the disk full) is tried again a minute after, then twice as long each time, up to the
    /// longest it waits between keepings: not each second, as what changed since held much memory still. As Glance
    /// quits it is tried whatever failed before. Once kept, as before.
    #[test]
    fn an_index_not_kept_is_tried_again_later_and_later() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut keeping = Keeping { at: start, changed: true, retry: None };
        let much = HELD_MOST + 1;
        assert!(keeping.due(at(0), false, false, much, false));
        keeping.failed(at(0));
        assert!(!keeping.due(at(1), false, false, much, false), "not at the next turn");
        assert!(!keeping.due(at(1), true, false, much, false), "nor as a round of listing ends");
        assert!(keeping.due(at(1), false, true, much, false), "as Glance quits");
        assert!(keeping.due(at(60), false, false, much, false));
        keeping.failed(at(60));
        assert!(!keeping.due(at(179), false, false, much, false));
        assert!(keeping.due(at(180), false, false, much, false));
        for _ in 0..10 {
            keeping.failed(at(180));
        }
        assert_eq!(keeping.retry.map(|(_, wait)| wait), Some(KEEP_EVERY));
        keeping.kept(at(200));
        assert!(keeping.due(at(201), false, false, much, false), "kept, as before");
    }

    /// What changes on a drive as it is listed whole is read from its journal between rounds (see `mark_changed`), not
    /// left for the journal to hold till the listing ends: a folder listed already that changed is marked to be listed
    /// again (after the listing), the journal read on to its end; read again with nothing changed, nothing is marked.
    #[test]
    fn what_changes_as_a_drive_is_listed_is_read_from_its_journal_between_rounds() {
        let root = tree("journal", 2, 2, 3);
        let drive = Arc::new(Drive::open(&format!("{}\\", root.display())).unwrap());
        let now = journal::query(&drive).expect("the drive of the temporary folders has a journal");
        let pool = Arc::new(walk::Pool::new(2, 1 << 20));
        let volume = Volume::new(drive.clone(), Index::new(0, true));
        volume.put(Index::new(volume.drive.root_id, true));
        sweep(&volume, &pool, &mut Keeping::new(), false);
        *volume.kept.lock().unwrap() = Some(store::Kept { serial: drive.serial, journal: Some(store::Cursor { journal: now.id, next: now.next }), whole: false, elevated: Some(false) });
        let deep = volume.index.read().unwrap().place_of(Path::new("folder 1/folder 0")).unwrap();
        let id = volume.index.read().unwrap().id(deep).unwrap();
        assert_eq!(volume.index.read().unwrap().entry(deep).flags & flag::STALE, 0);
        std::fs::write(root.join("folder 1").join("folder 0").join("new.txt"), [0u8; 10]).unwrap();
        let mut changed = HashSet::new();
        assert_eq!(mark_changed(&volume, &mut changed), Some(true));
        assert!(changed.contains(&id), "the folder written in marked");
        assert_ne!(volume.index.read().unwrap().entry(deep).flags & flag::STALE, 0);
        let read_to = volume.kept.lock().unwrap().unwrap().journal.unwrap().next;
        assert!(read_to > now.next, "read on");
        // (Left out of the listing it is in, so that it ends: listed after it.)
        assert!(!marked(&volume.index.read().unwrap(), &changed).contains(&deep));
        assert!(Pacing::new(&volume).waiting.contains(&id));
        let mut again = HashSet::new();
        assert_eq!(mark_changed(&volume, &mut again), Some(false));
        assert!(again.is_empty());
        drop(volume);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A drive's index read whole is told to be so till anything on it is listed again as changed (read again, told so,
    /// its places kept), or its index is put anew (read again, told so, its places others): read again, it is so again.
    #[test]
    fn a_drive_read_whole_is_so_till_anything_on_it_changes_or_its_index_is_put_anew() {
        let root = tree("read", 2, 2, 3);
        let drive = Arc::new(Drive::open(&format!("{}\\", root.display())).unwrap());
        let pool = Arc::new(walk::Pool::new(2, 1 << 20));
        let volume = Volume::new(drive, Index::new(0, true));
        volume.put(Index::new(volume.drive.root_id, true));
        assert!(matches!(read_volume(&volume, None, |_, _| ()), Reading::Listing));
        sweep(&volume, &pool, &mut Keeping::new(), false);
        let read = |volume: &Volume, since: Option<(u64, &Watch)>| match read_volume(volume, since, |index, changed| (index.within(index::ROOT, 0).files, changed)) {
            Reading::Read { read, replaced, watch } => (read, replaced, watch),
            _ => panic!("not read"),
        };
        let ((files, changed), replaced, watch) = read(&volume, None);
        assert!(files > 0 && changed == Since::Anew);
        assert!(!volume.read_since(replaced, &watch));
        let ((_, changed), replaced, watch) = read(&volume, Some((replaced, &watch)));
        assert_eq!(changed, Since::Same, "told as unchanged, read again unchanged");
        // Anything changed deep in it: read again, it is so till the next.
        let deep = volume.index.read().unwrap().place_of(Path::new("folder 1/folder 0")).unwrap();
        std::fs::write(root.join("folder 1").join("folder 0").join("new.txt"), [0u8; 10]).unwrap();
        walk::round(&volume.index, &volume.drive, &[deep], &pool, None);
        volume.relisted(&[deep]);
        assert!(volume.read_since(replaced, &watch));
        let ((again, changed), replaced, watch) = read(&volume, Some((replaced, &watch)));
        assert_eq!(again, files + 1);
        assert_eq!(changed, Since::Changed, "changed, its entries in their places");
        assert!(!volume.read_since(replaced, &watch));
        // Its index put anew (its places others).
        let anew = std::mem::replace(&mut *volume.index.write().unwrap(), Index::new(0, true));
        volume.put(anew);
        assert!(volume.read_since(replaced, &watch));
        let ((_, changed), _, _) = read(&volume, Some((replaced, &watch)));
        assert_eq!(changed, Since::Anew, "put anew: its places others");
    }

    /// A folder's size is told by its path, and told to have changed as anything in it is listed again: a file come in a
    /// folder in it, not one come elsewhere. Told again, it has not.
    #[test]
    fn a_folder_s_size_is_told_till_it_changes() {
        let root = tree("held", 2, 2, 3);
        let drive = Arc::new(Drive::open(&format!("{}\\", root.display())).unwrap());
        let pool = Arc::new(walk::Pool::new(2, 1 << 20));
        let volume = Volume::new(drive, Index::new(0, true));
        volume.put(Index::new(volume.drive.root_id, true));
        sweep(&volume, &pool, &mut Keeping::new(), false);
        let folder = Path::new("folder 0");
        let held = |volume: &Volume| match held_on(volume, folder, 3) {
            Holds::Told { bytes, files, watch, .. } => (bytes, files, watch),
            holds => panic!("{holds:?}"),
        };
        // (What changed while Glance was not running not found yet: nothing tells what changes after it was told.)
        assert_eq!(held(&volume).2, None);
        volume.current.store(true, Ordering::Relaxed);
        let watch = std::cell::RefCell::new(None);
        let told = |volume: &Volume| {
            let (bytes, files, told) = held(volume);
            *watch.borrow_mut() = told;
            (bytes, files)
        };
        let files = std::fs::read_dir(root.join(folder)).unwrap().flatten().filter(|entry| entry.path().is_file()).count();
        assert!(files > 0);
        let (bytes, counted) = told(&volume);
        let changed = |volume: &Volume| volume.changed(watch.borrow().as_ref().unwrap());
        assert!(!changed(&volume));
        let by_another_path = watch.borrow().clone().unwrap();
        let list = |place: u32| {
            walk::round(&volume.index, &volume.drive, &[place], &pool, None);
            volume.relisted(&[place]);
        };
        // Elsewhere: not changed.
        let elsewhere = volume.index.read().unwrap().place_of(Path::new("folder 1")).unwrap();
        std::fs::write(root.join("folder 1").join("new.txt"), [0u8; 100]).unwrap();
        list(elsewhere);
        assert!(!changed(&volume));
        // In a folder in it: changed, and counted again, as it is now.
        let within = volume.index.read().unwrap().place_of(Path::new("folder 0/folder 1")).unwrap();
        std::fs::write(root.join("folder 0").join("folder 1").join("new.txt"), [0u8; 100]).unwrap();
        list(within);
        assert!(changed(&volume));
        assert_eq!(told(&volume), (bytes + 100, counted + 1));
        assert!(!changed(&volume));
        // (Told by one path that leads to it, and not again by another yet: changed for that one.)
        assert!(volume.changed(&by_another_path));
        // On the way to it (it may be gone): changed.
        list(ROOT);
        assert!(changed(&volume));
        assert_eq!(held_on(&volume, Path::new("folder 9"), 3), Holds::Nowhere);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Where a path is on its drive: by its letter, through `\\\\?\\` too, and nowhere else.
    #[test]
    fn a_path_is_found_on_its_drive() {
        let at = |path: &str| rooted(Path::new(path));
        assert_eq!(at(r"d:\A\b"), Some((r"D:\".into(), PathBuf::from(r"A\b"))));
        assert_eq!(at(r"\\?\D:\A"), Some((r"D:\".into(), PathBuf::from("A"))));
        assert_eq!(at(r"D:\"), Some((r"D:\".into(), PathBuf::new())));
        assert_eq!(at(r"\\server\share\a"), None);
        assert_eq!(at(r"A\b"), None);
    }

    /// How long the disk organizer takes to show a drive's root as it was kept (its folder `GLANCE_INDEX`, its serial
    /// `GLANCE_SERIAL` in hex, its root `GLANCE_ROOT`): the drive surveyed, then the root's map and lists taken from
    /// that. Said, not judged: a measure taken on a machine with a drive indexed.
    #[test]
    #[ignore = "reads a drive's kept index: GLANCE_INDEX, GLANCE_SERIAL, GLANCE_ROOT"]
    fn showing_a_drive_in_the_organizer_is_timed() {
        let folder = std::env::var("GLANCE_INDEX").expect("GLANCE_INDEX: the folder indexes are kept in");
        let serial = u32::from_str_radix(&std::env::var("GLANCE_SERIAL").expect("GLANCE_SERIAL: the drive's serial, in hex"), 16).unwrap();
        let root = std::env::var("GLANCE_ROOT").expect("GLANCE_ROOT: the drive's root");
        let (index, _) = store::kept_in(std::path::Path::new(&folder), serial).expect("kept");
        let places = crate::disk::Places::of_this_pc();
        let space = crate::disk::space::read(&root, std::time::Instant::now() + std::time::Duration::from_secs(10)).map_or((0, 0), |space| (space.total, space.free));
        for _ in 0..3 {
            let started = std::time::Instant::now();
            let survey = crate::disk::Survey::take(&index, &root, &places, &Default::default(), space, crate::disk::now());
            let surveyed = started.elapsed();
            let tree = crate::disk::Tree::take(&index, &survey, index::ROOT, None, 400_000.0, &Default::default());
            let treed = started.elapsed();
            let _detail = crate::disk::Detail::take(&index, &survey, index::ROOT, crate::disk::Filter::default(), None, &tree, &Default::default());
            let all = started.elapsed();
            println!("{} names, {} folders: surveyed {:.1} ms, map {:.1} ms, lists {:.1} ms, {:.1} ms in all", index.names(), survey.folders(), surveyed.as_secs_f64() * 1e3, (treed - surveyed).as_secs_f64() * 1e3, (all - treed).as_secs_f64() * 1e3, all.as_secs_f64() * 1e3);
        }
    }

    /// How long finding takes in each order over a whole drive as it was kept (its folder `GLANCE_INDEX`, its serial
    /// `GLANCE_SERIAL` in hex): each order puts all that meet in it, not a few, so a word met by most names is the
    /// slowest. Said, not judged: a measure taken on a machine with a drive indexed.
    #[test]
    #[ignore = "reads a drive's kept index: GLANCE_INDEX, GLANCE_SERIAL"]
    fn each_order_over_a_whole_drive_is_timed() {
        let folder = std::env::var("GLANCE_INDEX").expect("GLANCE_INDEX: the folder indexes are kept in");
        let serial = u32::from_str_radix(&std::env::var("GLANCE_SERIAL").expect("GLANCE_SERIAL: the drive's serial, in hex"), 16).unwrap();
        let (index, _) = store::kept_in(std::path::Path::new(&folder), serial).expect("kept");
        println!("{} names", index.names());
        let orders = [(Sort::Match, false), (Sort::Written, false), (Sort::Name, false), (Sort::Name, true), (Sort::Size, false)];
        for typed in ["e", "a", "dll", "png", "报告", "glance"] {
            for (by, reversed) in orders {
                let query = Query::read(typed).ordered(Order { by, reversed });
                let started = std::time::Instant::now();
                let mut most = Duration::ZERO;
                let mut found = (0, 0, Vec::new());
                for _ in 0..3 {
                    let once = std::time::Instant::now();
                    found = query.find(&index, "C:\\", 40);
                    most = most.max(once.elapsed());
                }
                let first: Vec<String> = found.2.iter().take(3).map(|hit| hit.name.clone()).collect();
                println!("{typed:>8} {by:?}{} {:>9} met  {:>6.1} ms each, {:>6.1} at most  {first:?}", if reversed { " reversed" } else { "" }, found.0, started.elapsed().as_secs_f64() * 1000.0 / 3.0, most.as_secs_f64() * 1000.0);
            }
        }
    }
}
