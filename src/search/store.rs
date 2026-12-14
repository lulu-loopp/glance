//! A drive's index kept on disk, in Glance's own folder (`%LOCALAPPDATA%\Glance\Search`), with where its journal had
//! come to when it was kept, and read where it lies: its file mapped into memory, read in by Windows as a search goes
//! through it and let go of again as other programs want the memory (it is not Glance's own: what Task Manager says
//! Glance holds does not count it).
//!
//! Kept anew as one more file, numbered on (a file mapped in can be neither written over nor put another in its
//! place): written whole under another name, put on the disk, then named as kept, and read where it lies from then
//! on. The one before is kept too, those before it let go of. Checked whole as it is read: one that is not as
//! written is not used.
//!
//! What changed since it was kept whole is kept apart, beside it (see `keep_changes`), as it changes on: a few
//! megabytes written now and then, not the whole index (a large drive's is a couple of hundred), which is written
//! anew only once what changed grows large (see `super::Keeping`). Read with the index it was kept over, and only
//! with that one: one not as written, or kept over another, is not used, and what changed since that index was
//! kept is read from its drive's journal again.

use super::index::Index;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE};
use windows::Win32::Storage::FileSystem::{CreateFileW, GetFileSizeEx, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, OPEN_EXISTING};
use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READONLY};

const MAGIC: &[u8; 8] = b"GLNCSRCH";
const CHANGES_MAGIC: &[u8; 8] = b"GLNCCHNG";
const CHANGES_VERSION: u32 = 2;
/// (4: each entry's stat kept after the entries. 5: whether each file is kept in the cloud alone. 6: whether it was
/// listed with an administrator's rights.)
const VERSION: u32 = 6;
/// One kept with no more than that missing: searched as it was, and listed again whole behind it, as one whose
/// journal went past where it was kept is (see `super::begun`).
const BEFORE: u32 = 4;
/// One kept with all but whether it was listed with an administrator's rights (see `Kept::elevated`).
const UNSAID: u32 = 5;
/// How long what is kept before the index is (bytes).
const HEADER: usize = 48;

/// What the index was kept with: the drive it is of, its journal and where it had come to (the changes before that
/// are in it, or its folders they changed marked to be listed), where it has one, and whether every folder was listed
/// at least once (else its first listing was under way: the folders not yet listed are marked to be); and whether it was
/// listed by a Glance with an administrator's rights (none: kept before that was kept with it), whose index may hold
/// names others may not list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept {
    pub serial: u32,
    pub journal: Option<Cursor>,
    pub whole: bool,
    pub elevated: Option<bool>,
}

/// A drive's change journal (by its id), and where in it changes are read from next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub journal: u64,
    pub next: i64,
}

/// What an index is read from: a file mapped into memory, or (made here) bytes of its own.
pub enum Bytes {
    Mapped(Mapped),
    Owned(Vec<u64>, usize),
}

impl Bytes {
    pub fn slice(&self) -> &[u8] {
        match self {
            Bytes::Mapped(mapped) => unsafe { std::slice::from_raw_parts(mapped.view.Value as *const u8, mapped.len) },
            Bytes::Owned(words, len) => &bytemuck_bytes(words)[..*len],
        }
    }

    /// A copy of `bytes`, from where an index's parts may be read (a multiple of 8 bytes in memory).
    #[cfg(test)]
    pub fn owned(bytes: &[u8]) -> Bytes {
        let mut words = vec![0u64; bytes.len().div_ceil(8)];
        for (word, part) in words.iter_mut().zip(bytes.chunks(8)) {
            let mut eight = [0u8; 8];
            eight[..part.len()].copy_from_slice(part);
            *word = u64::from_le_bytes(eight);
        }
        Bytes::Owned(words, bytes.len())
    }
}

fn bytemuck_bytes(words: &[u64]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), words.len() * 8) }
}

