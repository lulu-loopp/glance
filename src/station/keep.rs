//! What the station does with what it is given: its shelf and its folder together (see `shelf`, `folder`). Each change
//! is saved as it is made.

use super::clipboard::Content;
use super::folder::Folder;
use super::shelf::{Arrived, Entry, Full, Item, Rules, Shelf, What};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The longest text kept on the shelf itself (UTF-8 bytes); longer, it is kept as a file of the station's own (the
/// shelf is written whole at each change).
const TEXT_MOST: usize = 16 << 10;
/// The most things copied kept in Recently copied, of those that do not stay (the oldest go first).
const COPIED_MOST: usize = 200;

/// How much a drive is left with by what devices nearby send to a folder of the user's (as the helper leaves its own).
const ROOM_LEFT: u64 = 1 << 30;

/// Why what was given was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No room left but what stays holds (see `shelf::Full`).
    Full,
    /// What it keeps of it could not be written (its disk full, a file to be copied in use or gone).
    Unwritten,
    /// What it holds already could not be read yet (another program holds its list): nothing is put on it till it is.
    Unread,
}

impl From<Full> for Refused {
    fn from(_: Full) -> Refused {
        Refused::Full
    }
}

pub struct Keep {
    pub shelf: Shelf,
    pub folder: Folder,
    pub rules: Rules,
    /// Files put on it kept as a copy too.
    pub always_copy: bool,
    /// Where files sent from devices nearby go, under the names they came with, where the user chose a folder for them
    /// (none: kept by the station itself, see `arrived`).
    pub nearby_folder: Option<PathBuf>,
    /// Why what was last given could not be taken, where it could not.
    pub refused: Option<Refused>,
    /// The shelf as it was last saved could not be read yet (see `read`): `shelf` is none, and nothing is saved over it.
    unread: bool,
    /// The kept files of what was taken off the shelf, each to go once the shelf is saved without it.
    gone: Vec<String>,
    /// The files written for what is being taken now (see `all_or_none`).
    written: Vec<String>,
}

impl Keep {
    /// The station as it was last saved in `folder` (where that can be read now: see `read`).
    pub fn open(folder: Folder, rules: Rules, always_copy: bool) -> Keep {
        let mut keep = Keep { shelf: Shelf::default(), folder, rules, always_copy, nearby_folder: None, refused: None, unread: true, gone: Vec::new(), written: Vec::new() };
        keep.read();
        keep
    }

    /// Whether the shelf as it was last saved is read: read now where it could not be before (another program held it).
    /// Till it is, nothing is on the station, nothing is taken onto it, and nothing is saved.
    pub fn read(&mut self) -> bool {
        if self.unread {
            match self.folder.load() {
                Ok(shelf) => (self.shelf, self.unread, self.refused) = (shelf, false, None),
                Err(error) => {
                    if self.refused != Some(Refused::Unread) {
                        crate::journal::note(format!("station: its shelf cannot be read now, and is left as it is ({error})"));
                    }
                    self.refused = Some(Refused::Unread);
                }
            }
        }
        !self.unread
    }

    /// Takes `content` onto the shelf at `now_ms` (`copied`: as it was copied, into Recently copied; `stays_here`: see
    /// `shelf::Item::stays_here`): its number; why not, where what it keeps of it has no room or cannot be written.
    pub fn take(&mut self, content: Content, copied: bool, stays_here: bool, now_ms: u64) -> Result<u64, Refused> {
        if !self.read() {
            return Err(Refused::Unread);
        }
        // Copied again as it was before: the one before goes (the latest stands for both), but one pinned or tagged,
        // which stays as it is, the newest now.
        let again: Vec<u64> = self.shelf.items.iter().filter(|item| copied && item.copied && self.is_of(item, &content)).map(|item| item.id).collect();
        if let Some(id) = again.iter().copied().find(|id| self.shelf.get(*id).is_some_and(Item::stays)) {
            self.refused = None;
            self.shelf.copied_again(id, stays_here, now_ms);
            self.save();
            return Ok(id);
        }
        self.all_or_none(|keep| {
            let (what, own_bytes) = keep.made(content)?;
            for id in again {
                keep.take_off(id);
            }
            let id = keep.shelf.put(what, now_ms, copied, stays_here, own_bytes);
            if copied {
                for id in keep.shelf.past(COPIED_MOST, |item| item.copied) {
                    keep.take_off(id);
                }
            }
            Ok(id)
        })
    }

    /// What `take` puts on the shelf there and saved. Where it cannot be, or the shelf cannot be saved with it, the shelf
    /// is as it was, what went to make room for it with its files, and what was written for it is gone again.
    fn all_or_none<T>(&mut self, take: impl FnOnce(&mut Keep) -> Result<T, Refused>) -> Result<T, Refused> {
        let (was, gone) = (self.shelf.clone(), self.gone.len());
        let taken = take(self).and_then(|taken| if self.save() { Ok(taken) } else { Err(Refused::Unwritten) });
        let written = std::mem::take(&mut self.written);
        if taken.is_err() {
            self.shelf = was;
            self.gone.truncate(gone);
            self.folder.remove(written.iter().map(String::as_str));
        }
        self.refused = taken.as_ref().err().copied();
        taken
    }

    /// Whether `item` is what `content` is made into (see `made`): the same words, picture, file or files, what it keeps
    /// of them the same bytes, and files kept as a copy where they are to be.
    fn is_of(&self, item: &Item, content: &Content) -> bool {
        let holds = |file: &str, bytes: &[u8]| item.own_bytes == bytes.len() as u64 && self.folder.holds(file, bytes);
        match (content, &item.what) {
            (Content::Text(text), What::Link { url }) => url == text.trim(),
            (Content::Text(text), What::Text { text: kept }) => kept == text,
            (Content::Text(text), What::Saved { file, words: true, .. }) => holds(file, text.as_bytes()),
            (Content::Png(png), What::Picture { file, .. }) => holds(file, png),
            (Content::Saved { name, bytes }, What::Saved { file, name: kept, words: false }) => kept == name && holds(file, bytes),
            (Content::Files(paths), What::Files { paths: at, kept }) => {
                paths == at
                    && paths.iter().enumerate().all(|(index, path)| match kept.get(index).filter(|name| !name.is_empty()) {
                        Some(name) => self.folder.holds_file(name, path),
                        // (A folder is pointed to only.)
                        None => !self.always_copy || !path.is_file(),
                    })
            }
            _ => false,
        }
    }

    /// What `content` is on the shelf, what it keeps of it written to its folder (room made for it first), and how many
    /// bytes that is.
    fn made(&mut self, content: Content) -> Result<(What, u64), Refused> {
        match content {
            Content::Text(text) => {
                let trimmed = text.trim();
                if is_link(trimmed) {
                    Ok((What::Link { url: trimmed.to_string() }, 0))
                } else if text.len() <= TEXT_MOST {
                    Ok((What::Text { text }, 0))
                } else {
                    let first = trimmed.lines().next().unwrap_or_default().chars().take(40).collect::<String>();
                    let file = self.kept(text.as_bytes(), "txt", false)?;
                    Ok((What::Saved { file, name: format!("{first}.txt"), words: true }, text.len() as u64))
                }
            }
            Content::Png(png) => Ok((What::Picture { file: self.kept(&png, "png", false)?, name: String::new() }, png.len() as u64)),
            // (Given by another program, from where it does not say: as from the Internet, as Windows takes such a
            // file, not trusted once it is on the station.)
            Content::Saved { name, bytes } => {
                let extension = std::path::Path::new(&name).extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_string();
                Ok((What::Saved { file: self.kept(&bytes, &extension, true)?, name, words: false }, bytes.len() as u64))
            }
            Content::Files(paths) => {
                if !self.always_copy {
                    return Ok((What::Files { paths, kept: Vec::new() }, 0));
                }
                // A copy of each file (not of a folder: a folder is pointed to only). One not copied, none kept: they
                // are not taken (else they would seem kept, and one be lost with its file).
                let files: Vec<Option<u64>> = paths.iter().map(|path| std::fs::metadata(path).ok().filter(|meta| meta.is_file()).map(|meta| meta.len())).collect();
                self.room_for(files.iter().flatten().sum())?;
                let mut kept = Vec::new();
                for (path, file) in paths.iter().zip(&files) {
                    match file.map(|_| self.folder.keep_file(path)) {
                        Some(Ok(name)) => {
                            self.written.push(name.clone());
                            kept.push(name);
                        }
                        Some(Err(_)) => return Err(Refused::Unwritten),
                        None => kept.push(String::new()),
                    }
                }
                Ok((What::Files { paths, kept }, files.iter().flatten().sum()))
            }
        }
    }