/// A file mapped into memory to be read (none may write it, or put another in its place, while it is).
pub struct Mapped {
    file: HANDLE,
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

// (Only read, from any thread.)
unsafe impl Send for Mapped {}
unsafe impl Sync for Mapped {}

impl Mapped {
    fn open(path: &std::path::Path) -> io::Result<Mapped> {
        unsafe {
            let file = CreateFileW(&HSTRING::from(path.as_os_str()), GENERIC_READ.0, FILE_SHARE_READ, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None)?;
            let mut size = 0i64;
            let mapped = (|| {
                GetFileSizeEx(file, &mut size)?;
                // (An empty file cannot be mapped; none kept is.)
                if size <= 0 || size as u64 > usize::MAX as u64 {
                    return Err(windows::core::Error::from(windows::Win32::Foundation::ERROR_FILE_INVALID));
                }
                let mapping = CreateFileMappingW(file, None, PAGE_READONLY, 0, 0, None)?;
                let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
                if view.Value.is_null() {
                    let error = windows::core::Error::from_thread();
                    let _ = CloseHandle(mapping);
                    return Err(error);
                }
                Ok((mapping, view))
            })();
            match mapped {
                Ok((mapping, view)) => Ok(Mapped { file, mapping, view, len: size as usize }),
                Err(error) => {
                    let _ = CloseHandle(file);
                    Err(error.into())
                }
            }
        }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.mapping);
            let _ = CloseHandle(self.file);
        }
    }
}

/// Where the indexes are kept.
fn folder() -> PathBuf {
    crate::settings::local_dir().join("Search")
}

/// The file in `folder` the index of the drive of `serial` is kept in as its `number`th, and the one it is written to
/// first.
fn file(folder: &Path, serial: u32, number: u64) -> PathBuf {
    folder.join(format!("{serial:08X}.{number:016X}.index"))
}

fn writing(folder: &Path, serial: u32, number: u64) -> PathBuf {
    folder.join(format!("{serial:08X}.{number:016X}.new"))
}

/// The file what changed since the index of the drive of `serial` was kept whole is kept in, and the one it is
/// written to first.
fn changes_file(folder: &Path, serial: u32) -> PathBuf {
    folder.join(format!("{serial:08X}.changes"))
}

fn changes_writing(folder: &Path, serial: u32) -> PathBuf {
    folder.join(format!("{serial:08X}.changes.new"))
}

/// The numbers of the files the drive of `serial` has kept (each as `file` names it), the last first; and those
/// begun but never finished (each as `writing` names it).
fn numbers(folder: &Path, serial: u32) -> (Vec<u64>, Vec<u64>) {
    let (mut kept, mut begun) = (Vec::new(), Vec::new());
    let prefix = format!("{serial:08X}.");
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&prefix) else { continue };
        let Some((number, kind)) = rest.split_once('.') else { continue };
        let Ok(number) = u64::from_str_radix(number, 16) else { continue };
        match kind {
            "index" => kept.push(number),
            "new" => begun.push(number),
            _ => {}
        }
    }
    kept.sort_unstable_by(|a, b| b.cmp(a));
    (kept, begun)
}

/// FNV-1a, 64 bits: whether what is read is what was written.
#[derive(Clone, Copy)]
struct Sum(u64);

impl Sum {
    fn new() -> Sum {
        Sum(0xCBF2_9CE4_8422_2325)
    }

    fn add(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
        }
    }
}

/// What is written, summed as it is.
struct Summed<W: Write> {
    out: W,
    sum: Sum,
}

impl<W: Write> Write for Summed<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let wrote = self.out.write(bytes)?;
        self.sum.add(&bytes[..wrote]);
        Ok(wrote)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// `index` kept with `kept`, of a drive known `by_id`, as the next file: the index as read from there, to be used in
/// its place. (Where it could not be, the one before stands.)
pub fn keep(index: &Index, kept: Kept) -> io::Result<Index> {
    keep_in(&folder(), index, kept)
}

pub(super) fn keep_in(folder: &Path, index: &Index, kept: Kept) -> io::Result<Index> {
    std::fs::create_dir_all(folder)?;
    let (kept_numbers, _) = numbers(folder, kept.serial);
    let number = kept_numbers.first().map_or(1, |last| last + 1);
    let new = writing(folder, kept.serial, number);
    let written = (|| {
        let mut out = Summed { out: BufWriter::with_capacity(1 << 20, std::fs::File::create(&new)?), sum: Sum::new() };
        out.write_all(MAGIC)?;
        out.write_all(&VERSION.to_le_bytes())?;
        out.write_all(&flags(index, kept).to_le_bytes())?;
        out.write_all(&kept.serial.to_le_bytes())?;
        // (Its number, in a place not read: an index kept whole again as it was is still another, so what changed
        // over the one before is never taken to have changed over it.)
        out.write_all(&(number as u32).to_le_bytes())?;
        let cursor = kept.journal.unwrap_or(Cursor { journal: 0, next: 0 });
        out.write_all(&cursor.journal.to_le_bytes())?;
        out.write_all(&cursor.next.to_le_bytes())?;
        out.write_all(&index.made().to_le_bytes())?;
        index.write(&mut out)?;
        let sum = out.sum.0;
        let mut file = out.out.into_inner().map_err(|error| error.into_error())?;
        file.write_all(&sum.to_le_bytes())?;
        // (On the disk before it is named as kept: a PC that goes off meanwhile has the one before.)
        file.sync_all()
    })();
    let read = written.and_then(|()| {
        let path = file(folder, kept.serial, number);
        std::fs::rename(&new, &path)?;
        read(&path, kept.serial).map(|(index, _)| index).ok_or_else(|| io::Error::other("kept, but not read as it was written"))
    });
    if read.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    read
}

/// What `kept` says of an index, as it is kept with it.
fn flags(index: &Index, kept: Kept) -> u32 {
    u32::from(index.by_id()) | u32::from(kept.journal.is_some()) << 1 | u32::from(!kept.whole) << 2 | u32::from(kept.elevated == Some(true)) << 3
}

/// What `kept` says, read from `flags` and the journal's place (`journal`, `next`) kept with them, of the drive of
/// `serial` (none where they cannot be what was kept).
fn kept_from(flags: u32, serial: u32, journal: u64, next: i64) -> Option<Kept> {
    (flags & !15 == 0).then(|| Kept { serial, journal: (flags & 2 != 0).then_some(Cursor { journal, next }), whole: flags & 4 == 0, elevated: Some(flags & 8 != 0) })
}

/// How long a changes file's beginning is, and what is kept before each part of what changed in it (bytes): how long
/// the part is, then what the index was kept with as it was (see `flags`) and where its journal had come to.
const CHANGES_BEGINNING: usize = 24;
const PART_HEAD: usize = 32;

/// The beginning of the changes file of the drive of `serial` over the index of `base` sum.
fn changes_beginning(serial: u32, base: u64) -> [u8; CHANGES_BEGINNING] {
    let mut beginning = [0; CHANGES_BEGINNING];
    beginning[..8].copy_from_slice(CHANGES_MAGIC);
    beginning[8..12].copy_from_slice(&CHANGES_VERSION.to_le_bytes());
    beginning[12..16].copy_from_slice(&serial.to_le_bytes());
    beginning[16..].copy_from_slice(&base.to_le_bytes());
    beginning
}

/// The changes file of each drive (by its serial) as it was last read or written: the index it changed over (by its
/// sum) and how long it is, as far as it is as written (what is after that, a part cut short as the PC went off, is
/// written over).
static CHANGES: std::sync::Mutex<Option<std::collections::HashMap<u32, (u64, u64)>>> = std::sync::Mutex::new(None);

fn changes_known(serial: u32) -> Option<(u64, u64)> {
    CHANGES.lock().unwrap().as_ref()?.get(&serial).copied()
}

fn changes_now(serial: u32, known: Option<(u64, u64)>) {
    let mut all = CHANGES.lock().unwrap();
    let all = all.get_or_insert_with(Default::default);
    match known {
        Some(known) => all.insert(serial, known),
        None => all.remove(&serial),
    };
}