    /// The files of the sending `session` from `from` (each where it is, as it was sent, how large it said it is)
    /// moved into its own folder and put on the shelf at `now_ms` (see `Shelf::arrived`), room made for them first:
    /// those taken in (each with how large it is). One moved already (taken in before,
    /// and the shelf not kept then) is taken as it is. One that is not a plain file where it was said to be is left
    /// out (see `Folder::adopt`). One that cannot be moved now leaves the rest as they are, to be taken again. Joined
    /// with what came from that device last where it may be (`joins`), else on their own (what was fetched from a
    /// paired PC: see `pcs::seek`).
    pub fn arrived(&mut self, session: &str, files: &[(PathBuf, String, u64)], from: super::shelf::Device, now_ms: u64, joins: bool) -> Result<Vec<(super::shelf::Arrived, u64)>, Refused> {
        if !self.read() {
            return Err(Refused::Unread);
        }
        let (arrived, id) = self.all_or_none(|keep| {
            let names = files.iter().enumerate().map(|(index, (_, name, _))| {
                let extension = Path::new(name).extension().and_then(|extension| extension.to_str()).unwrap_or_default();
                Folder::arrived_name(session, index, extension)
            });
            // (Those on the shelf already, their receipt given again though it was taken in: not put on it twice, nor room
            // made for them.)
            let on_it: HashSet<String> = keep.shelf.items.iter().flat_map(|item| item.what.own_files()).map(str::to_string).collect();
            let files: Vec<_> = files.iter().zip(names).collect();
            keep.room_for(files.iter().filter(|((source, ..), file)| !on_it.contains(file) && (source.exists() || keep.folder.path(file).exists())).map(|((_, _, size), _)| size).sum())?;
            let (mut arrived, mut put) = (Vec::new(), Vec::new());
            let mut own_bytes = 0;
            for ((source, name, _), file) in files {
                let size = match std::fs::metadata(keep.folder.path(&file)) {
                    Ok(moved) => moved.len(),
                    Err(_) => match keep.folder.adopt(source, &file) {
                        Ok(size) => size,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                            crate::journal::note(format!("nearby: a file sent was left out ({error})"));
                            continue;
                        }
                        Err(_) => return Err(Refused::Unwritten),
                    },
                };
                let one = Arrived { file, name: name.clone() };
                if !on_it.contains(&one.file) {
                    own_bytes += size;
                    put.push(one.clone());
                    arrived.push((one, size));
                }
            }
            let id = (!put.is_empty()).then(|| keep.shelf.arrived(put, from, now_ms, own_bytes, joins));
            Ok((arrived, id))
        })?;
        if let Some(id) = id {
            // (The folders sent made as they are given out now: their tile shows them as folders.)
            if let Some(What::Came { files }) = self.shelf.get(id).map(|item| &item.what) {
                if self.given(files).is_none() {
                    crate::journal::note("nearby: a folder sent could not be made as it is given out");
                }
            }
        }
        Ok(arrived)
    }

    /// The files of the sending from `from` (each where it is, as it was sent, how large it said it is) moved into
    /// `dir` under the names they came with (made plain names, and a name there taken: "name (1)"), a folder sent made
    /// there as a folder of its own (see `folder::new_folder`), and put on the shelf where they are at `now_ms` (see
    /// `Shelf::arrived_at`): each taken in, where it is now and how large. The station keeps none of them: taken off
    /// it, or gone with time, they stay. One no longer where it was said to be (taken in before) or not a plain file
    /// is left out (see `folder::adopt_to`). One that cannot be moved now leaves the rest where they are, to be taken
    /// again: those moved before it put on the shelf all the same.
    pub fn arrived_into(&mut self, dir: &Path, files: &[(PathBuf, String, u64)], from: super::shelf::Device, now_ms: u64) -> Result<Vec<(PathBuf, u64)>, Refused> {
        if !self.read() {
            return Err(Refused::Unread);
        }
        let mut folders: Vec<(String, PathBuf)> = Vec::new();
        let mut taken = Vec::new();
        let mut shelved = Vec::new();
        let mut refused = None;
        for (source, name, _) in files {
            let mut parts = super::folder::parts_of(name);
            let file = parts.pop().unwrap_or_default();
            // (In a folder sent: that folder made as the first of its files comes, once for the sending.)
            let place = match parts.split_first() {
                None => Ok(dir.to_path_buf()),
                Some((top, inner)) => match folders.iter().find(|(name, _)| name == top) {
                    Some((_, made)) => Ok(made.clone()),
                    None => super::folder::new_folder(dir, top).inspect(|made| {
                        folders.push((top.clone(), made.clone()));
                        shelved.push(made.clone());
                    }),
                }
                .map(|top| inner.iter().fold(top, |path, part| path.join(part))),
            };
            let moved = place.and_then(|place| super::folder::adopt_named(source, &place, &file));
            match moved {
                Ok((path, size)) => {
                    if parts.is_empty() {
                        shelved.push(path.clone());
                    }
                    taken.push((path, size));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                    crate::journal::note(format!("nearby: a file sent was left out ({error})"));
                    continue;
                }
                Err(error) => {
                    crate::journal::note(format!("nearby: a file sent could not be put in the folder chosen ({error})"));
                    refused = Some(Refused::Unwritten);
                    break;
                }
            }
        }
        if !shelved.is_empty() {
            self.shelf.arrived_at(shelved, from, now_ms);
            self.save();
        }
        self.refused = refused;
        match refused {
            Some(refused) => Err(refused),
            None => Ok(taken),
        }
    }

    /// How much a device nearby may send now: what the station has room for, or, where what is sent goes to a folder of
    /// the user's, what that folder's drive has free, short of `ROOM_LEFT`.
    pub fn room_offered(&self) -> u64 {
        match &self.nearby_folder {
            Some(dir) => super::folder::free_space(dir).unwrap_or(0).saturating_sub(ROOM_LEFT),
            None => self.shelf.room(self.rules),
        }
    }

    /// The files sent from devices nearby `files` as they are given out (see `shelf::entries`): each sent by itself
    /// under the name it came with, each folder sent as that folder. None where one cannot be.
    pub fn given(&self, files: &[Arrived]) -> Option<Vec<PathBuf>> {
        super::shelf::entries(files).into_iter().map(|entry| self.entry_given(entry)).collect()
    }

    /// What was sent from a device nearby as `entry` (see `shelf::entries`) as it is given out: a file by itself under
    /// the name it came with, a folder as that folder. None where it cannot be.
    fn entry_given(&self, entry: Entry) -> Option<PathBuf> {
        match entry {
            Entry::File(arrived) => self.folder.named(&arrived.file, &arrived.name),
            Entry::Folder { name, files } => self.folder.sent_folder(name, &files),
        }
    }

    /// A file or folder put on the station at `path` as it is given out: where it is, or where it is gone, its copy kept
    /// as `kept` (by its name). None where that cannot be.
    fn file_given(&self, path: &std::path::Path, kept: Option<&String>) -> Option<PathBuf> {
        match kept.filter(|name| !name.is_empty() && !path.exists()) {
            Some(name) => self.folder.named(name, &path.file_name().unwrap_or_default().to_string_lossy()),
            None => Some(path.to_path_buf()),
        }
    }

    /// Part `at` of what `item` holds together (see `shelf::What::parts`) as it is given out by itself, the rest of it
    /// left as it is: a file or folder put on it, one sent. None where it holds no such part, or it cannot be given.
    pub fn part_of(&self, item: &Item, at: usize) -> Option<PathBuf> {
        match &item.what {
            What::Files { paths, kept } => self.file_given(paths.get(at)?, kept.get(at)),
            What::Came { files } => self.entry_given(super::shelf::entries(files).into_iter().nth(at)?),
            _ => None,
        }
    }

    /// Each of the files sent from devices nearby `files` where it is given out: by itself, or in its folder (see
    /// `given`), in their order. None for one that cannot be.
    pub fn given_each(&self, files: &[Arrived]) -> Vec<Option<PathBuf>> {
        let entries = super::shelf::entries(files);
        files
            .iter()
            .map(|arrived| match arrived.folder() {
                None => self.folder.named(&arrived.file, &arrived.name),
                Some(top) => {
                    let first = entries.iter().find_map(|entry| match entry {
                        Entry::Folder { name, files } if *name == top => files.first(),
                        _ => None,
                    })?;
                    self.folder.sent_file(&self.folder.sent_folder_path(&first.file, top), arrived)
                }
            })
            .collect()
    }

    /// The words sent as messages from `from` (see `nearby::Receipt::words`) put on the shelf at `now_ms`, each as words
    /// given are (a link, text, or text too long for the shelf saved as words), from that device: their numbers. All or
    /// none (what was kept of those made before one that cannot be, removed).
    pub fn words_arrived(&mut self, words: &[String], from: &super::shelf::Device, now_ms: u64) -> Result<Vec<u64>, Refused> {
        if !self.read() {
            return Err(Refused::Unread);
        }
        self.all_or_none(|keep| {
            let mut ids = Vec::new();
            for one in words {
                let (what, own_bytes) = keep.made(Content::Text(one.clone()))?;
                ids.push(keep.shelf.put(what, now_ms, false, false, own_bytes));
                keep.shelf.items.last_mut().expect("just put").from = Some(from.clone());
            }
            Ok(ids)
        })
    }

    /// `bytes` kept as a file of its own of the kind `extension` says (`untrusted`: marked as from the Internet), room
    /// made for them: its name.
    fn kept(&mut self, bytes: &[u8], extension: &str, untrusted: bool) -> Result<String, Refused> {
        self.room_for(bytes.len() as u64)?;
        let name = self.folder.keep(bytes, extension, untrusted).map_err(|_| Refused::Unwritten)?;
        self.written.push(name.clone());
        Ok(name)
    }

    /// Room for `bytes` more of its own (see `Shelf::room_for`), what went for it taken off (its files there till the shelf
    /// is saved: see `gone`).
    fn room_for(&mut self, bytes: u64) -> Result<(), Full> {
        let items = self.shelf.room_for(bytes, self.rules)?;
        self.go(&items);
        Ok(())
    }

    /// Takes `id` off the shelf, and what it kept of it.
    pub fn remove(&mut self, id: u64) {
        if self.take_off(id) {
            self.save();
        }
    }

    /// `id` taken off the shelf, to be saved so. Whether it was on it.
    fn take_off(&mut self, id: u64) -> bool {
        let item = self.shelf.take(id);
        self.go(item.as_slice());
        item.is_some()
    }

    /// The files of `items`, taken off the shelf, to go once it is saved.
    fn go(&mut self, items: &[Item]) {
        self.gone.extend(items.iter().flat_map(|item| item.what.own_files()).filter(|name| !name.is_empty()).map(str::to_string));
    }

    /// All that does not stay taken off: of what was put on it, or (`copied`) of what was copied lately.
    pub fn clear(&mut self, copied: bool) {
        for id in self.shelf.past(0, |item| item.copied == copied) {
            self.remove(id);
        }
    }

    pub fn pin(&mut self, id: u64, pinned: bool, now_ms: u64) {
        self.shelf.pin(id, pinned, now_ms);
        self.save();
    }

    /// The things that hold one of `files` (sent from devices nearby, kept here and listed among the files come lately,
    /// pinned or tagged there) held at `now_ms` for it, and no others (see `shelf::Item::held`).
    pub fn hold(&mut self, files: &HashSet<PathBuf>, now_ms: u64) {
        let holding: Vec<u64> = self
            .shelf
            .items
            .iter()
            .filter(|item| !files.is_empty() && matches!(&item.what, What::Came { files: came } if self.given_each(came).into_iter().flatten().any(|path| files.contains(&path))))
            .map(|item| item.id)
            .collect();
        if self.shelf.hold(now_ms, |item| holding.contains(&item.id)) {
            self.save();
        }
    }

    /// The thing `id` used at `now_ms`, where it is pinned (they are listed by it: see `shelf::listed`).
    pub fn used(&mut self, id: u64, now_ms: u64) {
        if self.shelf.get(id).is_some_and(|item| item.pinned) {
            self.shelf.used(id, now_ms);
            self.save();
        }
    }

    /// `change` made to its tags, or what is of them.
    pub fn tags(&mut self, change: impl FnOnce(&mut Shelf)) {
        change(&mut self.shelf);
        self.save();
    }

    /// `id`, one it keeps itself, given out by `name` from now on (see `Shelf::rename`).
    pub fn rename(&mut self, id: u64, part: Option<usize>, name: &str) -> Result<(), super::shelf::NotRenamed> {
        self.shelf.rename(id, part, name)?;
        self.save();
        Ok(())
    }

    /// The bytes part `at` of `id` keeps of its own (see `What::part_own_files`).
    fn part_bytes(&self, id: u64, at: usize) -> u64 {
        let Some(item) = self.shelf.get(id) else { return 0 };
        item.what.part_own_files(at).into_iter().filter_map(|name| std::fs::metadata(self.folder.path(name)).ok()).map(|kept| kept.len()).sum()
    }

    /// Part `at` of `id` taken out of it, a thing of its own listed just after it (see `Shelf::take_part`): its number.
    pub fn take_part(&mut self, id: u64, at: usize) -> Option<u64> {
        let taken = self.shelf.take_part(id, at, self.part_bytes(id, at))?;
        self.save();
        self.part_taken(id, at, taken);
        Some(taken)
    }

    /// Part `at` of `id` taken out of it, `made`: what is chosen chosen as it is now (see `select::part_taken`).
    fn part_taken(&self, id: u64, at: usize, made: u64) {
        let left = self.shelf.get(id).map_or(0, |item| item.what.parts());
        super::select::part_taken(id, at, made, left);
    }

    /// Part `at` of `id` as a thing of its own: taken out of it (see `take_part`), or `id` itself where it holds it
    /// alone (the others of it taken out before it). Its number.
    fn part_alone(&mut self, id: u64, at: usize) -> Option<u64> {
        self.take_part(id, at).or_else(|| (at == 0 && self.shelf.get(id)?.what.parts() == 1).then_some(id))
    }

    /// Parts of what things hold together (`parts`: each by the thing's number and its place among them, as listed now)
    /// each a thing of its own (see `part_alone`): their numbers. Those of one thing are taken out the last first, each
    /// leaving those before it where they were, the first of all of it left as what held them.
    pub fn take_parts(&mut self, mut parts: Vec<(u64, usize)>) -> Vec<u64> {
        parts.sort_by(|one, other| other.cmp(one));
        parts.dedup();
        parts.into_iter().filter_map(|(id, at)| self.part_alone(id, at)).collect()
    }

    /// All `id` holds together each a thing of its own, listed in its order where it was (see `Shelf::take_part`).
    pub fn split(&mut self, id: u64) {
        let parts = self.shelf.get(id).map_or(0, |item| item.what.parts());
        // (The last first: each taken out listed just after it, before those taken out after it.)
        for at in (1..parts).rev() {
            if let Some(made) = self.shelf.take_part(id, at, self.part_bytes(id, at)) {
                self.part_taken(id, at, made);
            }
        }
        if parts > 1 {
            self.save();
        }
    }

    /// Part `at` of `id` taken off it, its own files with it (see `remove`): all of `id` where it holds it alone.
    pub fn remove_part(&mut self, id: u64, at: usize) {
        if let Some(part) = self.part_alone(id, at) {
            self.remove(part);
        }
    }

    /// The file or folder at `from` renamed to `to`: what holds it holds it there (see `Shelf::moved`).
    pub fn moved(&mut self, from: &std::path::Path, to: &std::path::Path) {
        if self.shelf.moved(from, to) {
            self.save();
        }
    }

    /// Takes off what has stayed its days (see `Rules::keep_days`).
    pub fn expire(&mut self, now_ms: u64) {
        if !self.read() {
            return;
        }
        let gone = self.shelf.expire(self.rules, now_ms);
        self.go(&gone);
        if !gone.is_empty() {
            self.save();
        }
    }

    /// What `item` gives as it is copied or dragged off: its text, its files (a file gone from where it was, its copy
    /// where one is kept), or its picture. A file of its own goes by the name it came with (see `Folder::named`).
    pub fn content_of(&self, item: &Item) -> Option<Content> {
        Some(match &item.what {
            What::Text { text } => Content::Text(text.clone()),
            What::Link { url } => Content::Text(url.clone()),
            What::Files { paths, kept } => Content::Files(paths.iter().enumerate().map(|(at, path)| self.file_given(path, kept.get(at))).collect::<Option<Vec<PathBuf>>>()?),
            What::Picture { file, .. } => Content::Png(std::fs::read(self.folder.path(file)).ok()?),
            What::Saved { file, words: true, .. } => Content::Text(std::fs::read_to_string(self.folder.path(file)).ok()?),
            What::Saved { file, name, words: false } => Content::Files(vec![self.folder.named(file, name)?]),
            What::Came { files } => Content::Files(self.given(files)?),
        })
    }

    /// Saves the shelf, and then has the files go that nothing on it keeps any more: never before, else what is on it as
    /// it was last saved would be there without them. Whether it was saved.
    fn save(&mut self) -> bool {
        if self.unread {
            return false;
        }
        if let Err(error) = self.folder.save(&self.shelf) {
            crate::journal::note(format!("station: its shelf not saved ({error})"));
            return false;
        }
        let gone = std::mem::take(&mut self.gone);
        let kept: HashSet<&str> = self.shelf.items.iter().flat_map(|item| item.what.own_files()).collect();
        self.folder.remove(gone.iter().map(String::as_str).filter(|name| !kept.contains(name)));
        true
    }
}