/// How many bytes what changed since the index of the drive of `serial` was kept whole takes, kept beside it (none
/// where nothing is kept over the index it has now, of `base` sum).
pub fn changes_bytes(serial: u32, base: Option<u64>) -> usize {
    changes_known(serial).filter(|&(over, _)| Some(over) == base).map_or(0, |(_, len)| len as usize)
}

/// What changed in `index` since what changed was last kept (see `Index::write_changes`), kept with `kept` after it,
/// beside the index it changed over: the part written after what is kept as written, and put on the disk. The first
/// over an index, a file begun anew: written whole under another name, put on the disk, then named as kept in place
/// of the one before (which changed over another). (Where it could not be, what was kept before stands: with the
/// journal read again from where it was.) What changed is then taken to be kept (see `Index::changes_kept`).
pub fn keep_changes(index: &Index, kept: Kept) -> io::Result<()> {
    keep_changes_in(&folder(), index, kept)
}

/// One part of what changed: how long it is, what it was kept with, what changed, and its sum.
fn part(index: &Index, kept: Kept) -> io::Result<Vec<u8>> {
    let mut body = Vec::with_capacity(PART_HEAD + index.changes_len() + 8);
    body.extend_from_slice(&0u64.to_le_bytes());
    body.extend_from_slice(&flags(index, kept).to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    let cursor = kept.journal.unwrap_or(Cursor { journal: 0, next: 0 });
    body.extend_from_slice(&cursor.journal.to_le_bytes());
    body.extend_from_slice(&cursor.next.to_le_bytes());
    index.write_changes(&mut body)?;
    let len = body.len() as u64 + 8;
    body[..8].copy_from_slice(&len.to_le_bytes());
    let mut sum = Sum::new();
    sum.add(&body);
    body.extend_from_slice(&sum.0.to_le_bytes());
    Ok(body)
}

pub(super) fn keep_changes_in(folder: &Path, index: &Index, kept: Kept) -> io::Result<()> {
    let base = index.base_sum().ok_or_else(|| io::Error::other("never kept whole"))?;
    let part = part(index, kept)?;
    let path = changes_file(folder, kept.serial);
    match changes_known(kept.serial).filter(|&(over, _)| over == base) {
        Some((_, len)) => {
            let written = (|| {
                use std::io::{Read, Seek, SeekFrom};
                let mut file = std::fs::OpenOptions::new().read(true).write(true).open(&path)?;
                // (Written after what is there only where that is still what was kept: not cut short or begun anew
                // by another meanwhile.)
                let mut beginning = [0; CHANGES_BEGINNING];
                file.read_exact(&mut beginning)?;
                if beginning != changes_beginning(kept.serial, base) || file.metadata()?.len() < len {
                    return Err(io::Error::other("what changed before is not as it was kept"));
                }
                file.set_len(len)?;
                file.seek(SeekFrom::Start(len))?;
                file.write_all(&part)?;
                file.sync_all()
            })();
            match written {
                Ok(()) => changes_now(kept.serial, Some((base, len + part.len() as u64))),
                // (Not known how much was written: the next begun anew.)
                Err(_) => changes_now(kept.serial, None),
            }
            written
        }
        // (Begun anew only with all that changed since the index was kept whole.)
        None if index.parts_kept() => Err(io::Error::other("what changed before is not where it was kept")),
        None => {
            let new = changes_writing(folder, kept.serial);
            let written = (|| {
                let mut file = std::fs::File::create(&new)?;
                file.write_all(&changes_beginning(kept.serial, base))?;
                file.write_all(&part)?;
                file.sync_all()?;
                drop(file);
                std::fs::rename(&new, &path)
            })();
            match written {
                Ok(()) => changes_now(kept.serial, Some((base, (CHANGES_BEGINNING + part.len()) as u64))),
                Err(_) => {
                    let _ = std::fs::remove_file(&new);
                }
            }
            written
        }
    }
}

/// What changed since `index` (as kept whole) was kept, beside it, held over it again, part by part, as far as each is
/// as written and kept after the one before; and what the last was kept with. None where none was kept over that
/// index.
fn changes_over(folder: &Path, index: &mut Index, serial: u32) -> Option<Kept> {
    // (What was known of it before is of another reading: what is written after what it holds must be what it holds
    // over this one, or begun anew.)
    changes_now(serial, None);
    let bytes = std::fs::read(changes_file(folder, serial)).ok()?;
    let base = index.base_sum()?;
    let u64_at = |at: usize| Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?));
    if bytes.get(..CHANGES_BEGINNING)? != changes_beginning(serial, base) {
        return None;
    }
    let (mut at, mut kept) = (CHANGES_BEGINNING, None);
    while let Some(part) = u64_at(at).and_then(|len| usize::try_from(len).ok()).filter(|&len| len >= PART_HEAD + 8).and_then(|len| bytes.get(at..at.checked_add(len)?)) {
        let (body, sum_bytes) = part.split_at(part.len() - 8);
        let mut sum = Sum::new();
        sum.add(body);
        let flags = u32::from_le_bytes(body[8..12].try_into().unwrap());
        let read = kept_from(flags, serial, u64::from_le_bytes(body[16..24].try_into().unwrap()), i64::from_le_bytes(body[24..32].try_into().unwrap()));
        let Some(read) = read.filter(|_| sum.0 == u64::from_le_bytes(sum_bytes.try_into().unwrap()) && flags & 1 == u32::from(index.by_id())) else { break };
        if !index.take_changes(&body[PART_HEAD..]) {
            break;
        }
        (at, kept) = (at + part.len(), Some(read));
    }
    changes_now(serial, Some((base, at as u64)));
    kept
}

/// The files of the drive of `serial` but the last two let go of (they are read no more), and those begun but never
/// finished. (One that cannot be let go of yet, read still or by a virus scanner, is let go of another time.)
pub fn let_go(serial: u32) {
    let_go_in(&folder(), serial);
}

fn let_go_in(folder: &Path, serial: u32) {
    let (kept, begun) = numbers(folder, serial);
    for &number in kept.iter().skip(2) {
        let _ = std::fs::remove_file(file(folder, serial, number));
    }
    let last = kept.first().copied().unwrap_or(0);
    for number in begun.into_iter().filter(|&number| number < last) {
        let _ = std::fs::remove_file(writing(folder, serial, number));
    }
    // (Kept as Glance first kept them, all of one file: read no more.)
    let _ = std::fs::remove_file(folder.join(format!("{serial:08X}.index")));
}

/// The index the drive of `serial` last kept, read where it lies, and what it was kept with; the one before where
/// that one is not as written; none where none is.
pub fn kept(serial: u32) -> Option<(Index, Kept)> {
    kept_in(&folder(), serial)
}

pub(super) fn kept_in(folder: &Path, serial: u32) -> Option<(Index, Kept)> {
    let (mut index, kept) = numbers(folder, serial).0.into_iter().find_map(|number| read(&file(folder, serial, number), serial))?;
    // (What was kept with what changed is the index as it is with it.)
    let kept = changes_over(folder, &mut index, serial).unwrap_or(kept);
    Some((index, kept))
}