/// Whether `text` is a web address alone (one, nothing round it).
pub(crate) fn is_link(text: &str) -> bool {
    (text.starts_with("https://") || text.starts_with("http://")) && text.len() > "https://".len() && !text.chars().any(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keep(test: &str, rules: Rules) -> Keep {
        let dir = crate::settings::local_dir().join(format!("keep-{test}"));
        let _ = std::fs::remove_dir_all(&dir);
        Keep::open(Folder::at(dir), rules, false)
    }

    /// A shelf that cannot be read as the station starts (another program holds it) is not taken for an empty one:
    /// nothing is taken nor written over it till it is read, and then all of it is there.
    #[test]
    fn a_shelf_that_cannot_be_read_now_is_not_written_over() {
        let dir = crate::settings::local_dir().join("keep-unread");
        let _ = std::fs::remove_dir_all(&dir);
        let mut keep = Keep::open(Folder::at(dir.clone()), Rules::default(), false);
        let id = keep.take(Content::Text("kept".into()), false, false, 1).unwrap();
        // (Something there that no system reads as a file stands for one held: it is there, and is not to be read.)
        let (shelf, aside) = (dir.join("station.json"), dir.join("aside"));
        std::fs::rename(&shelf, &aside).unwrap();
        std::fs::create_dir(&shelf).unwrap();
        let mut again = Keep::open(Folder::at(dir), Rules::default(), false);
        assert_eq!((again.read(), again.refused), (false, Some(Refused::Unread)));
        assert_eq!(again.take(Content::Text("new".into()), true, false, 2), Err(Refused::Unread));
        let device = super::super::shelf::Device { alias: "Fold".into(), fingerprint: "f".into(), kind: None };
        assert_eq!(again.words_arrived(&["sent".into()], &device, 2), Err(Refused::Unread));
        again.expire(2);
        again.tags(|shelf| assert!(shelf.new_tag("lost").is_some()));
        std::fs::remove_dir(&shelf).unwrap();
        std::fs::rename(&aside, &shelf).unwrap();
        assert!(again.read() && again.refused.is_none());
        assert_eq!(again.shelf, keep.shelf);
        again.take(Content::Text("new".into()), true, false, 3).unwrap();
        assert!(again.folder.load().unwrap().get(id).is_some());
    }

    /// `path` held by another program: nobody else opens it till this goes.
    fn held(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()
    }

    /// A shelf another program holds as Glance starts is there after, with what was put on it since.
    #[test]
    fn a_shelf_held_as_glance_starts_is_not_written_over() {
        let dir = crate::settings::local_dir().join("keep-held-1");
        let _ = std::fs::remove_dir_all(&dir);
        let id = Keep::open(Folder::at(dir.clone()), Rules::default(), false).take(Content::Text("kept".into()), false, false, 1).unwrap();
        let other = held(&dir.join("station.json"));
        let mut again = Keep::open(Folder::at(dir.clone()), Rules::default(), false);
        drop(other);
        let _ = again.take(Content::Text("new".into()), true, false, 2);
        assert!(Folder::at(dir).load().unwrap().get(id).is_some_and(|item| item.what == What::Text { text: "kept".into() }), "what was on the station is lost");
    }

    /// Room is made for what is new by what is old only once the new is in.
    #[test]
    fn what_goes_to_make_room_stays_where_the_new_cannot_be_copied() {
        let dir = crate::settings::local_dir().join("keep-held-2");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("from")).unwrap();
        let [old, big] = [("old", 6), ("big", 4)].map(|(name, long)| {
            let path = dir.join("from").join(name);
            std::fs::write(&path, vec![b'x'; long]).unwrap();
            path
        });
        let mut keep = Keep::open(Folder::at(dir.join("kept")), Rules { most_bytes: 8, ..Rules::default() }, true);
        let id = keep.take(Content::Files(vec![old]), false, false, 1).unwrap();
        let Some(What::Files { kept, .. }) = keep.shelf.get(id).map(|item| item.what.clone()) else { panic!() };
        let copy = keep.folder.path(&kept[0]);
        assert!(copy.exists());
        let other = held(&big);
        assert_eq!(keep.take(Content::Files(vec![big]), false, false, 2), Err(Refused::Unwritten));
        drop(other);
        assert!(copy.exists() && keep.shelf.get(id).is_some(), "the old copy went for one that was not made");
    }

    /// What came is said to be taken in only once the shelf is saved with it, and is not on it twice as it is given again.
    #[test]
    fn what_came_is_not_said_taken_where_the_shelf_is_not_saved() {
        let dir = crate::settings::local_dir().join("keep-held-4");
        let _ = std::fs::remove_dir_all(&dir);
        let mut keep = Keep::open(Folder::at(dir.clone()), Rules::default(), false);
        keep.take(Content::Text("mine".into()), false, false, 1).unwrap();
        let sent = [(dir.join("sent"), "a.jpg".to_string(), 3)];
        std::fs::write(&sent[0].0, "jpg").unwrap();
        let from = super::super::shelf::Device { alias: "Fold".into(), fingerprint: "f".into(), kind: None };
        let other = held(&dir.join("station.json"));
        let words = keep.words_arrived(&["sent".into()], &from, 2).is_ok();
        let files = keep.arrived("s", &sent, from.clone(), 2, true).is_ok();
        drop(other);
        let saved = Folder::at(dir).load().unwrap().items.len();
        assert_eq!((words, files), (false, false), "said to be taken in (their receipts go), {saved} saved");
        for (now, new) in [(3, 1), (4, 0)] {
            assert_eq!(keep.arrived("s", &sent, from.clone(), now, true).unwrap().len(), new);
        }
        assert_eq!(keep.shelf.items.len(), 2);
    }

    /// What was sent together, split, is each a thing of its own in the order it came, keeping its own files and the
    /// bytes of them; a part taken off goes with its files, the rest staying as they were.
    #[test]
    fn what_was_sent_together_is_split_in_its_order() {
        let mut keep = keep("split", Rules::default());
        let made: Vec<(PathBuf, String, u64)> = ["a.jpg", "b.jpg", "c.jpg", "d.jpg"]
            .iter()
            .enumerate()
            .map(|(at, name)| {
                let source = crate::settings::local_dir().join(format!("keep-split-{name}"));
                std::fs::write(&source, vec![7u8; at + 1]).unwrap();
                (source, name.to_string(), at as u64 + 1)
            })
            .collect();
        let device = super::super::shelf::Device { alias: "Fold".into(), fingerprint: "f".into(), kind: None };
        keep.arrived("s", &made, device, 10, true).unwrap();
        let id = keep.shelf.items[0].id;
        assert_eq!(keep.shelf.items[0].own_bytes, 10);
        keep.remove_part(id, 3);
        let names = |keep: &Keep| super::super::shelf::listed(&keep.shelf.items, false, super::super::shelf::Filter::All, false).every().iter().map(|item| match &item.what {
            What::Came { files } => (files.iter().map(|one| one.name.as_str()).collect::<Vec<_>>().join(","), item.own_bytes),
            _ => unreachable!(),
        }).map(|(names, bytes)| format!("{names} {bytes}")).collect::<Vec<_>>();
        assert_eq!(names(&keep), ["a.jpg,b.jpg,c.jpg 6"]);
        keep.split(id);
        assert_eq!(names(&keep), ["a.jpg 1", "b.jpg 2", "c.jpg 3"]);
        // (Each its own file given out still.)
        let given: Vec<Option<Content>> = keep.shelf.items.iter().map(|item| keep.content_of(item)).collect();
        assert!(given.iter().all(|one| matches!(one, Some(Content::Files(paths)) if paths.len() == 1 && paths[0].exists())), "{given:?}");
    }

    /// Parts chosen together, taken out at once (as when pinned or tagged), are the files chosen, each a thing of its own
    /// marked as what held them was, whatever order they were chosen in; the rest stay together.
    #[test]
    fn parts_taken_out_together_are_those_chosen() {
        let mut keep = keep("take-parts", Rules::default());
        let made: Vec<(PathBuf, String, u64)> = ["a.jpg", "b.jpg", "c.jpg", "d.jpg"]
            .iter()
            .map(|name| {
                let source = crate::settings::local_dir().join(format!("keep-take-parts-{name}"));
                std::fs::write(&source, [7u8]).unwrap();
                (source, name.to_string(), 1)
            })
            .collect();
        let device = super::super::shelf::Device { alias: "Fold".into(), fingerprint: "f".into(), kind: None };
        keep.arrived("s", &made, device, 10, true).unwrap();
        let id = keep.shelf.items[0].id;
        keep.pin(id, true, 20);
        let taken = keep.take_parts(vec![(id, 1), (id, 3), (id, 1)]);
        assert_eq!(taken.len(), 2);
        let names = |keep: &Keep, id: u64| match &keep.shelf.get(id).unwrap().what {
            What::Came { files } => files.iter().map(|one| one.name.as_str()).collect::<Vec<_>>().join(","),
            _ => unreachable!(),
        };
        let mut taken_names: Vec<String> = taken.iter().map(|id| names(&keep, *id)).collect();
        taken_names.sort();
        assert_eq!(taken_names, ["b.jpg", "d.jpg"]);
        assert_eq!(names(&keep, id), "a.jpg,c.jpg");
        assert!(taken.iter().all(|id| keep.shelf.get(*id).unwrap().pinned));
        // All of it chosen, the first is what held them, left holding it alone: it too. (It was left out, the rest
        // pinned or tagged, or taken off, without it.)
        let all = keep.take_parts(vec![(id, 0), (id, 1)]);
        assert_eq!(all.len(), 2);
        assert!(all.contains(&id));
        assert_eq!(names(&keep, id), "a.jpg");
        let other = *all.iter().find(|one| **one != id).unwrap();
        assert_eq!(names(&keep, other), "c.jpg");
        keep.remove_part(other, 0);
        assert!(keep.shelf.get(other).is_none(), "the last of it taken off");
    }

    /// One of what was sent together given by itself (dragged off its preview) is that file alone, given though another
    /// of them can no longer be.
    #[test]
    fn a_part_is_given_by_itself() {
        let mut keep = keep("part-given", Rules::default());
        let made: Vec<(PathBuf, String, u64)> = ["a.jpg", "b.jpg"]
            .iter()
            .map(|name| {
                let source = crate::settings::local_dir().join(format!("keep-part-given-{name}"));
                std::fs::write(&source, [7u8]).unwrap();
                (source, name.to_string(), 1)
            })
            .collect();
        let device = super::super::shelf::Device { alias: "Fold".into(), fingerprint: "f".into(), kind: None };
        keep.arrived("s", &made, device, 10, true).unwrap();
        let item = keep.shelf.items[0].clone();
        let What::Came { files } = &item.what else { unreachable!() };
        // (The second gone, its copy and the name it was given out by.)
        let Some(Content::Files(both)) = keep.content_of(&item) else { panic!("both given") };
        std::fs::remove_file(&both[1]).unwrap();
        std::fs::remove_file(keep.folder.path(&files[1].file)).unwrap();
        assert_eq!(keep.content_of(&item), None);
        let given = keep.part_of(&item, 0).expect("the first given");
        assert_eq!(given.file_name().unwrap(), "a.jpg");
        assert!(given.exists());
        assert_eq!(keep.part_of(&item, 2), None);
    }

    #[test]
    fn what_is_given_is_kept_as_what_it_is() {
        let mut keep = keep("kinds", Rules::default());
        keep.take(Content::Text("  https://example.com/a?b=1 \n".into()), true, false, 0).unwrap();
        keep.take(Content::Text("hello there".into()), true, false, 0).unwrap();
        keep.take(Content::Text("x".repeat(TEXT_MOST + 1)), true, false, 0).unwrap();
        keep.take(Content::Png(vec![1, 2, 3]), false, true, 0).unwrap();
        let kinds: Vec<&What> = keep.shelf.items.iter().map(|item| &item.what).collect();
        assert_eq!(kinds[0], &What::Link { url: "https://example.com/a?b=1".into() });
        assert_eq!(kinds[1], &What::Text { text: "hello there".into() });
        assert!(matches!(kinds[2], What::Saved { name, words: true, .. } if name.ends_with(".txt")));
        // (Given back as the words it was, not as a file of them.)
        assert_eq!(keep.content_of(&keep.shelf.items[2]), Some(Content::Text("x".repeat(TEXT_MOST + 1))));
        assert!(matches!(kinds[3], What::Picture { .. }));
        assert_eq!(keep.shelf.own_bytes(), (TEXT_MOST + 1 + 3) as u64);
        assert!(keep.shelf.items[3].stays_here);
        // Saved as it changed: opened again, the same.
        let again = Keep::open(Folder::at(crate::settings::local_dir().join("keep-kinds")), Rules::default(), false);
        assert_eq!(again.shelf, keep.shelf);
    }

    #[test]
    fn copied_again_stands_once_and_the_oldest_copies_go() {
        let mut keep = keep("again", Rules::default());
        keep.take(Content::Text("a".into()), true, false, 0).unwrap();
        keep.take(Content::Text("b".into()), true, false, 1).unwrap();
        keep.take(Content::Text("a".into()), true, false, 2).unwrap();
        let texts: Vec<&What> = keep.shelf.items.iter().map(|item| &item.what).collect();
        assert_eq!(texts, [&What::Text { text: "b".into() }, &What::Text { text: "a".into() }]);
        // Put by hand, it is not a copy: both stand.
        keep.take(Content::Text("a".into()), false, false, 3).unwrap();
        assert_eq!(keep.shelf.items.len(), 3);
        for at in 0..COPIED_MOST + 5 {
            keep.take(Content::Text(format!("copy {at}")), true, false, 10 + at as u64).unwrap();
        }
        assert_eq!(keep.shelf.items.iter().filter(|item| item.copied).count(), COPIED_MOST);
        assert!(keep.shelf.items.iter().any(|item| !item.copied));
    }

    /// What is copied again whose words or bytes are kept in a file of the station's own stands once too, pinned or not:
    /// words too long for the shelf, a picture, a file that had no path, a file kept as a copy (as it is now: changed
    /// since, it is another).
    #[test]
    fn what_is_kept_in_a_file_copied_again_stands_once() {
        let dir = crate::settings::local_dir().join("keep-again-source");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        for pinned in [false, true] {
            std::fs::write(&file, b"words").unwrap();
            let mut keep = keep(if pinned { "again-kept-pinned" } else { "again-kept" }, Rules::default());
            keep.always_copy = true;
            let contents = [
                Content::Text("long ".repeat(TEXT_MOST)),
                Content::Png(vec![7; 900]),
                Content::Saved { name: "mail.eml".into(), bytes: vec![1; 40] },
                Content::Files(vec![file.clone(), dir.clone()]),
            ];
            for (at, content) in contents.iter().enumerate() {
                let at = at as u64 * 10;
                let first = keep.take(content.clone(), true, false, at).unwrap();
                keep.pin(first, pinned, at);
                let second = keep.take(content.clone(), true, true, at + 1).unwrap();
                assert_eq!(second == first, pinned);
                assert_eq!(keep.shelf.items.len() as u64, at / 10 + 1);
                let item = keep.shelf.get(second).unwrap();
                assert_eq!((item.pinned, item.added_ms, item.stays_here), (pinned, at + 1, true));
            }
            std::fs::write(&file, b"other").unwrap();
            keep.take(contents[3].clone(), true, false, 90).unwrap();
            assert_eq!(keep.shelf.items.len(), 5);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What is pinned or tagged, copied again, is not listed twice: it stays as it is, the newest now. Used from here,
    /// what is pinned is the last used, where it was before.
    #[test]
    fn what_is_pinned_copied_again_stands_once() {
        let mut keep = keep("again-pinned", Rules::default());
        let a = keep.take(Content::Text("a".into()), true, false, 0).unwrap();
        let b = keep.take(Content::Text("b".into()), true, false, 1).unwrap();
        keep.tags(|shelf| {
            let tag = shelf.new_tag("t").unwrap();
            shelf.tag(&[a], tag, true, 1);
        });
        assert_eq!(keep.take(Content::Text("a".into()), true, false, 2), Ok(a));
        let order = |keep: &Keep| keep.shelf.items.iter().map(|item| item.id).collect::<Vec<_>>();
        assert_eq!(order(&keep), [b, a]);
        let item = keep.shelf.get(a).unwrap();
        assert_eq!((item.pinned, item.tags.len(), item.added_ms, item.last_ms()), (false, 1, 2, 2));
        keep.pin(b, true, 2);
        keep.used(b, 9);
        assert_eq!((order(&keep), keep.shelf.get(b).unwrap().last_ms()), (vec![b, a], 9));
    }

    #[test]
    fn full_is_said_and_nothing_is_dropped() {
        let mut keep = keep("full", Rules { keep_days: 7, most_bytes: 10 });
        let pinned = keep.take(Content::Png(vec![0; 8]), false, false, 0).unwrap();
        keep.pin(pinned, true, 0);
        assert_eq!(keep.take(Content::Png(vec![0; 5]), false, false, 1), Err(Refused::Full));
        assert_eq!(keep.refused, Some(Refused::Full));
        assert_eq!(keep.shelf.items.len(), 1);
        keep.take(Content::Png(vec![0; 2]), false, false, 2).unwrap();
        assert_eq!(keep.refused, None);
    }

    #[test]
    fn a_file_gone_is_given_from_its_copy() {
        let dir = crate::settings::local_dir().join("keep-gone-source");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, b"words").unwrap();
        let mut keep = keep("gone", Rules::default());
        keep.always_copy = true;
        let id = keep.take(Content::Files(vec![file.clone(), dir.clone()]), false, false, 0).unwrap();
        let item = keep.shelf.get(id).unwrap().clone();
        assert_eq!(item.own_bytes, 5);
        assert_eq!(keep.content_of(&item), Some(Content::Files(vec![file.clone(), dir.clone()])));
        std::fs::remove_file(&file).unwrap();
        let Some(Content::Files(given)) = keep.content_of(&item) else { panic!("files") };
        assert_eq!(std::fs::read(&given[0]).unwrap(), b"words");
        assert_eq!(given[0].file_name().unwrap(), "a.txt", "given by the name it had");
        // Taken off: its copy goes with it.
        keep.remove(id);
        assert!(!given[0].exists());
    }

    #[test]
    fn files_not_copied_are_not_taken() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = crate::settings::local_dir().join("keep-held-source");
        std::fs::create_dir_all(&dir).unwrap();
        let (free, held) = (dir.join("free.txt"), dir.join("held.txt"));
        std::fs::write(&free, b"free").unwrap();
        std::fs::write(&held, b"held").unwrap();
        let mut keep = keep("held", Rules::default());
        keep.always_copy = true;
        // (Held by another program that lets none read it.)
        let holding = std::fs::OpenOptions::new().read(true).share_mode(0).open(&held).unwrap();
        assert_eq!(keep.take(Content::Files(vec![free.clone(), held.clone()]), false, false, 0), Err(Refused::Unwritten));
        assert_eq!(keep.refused, Some(Refused::Unwritten));
        assert!(keep.shelf.items.is_empty());
        let left = std::fs::read_dir(crate::settings::local_dir().join("keep-held")).map_or(0, |dir| dir.filter(|entry| entry.as_ref().unwrap().file_name() != "station.json").count());
        assert_eq!(left, 0, "the copy made before is not left behind");
        drop(holding);
        keep.take(Content::Files(vec![free, held]), false, false, 1).unwrap();
        assert_eq!(keep.refused, None);
    }

    #[test]
    fn what_is_kept_says_where_it_came_from() {
        let dir = crate::settings::local_dir().join("keep-zone-source");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.docx");
        std::fs::write(&file, b"words").unwrap();
        let zone = b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/a.docx\r\n";
        std::fs::write(stream_of(&file), zone).unwrap();
        let plain = dir.join("b.txt");
        std::fs::write(&plain, b"mine").unwrap();
        let mut keep = keep("zone", Rules::default());
        keep.always_copy = true;
        let id = keep.take(Content::Files(vec![file, plain]), false, false, 0).unwrap();
        let What::Files { kept, .. } = &keep.shelf.get(id).unwrap().what else { panic!("files") };
        assert_eq!(std::fs::read(stream_of(&keep.folder.path(&kept[0]))).unwrap(), zone);
        assert!(std::fs::read(stream_of(&keep.folder.path(&kept[1]))).is_err(), "none where its file had none");
        // Given by a program with no path: as from the Internet.
        let id = keep.take(Content::Saved { name: "a.xlsm".into(), bytes: b"cells".to_vec() }, false, false, 1).unwrap();
        let What::Saved { file, .. } = &keep.shelf.get(id).unwrap().what else { panic!("saved") };
        assert_eq!(std::fs::read(stream_of(&keep.folder.path(file))).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");
    }

    #[test]
    fn a_file_given_with_no_path_goes_by_its_name() {
        let mut keep = keep("named", Rules::default());
        let id = keep.take(Content::Saved { name: "config.json".into(), bytes: b"{}".to_vec() }, false, false, 0).unwrap();
        let item = keep.shelf.get(id).unwrap().clone();
        let Some(Content::Files(given)) = keep.content_of(&item) else { panic!("files") };
        assert_eq!(given[0].file_name().unwrap(), "config.json");
        assert_eq!(std::fs::read(&given[0]).unwrap(), b"{}");
        assert_eq!(keep.content_of(&item), Some(Content::Files(given.clone())), "given again as it was");
        // A name that names a device: as Glance named it.
        let id = keep.take(Content::Saved { name: "CON.txt".into(), bytes: b"x".to_vec() }, false, false, 1).unwrap();
        let What::Saved { file, .. } = &keep.shelf.get(id).unwrap().what else { panic!("saved") };
        assert_eq!(keep.content_of(&keep.shelf.get(id).unwrap().clone()), Some(Content::Files(vec![keep.folder.path(file)])));
        keep.remove(item.id);
        assert!(!given[0].exists() && !given[0].parent().unwrap().exists());
    }

    /// A folder for files sent in a test, where it really is (as the helper's inbox is reached: see
    /// `nearby::helper_folder`).
    fn inbox(test: &str) -> PathBuf {
        std::fs::create_dir_all(crate::settings::local_dir()).unwrap();
        let dir = crate::nearby::real(&crate::settings::local_dir()).unwrap();
        let inbox = dir.join(format!("inbox-{test}"));
        let _ = std::fs::remove_dir_all(&inbox);
        std::fs::create_dir_all(&inbox).unwrap();
        inbox
    }

    fn device(fingerprint: &str) -> super::super::shelf::Device {
        super::super::shelf::Device { alias: "Z Fold".into(), kind: Some("mobile".into()), fingerprint: fingerprint.into() }
    }

    /// Files sent are moved in under Glance's names, given by the names they were sent by, and what one device sends
    /// within a minute joins what it sent before.
    #[test]
    fn files_sent_are_moved_in_and_join_within_a_minute() {
        let inbox = inbox("join");
        std::fs::write(inbox.join("a1.jpg"), b"one").unwrap();
        std::fs::write(inbox.join("b2.png"), b"two!").unwrap();
        let mut keep = keep("arrived", Rules::default());
        let taken = keep.arrived("s1", &[(inbox.join("a1.jpg"), "照片.jpg".into(), 3)], device("AB"), 1_000, true).unwrap();
        assert_eq!(taken.len(), 1);
        assert!(!inbox.join("a1.jpg").exists(), "moved, not copied");
        keep.arrived("s2", &[(inbox.join("b2.png"), "截图.png".into(), 4)], device("AB"), 30_000, true).unwrap();
        assert_eq!(keep.shelf.items.len(), 1);
        let item = keep.shelf.items[0].clone();
        assert_eq!((item.own_bytes, item.added_ms, item.from.as_ref().map(|from| from.alias.as_str())), (7, 30_000, Some("Z Fold")));
        let Some(Content::Files(given)) = keep.content_of(&item) else { panic!("files") };
        assert_eq!(given.iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>(), ["照片.jpg", "截图.png"]);
        assert_eq!(std::fs::read(&given[1]).unwrap(), b"two!");
        // Later, or from another device: on its own.
        std::fs::write(inbox.join("c3.jpg"), b"3").unwrap();
        keep.arrived("s3", &[(inbox.join("c3.jpg"), "c.jpg".into(), 1)], device("AB"), 30_000 + super::super::shelf::TOGETHER_MS + 1, true).unwrap();
        std::fs::write(inbox.join("d4.jpg"), b"4").unwrap();
        keep.arrived("s4", &[(inbox.join("d4.jpg"), "d.jpg".into(), 1)], device("CD"), 30_000 + super::super::shelf::TOGETHER_MS + 2, true).unwrap();
        assert_eq!(keep.shelf.items.len(), 3);
        // Fetched from a paired PC: on its own, however soon after what that PC sent.
        std::fs::write(inbox.join("e5.jpg"), b"5").unwrap();
        keep.arrived("s5", &[(inbox.join("e5.jpg"), "e.jpg".into(), 1)], device("CD"), 30_000 + super::super::shelf::TOGETHER_MS + 3, false).unwrap();
        assert_eq!(keep.shelf.items.len(), 4);
        let fetched = keep.shelf.items.last().unwrap().id;
        // And what that PC sends just after does not join it (opened as it is taken in, it would open that too).
        std::fs::write(inbox.join("f6.jpg"), b"6").unwrap();
        keep.arrived("s6", &[(inbox.join("f6.jpg"), "f.jpg".into(), 1)], device("CD"), 30_000 + super::super::shelf::TOGETHER_MS + 4, true).unwrap();
        assert!(matches!(&keep.shelf.get(fetched).unwrap().what, super::super::shelf::What::Came { files } if files.len() == 1));
        // Taken off: its files go.
        keep.remove(item.id);
        assert!(!given[1].exists());
    }

    /// A folder sent is one thing on the station, given out as that folder, its files each in its place in it (the
    /// same files, not copies), beside a file sent by itself; taken off, the folder goes with its files.
    #[test]
    fn a_folder_sent_is_given_out_as_that_folder() {
        let inbox = inbox("folder");
        for (name, bytes) in [("a.pdf", &b"quote"[..]), ("b.dwg", b"front"), ("c.dwg", b"side"), ("d.txt", b"alone")] {
            std::fs::write(inbox.join(name), bytes).unwrap();
        }
        let mut keep = keep("arrived-folder", Rules::default());
        let sent = [
            (inbox.join("a.pdf"), "报价资料/报价单 v3.pdf".to_string(), 5),
            (inbox.join("b.dwg"), "报价资料/图纸/外壳正视图.dwg".to_string(), 5),
            (inbox.join("d.txt"), "说明.txt".to_string(), 5),
            (inbox.join("c.dwg"), "报价资料/图纸/外壳侧视图.dwg".to_string(), 4),
        ];
        keep.arrived("s1", &sent, device("AB"), 1_000, true).unwrap();
        let item = keep.shelf.items[0].clone();
        let What::Came { files } = &item.what else { panic!("came") };
        assert_eq!(super::super::shelf::entries(files).len(), 2, "the folder, and the file by itself");
        let Some(Content::Files(given)) = keep.content_of(&item) else { panic!("files") };
        assert_eq!(given.len(), 2);
        assert!(given[0].is_dir() && given[0].ends_with("报价资料"));
        assert_eq!(std::fs::read(given[0].join("报价单 v3.pdf")).unwrap(), b"quote");
        assert_eq!(std::fs::read(given[0].join("图纸").join("外壳正视图.dwg")).unwrap(), b"front");
        assert_eq!(std::fs::read(given[0].join("图纸").join("外壳侧视图.dwg")).unwrap(), b"side");
        assert_eq!(given[1].file_name().unwrap(), "说明.txt");
        // Each file where it is given out: in its folder, or by itself.
        let each = keep.given_each(files);
        assert_eq!(each[1].as_deref(), Some(given[0].join("图纸").join("外壳正视图.dwg").as_path()));
        assert_eq!(each[2].as_deref(), Some(given[1].as_path()));
        // Given out again: the same.
        assert_eq!(keep.content_of(&item), Some(Content::Files(given.clone())));
        keep.remove(item.id);
        assert!(!given[0].exists() && !given[1].exists());
    }

    /// A sending taken in again (its receipt not taken away before Glance ended) finds what it moved in already, and
    /// puts it on the shelf; a file not there is passed over.
    #[test]
    fn a_sending_taken_in_again_finds_what_was_moved() {
        let inbox = inbox("again");
        std::fs::write(inbox.join("a1.jpg"), b"one").unwrap();
        let mut keep = keep("arrived-again", Rules::default());
        let name = Folder::arrived_name("s1", 0, "jpg");
        keep.folder.adopt(&inbox.join("a1.jpg"), &name).unwrap();
        let files = [(inbox.join("a1.jpg"), "a.jpg".to_string(), 3), (inbox.join("gone.jpg"), "gone.jpg".to_string(), 9)];
        let taken = keep.arrived("s1", &files, device("AB"), 0, true).unwrap();
        assert_eq!(taken.iter().map(|(arrived, size)| (arrived.file.as_str(), *size)).collect::<Vec<_>>(), [(name.as_str(), 3)]);
        assert_eq!(keep.shelf.own_bytes(), 3);
    }

    /// A file is moved in only as it is, where it was said to be: not one of two names, nor one reached through a
    /// link to another folder.
    #[test]
    fn only_a_plain_file_where_it_was_said_to_be_is_moved_in() {
        let inbox = inbox("plain");
        let folder = Folder::at(crate::settings::local_dir().join("station-plain"));
        std::fs::write(inbox.join("two.jpg"), b"x").unwrap();
        std::fs::hard_link(inbox.join("two.jpg"), inbox.join("other.jpg")).unwrap();
        let refused = folder.adopt(&inbox.join("two.jpg"), "n1-0.jpg").unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidData);
        assert!(inbox.join("two.jpg").exists(), "left where it was");
        // Through a junction to a folder elsewhere.
        let elsewhere = inbox.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("c.jpg"), b"c").unwrap();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(inbox.join("through")).arg(&elsewhere).output().unwrap();
        assert!(made.status.success());
        let refused = folder.adopt(&inbox.join("through").join("c.jpg"), "n1-1.jpg").unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidData);
        assert!(elsewhere.join("c.jpg").exists());
        // A folder is no file.
        assert_eq!(folder.adopt(&elsewhere, "n1-2").unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        // As it is: moved.
        std::fs::write(inbox.join("plain.jpg"), b"p").unwrap();
        assert_eq!(folder.adopt(&inbox.join("plain.jpg"), "n1-3.jpg").unwrap(), 1);
        assert_eq!(std::fs::read(folder.path("n1-3.jpg")).unwrap(), b"p");
    }

    /// Files sent go to the folder chosen for them under the names they came with (a name there taken, numbered; a
    /// folder sent made as a folder of its own), the shelf pointing at them: taken off it, they stay. What the same
    /// device sends within a minute joins it. To another drive, they are copied there, marked as from the Internet.
    #[test]
    fn files_sent_go_to_the_folder_chosen() {
        let inbox = crate::settings::local_dir().join("keep-into-inbox");
        let _ = std::fs::remove_dir_all(&inbox);
        std::fs::create_dir_all(&inbox).unwrap();
        // (The folder chosen on this test's drive, then on the build's: another drive where the build is on one.)
        let elsewhere = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("keep-into-{}", std::process::id()));
        for chosen in [crate::settings::local_dir().join("keep-into-chosen"), elsewhere] {
            let _ = std::fs::remove_dir_all(&chosen);
            std::fs::create_dir_all(chosen.join("Trip")).unwrap();
            std::fs::write(chosen.join("照片.jpg"), b"mine").unwrap();
            let mut sent = Vec::new();
            for (at, name, bytes) in [("1", "照片.jpg", &b"one"[..]), ("2", "Trip/day1/a.jpg", b"two"), ("3", "Trip/b.jpg", b"three")] {
                std::fs::write(inbox.join(at), bytes).unwrap();
                // (Marked as the helper marks what it takes in.)
                std::fs::write(stream_of(&inbox.join(at)), b"[ZoneTransfer]
ZoneId=3
").unwrap();
                sent.push((inbox.join(at), name.to_string(), bytes.len() as u64));
            }
            let mut keep = keep("into", Rules::default());
            let taken = keep.arrived_into(&chosen, &sent, device("AB"), 1_000).unwrap();
            let numbered = chosen.join("照片 (1).jpg");
            let folder = chosen.join("Trip (1)");
            assert_eq!(taken, [(numbered.clone(), 3), (folder.join("day1").join("a.jpg"), 3), (folder.join("b.jpg"), 5)]);
            assert_eq!(std::fs::read(chosen.join("照片.jpg")).unwrap(), b"mine", "what was there is left as it was");
            assert_eq!(std::fs::read(&numbered).unwrap(), b"one");
            assert!(!inbox.join("1").exists(), "moved, not copied");
            assert!(std::fs::read_to_string(stream_of(&numbered)).unwrap().contains("ZoneId=3"));
            let item = keep.shelf.items[0].clone();
            assert_eq!(item.what, What::Files { paths: vec![numbered.clone(), folder.clone()], kept: Vec::new() });
            assert_eq!((item.own_bytes, item.from.as_ref().map(|from| from.fingerprint.as_str())), (0, Some("AB")));
            // Sent again within a minute: with it.
            std::fs::write(inbox.join("4"), b"four").unwrap();
            keep.arrived_into(&chosen, &[(inbox.join("4"), "照片.jpg".into(), 4)], device("AB"), 30_000).unwrap();
            assert_eq!(keep.shelf.items.len(), 1);
            let What::Files { paths, .. } = &keep.shelf.items[0].what else { panic!("files") };
            assert_eq!(paths.last(), Some(&chosen.join("照片 (2).jpg")));
            // Taken off: the files stay.
            keep.remove(item.id);
            assert!(numbered.exists() && folder.join("b.jpg").exists());
            // Taken in again (moved before): nothing more.
            assert_eq!(keep.arrived_into(&chosen, &sent, device("AB"), 40_000).unwrap(), []);
            let _ = std::fs::remove_dir_all(&chosen);
        }
    }

    /// While what is sent goes to a folder chosen, as much may be sent as its drive has free, short of a gigabyte.
    #[test]
    fn a_folder_chosen_offers_its_drive() {
        let mut keep = keep("into-room", Rules::default());
        assert_eq!(keep.room_offered(), keep.shelf.room(keep.rules));
        let chosen = crate::settings::local_dir().join("keep-into-room-chosen");
        keep.nearby_folder = Some(chosen.join("not made yet"));
        std::fs::create_dir_all(&chosen).unwrap();
        // (The drive's free space read just after: other programs write to it and free room on it meanwhile, by as
        // much as a few megabytes in a moment.)
        let offered = keep.room_offered();
        let room = super::super::folder::free_space(&chosen).unwrap().saturating_sub(ROOM_LEFT);
        assert!(offered.abs_diff(room) <= 64 << 20, "{offered} offered, {room} free short of what is left");
    }

    fn stream_of(path: &std::path::Path) -> PathBuf {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        PathBuf::from(stream)
    }
}