fn read(path: &std::path::Path, serial: u32) -> Option<(Index, Kept)> {
    let bytes = Bytes::Mapped(Mapped::open(path).ok()?);
    let (by_id, kept, made, end) = {
        let body = bytes.slice();
        let (body, sum_bytes) = body.split_at_checked(body.len().checked_sub(8)?)?;
        let mut sum = Sum::new();
        sum.add(body);
        if sum.0 != u64::from_le_bytes(sum_bytes.try_into().ok()?) || body.get(..8)? != MAGIC {
            return None;
        }
        let u32_at = |at: usize| Some(u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?));
        let u64_at = |at: usize| Some(u64::from_le_bytes(body.get(at..at + 8)?.try_into().ok()?));
        let flags = u32_at(12)?;
        let version = u32_at(8)?;
        if !matches!(version, VERSION | UNSAID | BEFORE) || u32_at(16)? != serial || flags & !15 != 0 || (version != VERSION && flags & 8 != 0) {
            return None;
        }
        let journal = (flags & 2 != 0 && version != BEFORE).then(|| Some(Cursor { journal: u64_at(24)?, next: u64_at(32)? as i64 })).flatten();
        let elevated = (version == VERSION).then_some(flags & 8 != 0);
        (flags & 1 != 0, Kept { serial, journal, whole: flags & 4 == 0, elevated }, u64_at(40)?, body.len())
    };
    Some((Index::read(bytes, HEADER, end, by_id, made)?, kept))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::index::{Changes, Item, ROOT};

    fn index(names: &[&str]) -> Index {
        let mut index = Index::new(5, true);
        let items: Vec<Item> = names.iter().enumerate().map(|(n, name)| Item { name: name.encode_utf16().collect(), id: 10 + n as u64, attributes: 0x20, tag: 0, stat: Default::default() }).collect();
        let mut changes = Changes::default();
        index.list(ROOT, &items, &[], &mut changes);
        index.finish(changes);
        index
    }

    fn names(index: &Index) -> Vec<String> {
        (1..index.len()).map(|place| index.name(place).to_string_lossy().into_owned()).collect()
    }

    /// An index kept before its files' being in the cloud alone was is read and searched as it was, with no place in its
    /// journal to read on from: listed again whole behind it. One kept before that is not read.
    #[test]
    fn an_index_kept_before_is_searched_and_listed_again() {
        let folder = std::env::temp_dir().join(format!("glance-search-before-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let kept = Kept { serial: 0xABCE, journal: Some(Cursor { journal: 7, next: 99 }), whole: true, elevated: Some(false) };
        drop(keep_in(&folder, &index(&["a.txt"]), kept).unwrap());
        let path = file(&folder, 0xABCE, 1);
        let as_version = |version: u32| {
            let mut bytes = std::fs::read(&path).unwrap();
            let end = bytes.len() - 8;
            bytes[8..12].copy_from_slice(&version.to_le_bytes());
            let mut sum = Sum::new();
            sum.add(&bytes[..end]);
            bytes[end..].copy_from_slice(&sum.0.to_le_bytes());
            std::fs::write(&path, bytes).unwrap();
        };
        as_version(5);
        let (read, read_kept) = kept_in(&folder, 0xABCE).unwrap();
        assert_eq!((names(&read), read_kept), (vec!["a.txt".to_string()], Kept { elevated: None, ..kept }), "kept before its rights were said");
        drop(read);
        as_version(4);
        let (read, read_kept) = kept_in(&folder, 0xABCE).unwrap();
        assert_eq!((names(&read), read_kept), (vec!["a.txt".to_string()], Kept { journal: None, elevated: None, ..kept }));
        drop(read);
        as_version(3);
        assert!(kept_in(&folder, 0xABCE).is_none());
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// What changed since an index was kept whole, kept beside it a part at a time, is read with it, with where the
    /// journal had come to as the last part was kept. A part not as written is not read, nor those after it, and the
    /// next is written in its place. Once the index is kept whole anew, what changed over the one before is not read
    /// with it (it is with the one before, read where the last one is not as written).
    #[test]
    fn what_changed_is_kept_beside_the_index() {
        use std::os::windows::ffi::OsStrExt;
        let folder = std::env::temp_dir().join(format!("glance-search-changes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let kept = Kept { serial: 0xABCF, journal: Some(Cursor { journal: 7, next: 99 }), whole: true, elevated: Some(true) };
        let add = |index: &mut Index, name: &str, id: u64| {
            let before = index.children(&std::collections::HashSet::from([ROOT]));
            let mut items: Vec<Item> = before[&ROOT].iter().map(|&place| Item { name: index.name(place).encode_wide().collect(), id: 0, attributes: 0x20, tag: 0, stat: index.stat(place) }).collect();
            items.push(Item { name: name.encode_utf16().collect(), id, attributes: 0x20, tag: 0, stat: Default::default() });
            let mut changes = Changes::default();
            index.list(ROOT, &items, &before[&ROOT], &mut changes);
            index.finish(changes);
        };
        let at = |next: i64| Kept { journal: Some(Cursor { journal: 7, next }), ..kept };
        let keep_part = |index: &mut Index, kept: Kept| {
            keep_changes_in(&folder, index, kept).unwrap();
            index.changes_kept();
        };
        let read = || {
            let (index, kept) = kept_in(&folder, 0xABCF).unwrap();
            (names(&index), kept)
        };
        let abc = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let mut index = keep_in(&folder, &index(&["a.txt"]), kept).unwrap();
        add(&mut index, "b.txt", 20);
        keep_part(&mut index, at(150));
        let first = std::fs::metadata(changes_file(&folder, 0xABCF)).unwrap().len();
        add(&mut index, "c.txt", 21);
        keep_part(&mut index, at(200));
        assert_eq!(read(), (abc(&["a.txt", "b.txt", "c.txt"]), at(200)));
        drop(index);

        // The last part not as written: read as far as the one before, and the next written in its place.
        let path = changes_file(&folder, 0xABCF);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[first as usize + 40] ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        let (mut index, read_kept) = kept_in(&folder, 0xABCF).unwrap();
        assert_eq!((names(&index), read_kept), (abc(&["a.txt", "b.txt"]), at(150)));
        add(&mut index, "d.txt", 22);
        keep_part(&mut index, at(250));
        assert_eq!(read(), (abc(&["a.txt", "b.txt", "d.txt"]), at(250)));

        // Kept whole anew: what changed over the one before is not read with it, and what changes now is kept anew.
        let anew = keep_in(&folder, &index, at(300)).unwrap();
        drop(index);
        let mut index = anew;
        assert_eq!(read(), (abc(&["a.txt", "b.txt", "d.txt"]), at(300)));
        add(&mut index, "e.txt", 23);
        assert_eq!(changes_bytes(0xABCF, index.base_sum()), 0);
        keep_part(&mut index, at(350));
        assert_eq!(read(), (abc(&["a.txt", "b.txt", "d.txt", "e.txt"]), at(350)));
        // Cut short by another meanwhile: nothing written after what is left of it (the next kept whole).
        let path = changes_file(&folder, 0xABCF);
        let short = std::fs::read(&path).unwrap()[..CHANGES_BEGINNING].to_vec();
        std::fs::write(&path, &short).unwrap();
        add(&mut index, "f.txt", 24);
        assert!(keep_changes_in(&folder, &index, at(400)).is_err());
        assert!(keep_changes_in(&folder, &index, at(400)).is_err(), "not begun anew without what was kept before");
        assert_eq!(std::fs::read(&path).unwrap(), short);
        assert_eq!(read(), (abc(&["a.txt", "b.txt", "d.txt"]), at(300)));
        drop(index);
        // That one not as written: the one before is read, with no part over it (what was over it was begun anew).
        let last = file(&folder, 0xABCF, 2);
        let mut bytes = std::fs::read(&last).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0x40;
        std::fs::write(&last, bytes).unwrap();
        assert_eq!(read(), (abc(&["a.txt"]), kept));
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Read with what changed over it not read (the file held by another meanwhile): what changes after is begun anew
    /// over it, not written after what was kept over it before.
    #[test]
    fn what_changed_not_read_is_not_written_after() {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::fs::OpenOptionsExt;
        let folder = std::env::temp_dir().join(format!("glance-search-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let kept = Kept { serial: 0xABD1, journal: None, whole: true, elevated: Some(true) };
        // (The root listed holding only `keep` of what it held.)
        let list = |index: &mut Index, keep: &[&str]| {
            let before = index.children(&std::collections::HashSet::from([ROOT]));
            let items: Vec<Item> = before[&ROOT]
                .iter()
                .filter(|&&place| keep.contains(&index.name(place).to_string_lossy().as_ref()))
                .map(|&place| Item { name: index.name(place).encode_wide().collect(), id: 0, attributes: 0x20, tag: 0, stat: index.stat(place) })
                .collect();
            let mut changes = Changes::default();
            index.list(ROOT, &items, &before[&ROOT], &mut changes);
            index.finish(changes);
        };
        let alive = |index: &Index| (1..index.len()).filter(|&place| index.entry(place).alive()).map(|place| index.name(place).to_string_lossy().into_owned()).collect::<Vec<_>>();
        let mut index = keep_in(&folder, &index(&["a.txt", "b.txt"]), kept).unwrap();
        list(&mut index, &["a.txt"]);
        keep_changes_in(&folder, &index, kept).unwrap();
        index.changes_kept();
        drop(index);
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(changes_file(&folder, 0xABD1)).unwrap();
        let (mut index, _) = kept_in(&folder, 0xABD1).unwrap();
        drop(held);
        assert_eq!(alive(&index), ["a.txt", "b.txt"]);
        list(&mut index, &["b.txt"]);
        keep_changes_in(&folder, &index, kept).unwrap();
        drop(index);
        let (index, _) = kept_in(&folder, 0xABD1).unwrap();
        assert_eq!(alive(&index), ["b.txt"], "b.txt not let go of again");
        drop(index);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// An index kept whole again as it was is another (what changed over the one before is not taken over it).
    #[test]
    fn an_index_kept_whole_again_is_another() {
        let folder = std::env::temp_dir().join(format!("glance-search-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let kept = Kept { serial: 0xABD0, journal: None, whole: true, elevated: Some(true) };
        let first = keep_in(&folder, &index(&["a.txt"]), kept).unwrap();
        let second = keep_in(&folder, &first, kept).unwrap();
        assert_eq!(names(&first), names(&second));
        assert_ne!(first.base_sum(), second.base_sum());
        drop((first, second));
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Kept, it is read where it lies, with what it was kept with; kept again, it is the next file, the one before it
    /// kept, those older let go of (once they are read no more); the last not as written, the one before is read.
    #[test]
    fn indexes_are_kept_one_after_another() {
        let folder = std::env::temp_dir().join(format!("glance-search-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let kept = Kept { serial: 0xABCD, journal: Some(Cursor { journal: 7, next: 99 }), whole: true, elevated: Some(true) };
        let first = keep_in(&folder, &index(&["a.txt"]), kept).unwrap();
        assert_eq!(names(&first), ["a.txt"]);
        let (read, read_kept) = kept_in(&folder, 0xABCD).unwrap();
        assert_eq!((names(&read), read_kept), (vec!["a.txt".to_string()], kept));
        // (Mapped in, it cannot be put away.)
        assert!(std::fs::remove_file(file(&folder, 0xABCD, 1)).is_err());
        drop((first, read));

        let second = keep_in(&folder, &index(&["b.txt"]), Kept { journal: None, elevated: Some(false), ..kept }).unwrap();
        let third = keep_in(&folder, &index(&["c.txt"]), Kept { whole: false, ..kept }).unwrap();
        assert!(!kept_in(&folder, 0xABCD).unwrap().1.whole, "kept as listed in part");
        drop(second);
        let_go_in(&folder, 0xABCD);
        assert_eq!(numbers(&folder, 0xABCD).0, [3, 2]);
        assert_eq!(names(&kept_in(&folder, 0xABCD).unwrap().0), ["c.txt"]);
        drop(third);

        // The last not as written: the one before is read.
        let last = file(&folder, 0xABCD, 3);
        let mut bytes = std::fs::read(&last).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0x40;
        std::fs::write(&last, bytes).unwrap();
        let (read, read_kept) = kept_in(&folder, 0xABCD).unwrap();
        assert_eq!((names(&read), read_kept.journal, read_kept.elevated), (vec!["b.txt".to_string()], None, Some(false)));
        // Another drive's are not read.
        assert!(kept_in(&folder, 0x1234).is_none());
        drop(read);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
