//! The notes' folder: a note a Markdown file each, readable without
//! Glance and synced as the user syncs the folder. What Glance keeps of them besides their words (each one's colour)
//! is in a file of its own beside them (`.glance-notes.json`), so the notes stay plain Markdown.
//!
//! - Read and written whole; written to a file beside it first, which then takes its place (a power cut leaves the old
//!   or the new, never half of one).
//! - Each note as it was last read or written (its length, when it was written, a digest of its bytes): one changed
//!   outside since is never written over. Its words from outside stay where they are, and what was written here goes
//!   to a copy beside it, named as a conflict's copy, so nothing is lost. The file a write takes the place of is kept
//!   till it is seen to be the one read: one changed outside in the moment between is put back.
//! - Read as their bytes say they are written (UTF-8, UTF-16 by its mark, or the system's code page); written in
//!   UTF-8. One whose words could not all be read is never written over (what was written here goes apart).
//! - Taken away to the Recycle Bin, not deleted (where a folder has none, Windows asks first).

use serde::{Deserialize, Serialize};
use std::collections::hash_map::RandomState;
use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};

/// A note's colour, as its card shows it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Colour {
    #[default]
    Blue,
    Yellow,
    Green,
    Pink,
    Purple,
    Grey,
}

impl Colour {
    pub const ALL: [Colour; 6] = [Colour::Blue, Colour::Yellow, Colour::Green, Colour::Pink, Colour::Purple, Colour::Grey];
}

/// A note's file as it was last read or written: how long, when written (ms since 1970), and a digest of its bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Stamp {
    pub bytes: u64,
    pub written_ms: u64,
    pub digest: u64,
}

impl Stamp {
    /// Whether it is of the same bytes as `other` (whenever written).
    pub fn same(&self, other: &Stamp) -> bool {
        self.bytes == other.bytes && self.digest == other.digest
    }

    fn of(bytes: &[u8], written_ms: u64) -> Stamp {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        Stamp { bytes: bytes.len() as u64, written_ms, digest: hasher.finish() }
    }
}

/// A note: its file's name in the folder, its words (Markdown, as the file holds them), its colour, and its file as
/// last read or written.
#[derive(Clone, PartialEq, Debug)]
pub struct Note {
    pub name: String,
    pub text: String,
    pub colour: Colour,
    pub stamp: Stamp,
}

impl Note {
    /// Its title: its first line with words, as it reads (its Markdown's marks off: see `markdown::plain_lines`).
    pub fn title(&self) -> String {
        super::markdown::plain_lines(&self.text).into_iter().next().unwrap_or_default()
    }
}

/// What Glance keeps of the notes besides their words: each one's colour, by its file's name.
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    colours: BTreeMap<String, Colour>,
}

const KEPT: &str = ".glance-notes.json";

/// What became of a note written.
#[derive(Clone, PartialEq, Debug)]
pub enum Written {
    /// Written in its place (its file as it is now).
    Done(Stamp),
    /// Its file had been changed outside since it was read (or deleted): left as it was, and what was written here
    /// put in a copy beside it, by this name (and that copy's file as written).
    Apart(String, Stamp),
}

/// The notes' folder, and what a conflict's copy of a note is called after its name (see `Written::Apart`).
pub struct Folder {
    pub path: PathBuf,
    pub apart: &'static str,
}

/// `text`, of the file `name`, which could not be kept where it is, put in the folder `aside` by a name of its own, never
/// over another: where, and how that went.
pub fn put_aside(aside: &Path, name: &str, text: &str) -> (PathBuf, std::io::Result<()>) {
    use std::io::Write;
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, "md"));
    let now = crate::station::now_ms();
    let mut more = 1;
    loop {
        let path = aside.join(if more == 1 { format!("{stem} {now}.{extension}") } else { format!("{stem} {now} {more}.{extension}") });
        let put = std::fs::create_dir_all(aside).and_then(|()| std::fs::File::create_new(&path)).and_then(|mut file| file.write_all(text.as_bytes()).and_then(|()| file.sync_all()));
        match put {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => more += 1,
            put => return (path, put),
        }
    }
}

/// What was read of the folder.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Found {
    /// The notes in it, the last written first. One that cannot be read now (another program holds it) is as it was read last.
    pub notes: Vec<Note>,
    /// The files in it that could not be read, those never read before among them, which no note is shown for.
    pub unread: Vec<String>,
    /// Whether the folder is there. None: it cannot be told now, and its notes are those read last.
    pub there: Option<bool>,
}

impl Found {
    /// Whether all that is there was read: else it is to be read again in a moment, for nothing tells of a file let go of.
    pub fn is_whole(&self) -> bool {
        self.there.is_some() && self.unread.is_empty()
    }
}

/// How much of a note's name is in that of a file of Glance's own beside it, at most (UTF-16 units: see `Folder::hidden_of`).
const NAME_MOST: usize = 210;

/// A file of Glance's own a save left in the folder (see `Folder::hidden_of`): its name, the note's as it is there, the
/// number of the save (none: of a version before 0.5.13), what it is for, and when it was last written.
struct Left {
    file: String,
    name: String,
    own: Option<String>,
    what: String,
    at: Option<std::time::SystemTime>,
}

impl Left {
    fn of(file: &str, entry: &std::fs::DirEntry) -> Option<Left> {
        let (name, what) = file.strip_prefix('.')?.rsplit_once(".glance-")?;
        // (Those before gave the second of one name a number after it.)
        let what = what.split_once('.').map_or(what, |(what, _)| what);
        if !matches!(what, "was" | "writing" | "taken" | "apart") {
            return None;
        }
        let numbered = name.rsplit_once('.').filter(|(_, own)| own.len() == 16 && own.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let (name, own) = numbered.map_or((name, None), |(name, own)| (name, Some(own.to_string())));
        let left = Left { file: file.into(), name: name.into(), own, what: what.into(), at: entry.metadata().and_then(|meta| meta.modified()).ok() };
        // (Of a note or a calendar, or a name cut: not what the notes are kept with, see `KEPT`.)
        (left.whole() || name.encode_utf16().count() + 1 >= NAME_MOST).then_some(left)
    }

    /// Whether its name is all of the note's (a long one is cut, see `Folder::hidden_of`).
    fn whole(&self) -> bool {
        Path::new(&self.name).extension().is_some_and(|extension| ["md", "ics"].iter().any(|known| extension.eq_ignore_ascii_case(known)))
    }

    /// The note's name: of one cut, what is left of it.
    fn note(&self) -> String {
        if self.whole() { self.name.clone() } else { format!("{}.md", self.name) }
    }

    /// Whether the note is among the files `seen` (of one cut, any whose name begins so).
    fn has_place(&self, seen: &[String]) -> bool {
        let name = self.name.to_lowercase();
        seen.iter().map(|seen| seen.to_lowercase()).any(|seen| if self.whole() { seen == name } else { seen.starts_with(&name) })
    }
}

impl Folder {
    /// The notes in it, the last written first.
    #[cfg(test)]
    pub fn notes(&self) -> Vec<Note> {
        self.found(&[]).notes
    }

    /// What is in it now, `last` its notes as they were read last.
    pub fn found(&self, last: &[Note]) -> Found {
        let listed = match std::fs::read_dir(&self.path).and_then(|entries| entries.collect::<std::io::Result<Vec<_>>>()) {
            Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => return Found { there: Some(false), ..Found::default() },
            Err(_) => return Found { notes: last.to_vec(), ..Found::default() },
            Ok(listed) => listed,
        };
        let kept = self.kept();
        let mut found = Found { there: Some(true), ..Found::default() };
        for entry in listed {
            if !entry.path().extension().is_some_and(|extension| extension.eq_ignore_ascii_case("md")) || !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            match self.read(&name) {
                Ok((text, stamp)) => {
                    let colour = kept.colours.get(&name).copied().unwrap_or_default();
                    found.notes.push(Note { name, text, colour, stamp });
                }
                // (Gone since it was listed.)
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    found.notes.extend(last.iter().find(|note| note.name == name).cloned());
                    found.unread.push(name);
                }
            }
        }
        found.notes.sort_by(|a, b| b.stamp.written_ms.cmp(&a.stamp.written_ms).then_with(|| a.name.cmp(&b.name)));
        found
    }

    /// The note `name`'s words and its file as it is now.
    pub fn read(&self, name: &str) -> std::io::Result<(String, Stamp)> {
        let path = self.path.join(name);
        let bytes = std::fs::read(&path)?;
        let written = written_ms(&path).ok_or(std::io::ErrorKind::NotFound)?;
        Ok((decoded(&bytes).0, Stamp::of(&bytes, written)))
    }

    /// What saves cut short (by a power cut, or Glance ended) left hidden in the folder, put where it is seen. A note whose
    /// file was moved aside for one, its place empty, is there again as it was. Then what was being written, or put apart:
    /// let go of where a file there has the same words, else it is the note where there is none, or a conflict's copy
    /// beside it. (What a save that was done left of the words before it says nothing: a note deleted since stays so.)
    /// Whether all of it could be, else it is to be tried again, and the conflicts' copies made.
    pub fn put_back_cut_short(&self) -> (bool, Vec<String>) {
        let entries = match std::fs::read_dir(&self.path) {
            Ok(entries) => entries,
            Err(error) => return (error.kind() == std::io::ErrorKind::NotFound, Vec::new()),
        };
        let (mut left, mut seen): (Vec<Left>, Vec<String>) = (Vec::new(), Vec::new());
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            match Left::of(&name, &entry) {
                Some(one) => left.push(one),
                None if !name.starts_with('.') => seen.push(name),
                None => {}
            }
        }
        let (mut all, mut copies) = (true, Vec::new());
        // (The last kept first: of a version that left several, that is the note as it was.)
        left.sort_by_key(|one| std::cmp::Reverse(one.at));
        for was in left.iter().filter(|one| one.what == "was") {
            // (Of the same save, as its number says. Versions before 0.5.13 gave none, and wrote each save by one name.)
            let cut = left.iter().any(|one| one.name == was.name && (one.what == "taken" || (one.what == "writing" && one.own == was.own)));
            if cut && !was.has_place(&seen) {
                let name = was.note();
                match crate::os::move_new(&self.path.join(&was.file), &self.path.join(&name)) {
                    Ok(()) => {
                        crate::journal::note(format!("notes: a save of {name} was cut short; it is as it was before it"));
                        seen.push(name);
                    }
                    Err(error) => {
                        crate::journal::note(format!("notes: a save of {name} was cut short, and it cannot be put back now ({error})"));
                        all = false;
                    }
                }
            }
        }
        for one in left.iter().filter(|one| one.what != "was") {
            // (Its note is to be put back first: what this is of is told by it.)
            if !one.has_place(&seen) && left.iter().any(|was| was.what == "was" && was.name == one.name && (one.what == "taken" || was.own == one.own)) {
                continue;
            }
            let file = self.path.join(&one.file);
            let words = match std::fs::read(&file) {
                Ok(words) => words,
                Err(error) => {
                    all &= error.kind() == std::io::ErrorKind::NotFound;
                    continue;
                }
            };
            // (Never on the disk whole, by a version that did not see to it: no words of anyone's.)
            if words.is_empty() || words.contains(&0) {
                continue;
            }
            if seen.iter().any(|name| std::fs::read(self.path.join(name)).is_ok_and(|there| there == words)) {
                let _ = std::fs::remove_file(&file);
                continue;
            }
            let name = one.note();
            let put = if one.has_place(&seen) { self.put_new_named(&self.apart_name(&name), &file).inspect(|copy| copies.push(copy.clone())) } else { self.put_new_named(&name, &file) };
            match put {
                Ok(name) => {
                    crate::journal::note(format!("notes: what a save cut short was writing is there as {name}"));
                    seen.push(name);
                }
                Err(error) => all &= error.kind() == std::io::ErrorKind::NotFound,
            }
        }
        (all, copies)
    }

    /// The note `name`'s file as it is now, if it is there.
    #[cfg(test)]
    pub fn stamp(&self, name: &str) -> Option<Stamp> {
        let path = self.path.join(name);
        Some(Stamp::of(&std::fs::read(&path).ok()?, written_ms(&path)?))
    }

    /// `text` written as the note `name`, its file having been `was` as last read or written here (none: a note new
    /// here, whose file must not be there yet): in its place, unless it was changed outside since (see `Written`).
    pub fn write(&self, name: &str, text: &str, was: Option<Stamp>) -> std::io::Result<Written> {
        std::fs::create_dir_all(&self.path)?;
        // (There and not to be read now, whether it was changed is not known: written later.)
        let now = match std::fs::read(self.path.join(name)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            read => Some(read?),
        };
        let changed_outside = match (was, &now) {
            // (One whose words were not all read: never written over.)
            (Some(was), Some(now)) => !was.same(&Stamp::of(now, 0)) || !decoded(now).1,
            // A note new here whose name was taken meanwhile; or one deleted outside since (not made again where it
            // was, as if it had never been deleted: what was written here kept apart).
            (None, Some(_)) | (Some(_), None) => true,
            (None, None) => false,
        };
        if changed_outside {
            return self.apart(name, text);
        }
        self.put(name, text, was)
    }

    /// `text` put in the place of the note `name`, its file having been `was` as last read or written (none: a note
    /// new here): written beside it first, then taking its place, the file it took the place of kept till it is seen
    /// to be `was` (a file changed outside in the moment between put back, and what was written here put apart; a new
    /// note never put over a file that took its name).
    fn put(&self, name: &str, text: &str, was: Option<Stamp>) -> std::io::Result<Written> {
        let path = self.path.join(name);
        let bytes = text.as_bytes();
        let own = RandomState::new().build_hasher().finish();
        let beside = self.written_at(self.hidden_of(name, "writing", own), bytes)?;
        let placed = match was {
            None => crate::os::move_new(&beside, &path),
            Some(was) => {
                // (Kept under a name of its own each time: one left by a save cut short, never looked at, is never
                // written over or taken away by the next.)
                let displaced = self.hidden_of(name, "was", own);
                match put_over(&beside, &path, &displaced) {
                    Ok(()) => {
                        let as_read = std::fs::read(&displaced).is_ok_and(|displaced| was.same(&Stamp::of(&displaced, 0)));
                        if !as_read {
                            return self.put_back(name, text, &displaced);
                        }
                        let _ = std::fs::remove_file(&displaced);
                        Ok(())
                    }
                    // (Its file moved to where it is kept, and this not put in its place: put back where it was. Another put
                    // there meanwhile stays, and it goes to a conflict's copy unless it is the one read, which both follow.)
                    Err(error) => {
                        let back = crate::os::move_new(&displaced, &path).map_err(|error| error.kind());
                        // (Nor to be put back now, both stay beside its place, and are made one again as the folder is next
                        // begun to be read: see `put_back_cut_short`. What is written here is written again.)
                        if back.is_err_and(|kind| !matches!(kind, std::io::ErrorKind::NotFound | std::io::ErrorKind::AlreadyExists)) {
                            return Err(error);
                        }
                        if back == Err(std::io::ErrorKind::AlreadyExists) {
                            if std::fs::read(&displaced).is_ok_and(|kept| was.same(&Stamp::of(&kept, 0))) {
                                std::fs::remove_file(&displaced)?;
                            } else {
                                self.put_new_named(&self.apart_name(name), &displaced)?;
                            }
                        }
                        Err(error)
                    }
                }
            }
        };
        match placed {
            // (As written here: its digest of the bytes written, not of a file read again after, which another may
            // have written meanwhile.)
            Ok(()) => Ok(Written::Done(Stamp::of(bytes, written_ms(&path).unwrap_or_default()))),
            Err(error) => {
                self.not_placed(name, &beside, bytes)?;
                match error.kind() {
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotFound => self.apart(name, text),
                    _ => Err(error),
                }
            }
        }
    }

    /// The file at `beside`, written as `bytes` for the note `name` and not put in its place, gone again. Another there in
    /// its stead is the one that was in the note's place (see `put_over`), and is put back there, or, that place
    /// taken, in a conflict's copy.
    fn not_placed(&self, name: &str, beside: &Path, bytes: &[u8]) -> std::io::Result<()> {
        match std::fs::read(beside) {
            Ok(now) if now == bytes => _ = std::fs::remove_file(beside),
            Ok(_) => {
                if crate::os::move_new(beside, &self.path.join(name)).is_err() {
                    self.put_new_named(&self.apart_name(name), beside)?;
                }
            }
            // (Gone, or not to be read now, when it is not known whose it is: left.)
            Err(_) => {}
        }
        Ok(())
    }

    /// `text` put in the place of the note `name` just now, and the file it took the place of (kept at `displaced`)
    /// found changed outside meanwhile: what was written here put apart, and that file put back in its place, never
    /// over another (one written there meanwhile stays, and it is kept apart too).
    fn put_back(&self, name: &str, text: &str, displaced: &Path) -> std::io::Result<Written> {
        let path = self.path.join(name);
        let written = self.apart(name, text)?;
        // In its place still what was written here, kept apart now: taken away; anything else there is another's, and
        // stays. Moved aside first, in one move, and looked at where no one else writes: looked at in its place and
        // then taken away by its name, a file written there in between was taken away in its stead.
        let taken = self.hidden(name, "taken");
        if crate::os::move_new(&path, &taken).is_ok() {
            if std::fs::read(&taken).is_ok_and(|now| now == text.as_bytes()) {
                std::fs::remove_file(&taken)?;
            } else if crate::os::move_new(&taken, &path).is_err() {
                // (Another's, and yet another written in its place meanwhile: kept beside it, never over it.)
                self.put_new_named(&self.apart_name(name), &taken)?;
            }
        }
        if crate::os::move_new(displaced, &path).is_err() {
            self.put_new_named(&self.apart_name(name), displaced)?;
        }
        Ok(written)
    }

    /// What was written here as the note `name` put in a conflict's copy beside it (never over another file).
    fn apart(&self, name: &str, text: &str) -> std::io::Result<Written> {
        let beside = self.beside(name, "apart", text.as_bytes())?;
        let apart = self.put_new_named(&self.apart_name(name), &beside).inspect_err(|_| {
            let _ = std::fs::remove_file(&beside);
        })?;
        let written = written_ms(&self.path.join(&apart)).unwrap_or_default();
        // (In the colour of the note it is kept apart from.)
        if let Ok(mut kept) = self.to_change() {
            if let Some(colour) = kept.colours.get(name).copied() {
                kept.colours.insert(apart.clone(), colour);
                let _ = self.keep(&kept);
            }
        }
        Ok(Written::Apart(apart, Stamp::of(text.as_bytes(), written)))
    }

    /// What a conflict's copy of the file `name` is called: its stem, then the words saying so, then its extension.
    fn apart_name(&self, name: &str) -> String {
        let path = Path::new(name);
        let stem = path.file_stem().map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
        match path.extension() {
            Some(extension) => format!("{stem}{}.{}", self.apart, extension.to_string_lossy()),
            None => format!("{stem}{}", self.apart),
        }
    }

    /// The file at `from` given `name`, or that with a number after its stem, a name no file has (taken by another
    /// meanwhile: the next); the name it was given.
    fn put_new_named(&self, name: &str, from: &Path) -> std::io::Result<String> {
        loop {
            let free = self.free_name(name);
            match crate::os::move_new(from, &self.path.join(&free)) {
                Ok(()) => return Ok(free),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    /// A file of Glance's own beside the note `name`, for `what`: hidden by its dot, and by a name no other has, whoever
    /// writes in the folder at the same time (Glance on another PC that shares or syncs it among them).
    fn hidden(&self, name: &str, what: &str) -> PathBuf {
        self.hidden_of(name, what, RandomState::new().build_hasher().finish())
    }

    /// The same, of the save `own`: what is written and what it takes the place of are known by it to be of one save.
    fn hidden_of(&self, name: &str, what: &str, own: u64) -> PathBuf {
        // (Of a long name its beginning, that the whole is no longer than a name may be.)
        let mut room = NAME_MOST as i32;
        let name: String = name.chars().take_while(|c| { room -= c.len_utf16() as i32; room >= 0 }).collect();
        self.path.join(format!(".{name}.{own:016x}.glance-{what}"))
    }

    /// `bytes` written beside the note `name` in a new file, to be given a name of the folder's (see `hidden`). Where it is.
    fn beside(&self, name: &str, what: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
        self.written_at(self.hidden(name, what), bytes)
    }

    fn written_at(&self, path: PathBuf, bytes: &[u8]) -> std::io::Result<PathBuf> {
        // (On the disk before it takes the note's place, which a power cut would else leave with neither's words.)
        let mut file = std::fs::File::create_new(&path)?;
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        written.inspect_err(|_| {
            let _ = std::fs::remove_file(&path);
        })?;
        Ok(path)
    }

    /// `text` in the file `name`: written beside it first, then put in its place.
    fn replace(&self, name: &str, text: &str) -> std::io::Result<()> {
        let path = self.path.join(name);
        let beside = self.beside(name, "writing", text.as_bytes())?;
        std::fs::rename(&beside, &path).inspect_err(|_| {
            let _ = std::fs::remove_file(&beside);
        })
    }

    /// A name for a new note, from its title (`title`, as a name may hold it: see `os::file_name_of`), or else from
    /// today's date (`fallback`), not taken by another file.
    pub fn name_for(&self, title: &str, fallback: &str) -> String {
        let cleaned = crate::os::file_name_of(title, 60);
        let stem = if cleaned.is_empty() { fallback.to_string() } else { cleaned };
        self.free_name(&format!("{stem}.md"))
    }

    /// `name`, or with a number after its stem where a file has it already.
    fn free_name(&self, name: &str) -> String {
        let path = Path::new(name);
        let stem = path.file_stem().map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
        let extension = path.extension().map_or_else(String::new, |extension| format!(".{}", extension.to_string_lossy()));
        let mut candidate = name.to_string();
        let mut more = 2;
        while self.path.join(&candidate).exists() {
            candidate = format!("{stem} {more}{extension}");
            more += 1;
        }
        candidate
    }

    /// The note `name`'s colour kept as `colour`. An error too where the colours kept cannot be read now: the others' would
    /// be lost.
    pub fn colour(&self, name: &str, colour: Colour) -> std::io::Result<()> {
        let mut kept = self.to_change()?;
        kept.colours.insert(name.to_string(), colour);
        self.keep(&kept)
    }

    /// The note `name` taken to the Recycle Bin (its colour forgotten); whether it was.
    pub fn take_away(&self, name: &str) -> bool {
        let taken = recycle(&self.path.join(name));
        if taken {
            if let Ok(mut kept) = self.to_change() {
                if kept.colours.remove(name).is_some() {
                    let _ = self.keep(&kept);
                }
            }
        }
        taken
    }

    /// What is kept, to be written again with a change to it.
    fn to_change(&self) -> std::io::Result<Kept> {
        Ok(crate::kept::json(&self.path.join(KEPT))?.unwrap_or_default())
    }

    /// What is kept, to be shown.
    fn kept(&self) -> Kept {
        std::fs::read(self.path.join(KEPT)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    fn keep(&self, kept: &Kept) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.path)?;
        self.replace(KEPT, &serde_json::to_string_pretty(kept).unwrap_or_default())
    }
}

/// A note's words from its file's `bytes`, as they say they are written: UTF-8 (its mark left out), UTF-32 or UTF-16
/// by its mark, else the system's code page (another editor's, saving as programs did before Unicode); and whether
/// they were read faithfully (none of the bytes lost, and no NUL in them, which the box they are written in would end
/// them at: read as near as they go, they are never written over).
pub fn decoded(bytes: &[u8]) -> (String, bool) {
    let (text, faithful) = read_as_written(bytes);
    let faithful = faithful && !text.contains('\0');
    (text, faithful)
}

fn read_as_written(bytes: &[u8]) -> (String, bool) {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return match std::str::from_utf8(rest) {
            Ok(text) => (text.to_string(), true),
            Err(_) => (String::from_utf8_lossy(rest).into_owned(), false),
        };
    }
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.chunks_exact(2).map(|pair| unit([pair[0], pair[1]])).collect();
        match String::from_utf16(&units) {
            Ok(text) => (text, rest.len() % 2 == 0),
            Err(_) => (String::from_utf16_lossy(&units), false),
        }
    };
    // (UTF-32's marks first: little-endian, its begins as UTF-16's does.)
    let utf32 = |rest: &[u8], unit: fn([u8; 4]) -> u32| {
        let read: Option<String> = rest.chunks_exact(4).map(|four| char::from_u32(unit([four[0], four[1], four[2], four[3]]))).collect();
        match read {
            Some(text) => (text, rest.len() % 4 == 0),
            None => (rest.chunks_exact(4).map(|four| char::from_u32(unit([four[0], four[1], four[2], four[3]])).unwrap_or('\u{FFFD}')).collect(), false),
        }
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE, 0x00, 0x00]) {
        return utf32(rest, u32::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0x00, 0x00, 0xFE, 0xFF]) {
        return utf32(rest, u32::from_be_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, u16::from_be_bytes);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return (text.to_string(), true);
    }
    match system_code_page(bytes) {
        Some(text) => (text, true),
        None => (String::from_utf8_lossy(bytes).into_owned(), false),
    }
}

/// `bytes` read in the system's code page for programs that are not Unicode; none where they are not written in it.
#[cfg(windows)]
fn system_code_page(bytes: &[u8]) -> Option<String> {
    use windows::Win32::Globalization::{MultiByteToWideChar, CP_ACP, MB_ERR_INVALID_CHARS};
    let length = unsafe { MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, bytes, None) };
    if length <= 0 {
        return None;
    }
    let mut units = vec![0u16; length as usize];
    let written = unsafe { MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, bytes, Some(&mut units)) };
    (written == length).then(|| String::from_utf16_lossy(&units))
}

#[cfg(not(windows))]
fn system_code_page(_: &[u8]) -> Option<String> {
    None
}

/// The file at `from` put in the place of the one at `to`, which is kept as `kept`, a name no file has (gone: `NotFound`).
/// Where it could not be, what was at `to` is there still, or is as `kept`. In two moves, each done in one step and over
/// no file: of many doing it at once one alone moves what is there, and none puts its own over another's. (`ReplaceFileW`
/// goes by the file it opened, wherever that is by then: two at once, one's words went under the other's.)
fn put_over(from: &Path, to: &Path, kept: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        // (Made when the one before it was, as its folder shows.)
        use std::os::windows::fs::FileTimesExt;
        if let Ok(created) = std::fs::metadata(to).and_then(|meta| meta.created()) {
            let _ = std::fs::File::options().write(true).open(from).and_then(|file| file.set_times(std::fs::FileTimes::new().set_created(created)));
        }
    }
    crate::os::move_new(to, kept)?;
    crate::os::move_new(from, to)
}

/// When the file at `path` was last written (ms since 1970).
fn written_ms(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64)
}

/// The file at `path` moved to the Recycle Bin; whether it was. (Where it would be deleted for good, its folder having
/// no Recycle Bin, Windows asks first: never deleted for good unasked.)
#[cfg(windows)]
fn recycle(path: &Path) -> bool {
    use windows::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW};
    // (Its path ended by two nulls, as the call reads a list of them.)
    use std::os::windows::ffi::OsStrExt;
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.extend([0, 0]);
    let mut operation = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: windows::core::PCWSTR(from.as_ptr()), fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_NOERRORUI | FOF_SILENT).0 as u16, ..Default::default() };
    unsafe { SHFileOperationW(&mut operation) == 0 && !operation.fAnyOperationsAborted.as_bool() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A note's title is its first line as it reads: a to-do's, a list's, a heading's marks off.
    #[test]
    fn a_title_reads_without_marks() {
        let title = |text: &str| Note { name: String::new(), text: text.into(), colour: Colour::Blue, stamp: Stamp::default() }.title();
        assert_eq!(title("- [ ] nihao
年后"), "nihao");
        assert_eq!(title("
## **本周**
"), "本周");
        assert_eq!(title("> 引的话"), "引的话");
    }

    fn folder(test: &str) -> Folder {
        let path = crate::test_path(&format!("notes-{test}"));
        let _ = std::fs::remove_dir_all(&path);
        Folder { path, apart: "（冲突副本）" }
    }

    /// The file at `path` there and not to be read as `work` is done: held by another program on Windows, the user not let
    /// to read it elsewhere.
    fn unread<T>(path: &Path, work: impl FnOnce() -> T) -> T {
        let file = std::fs::File::open(path).unwrap();
        #[cfg(windows)]
        file.lock().unwrap();
        #[cfg(unix)]
        let may = |mode| file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
        #[cfg(unix)]
        may(0);
        assert!(std::fs::read(path).is_err());
        let done = work();
        #[cfg(windows)]
        file.unlock().unwrap();
        #[cfg(unix)]
        may(0o600);
        done
    }

    /// The colours kept, there and not to be read as one is changed or a conflict's copy made: what is
    /// kept is not written over, and the others' colours are there after.
    #[test]
    fn colours_that_cannot_be_read_are_not_written_over() {
        let folder = folder("colours-unread");
        std::fs::create_dir_all(&folder.path).unwrap();
        folder.write("a.md", "a", None).unwrap();
        folder.colour("a.md", Colour::Green).unwrap();
        folder.colour("b.md", Colour::Pink).unwrap();
        let kept = folder.path.join(KEPT);
        let changed = unread(&kept, || {
            let changed = folder.colour("c.md", Colour::Grey);
            assert!(matches!(folder.write("a.md", "another", None).unwrap(), Written::Apart(..)));
            changed
        });
        assert_eq!(folder.kept().colours.get("b.md"), Some(&Colour::Pink));
        assert!(changed.is_err());
        folder.colour("c.md", Colour::Grey).unwrap();
        assert_eq!(folder.kept().colours.len(), 3);
        // Kept as nothing Glance understands: put aside as it is, not written over.
        std::fs::write(&kept, "{").unwrap();
        folder.colour("c.md", Colour::Grey).unwrap();
        assert_eq!((folder.kept().colours.len(), std::fs::read(folder.path.join(format!("{KEPT}.unread"))).unwrap()), (1, b"{".to_vec()));
    }

    /// A note written, read back as written, its title its first line with words; a new note named by its title, a
    /// second one of that title numbered.
    #[test]
    fn writes_and_reads_notes() {
        let folder = folder("write");
        let name = folder.name_for("本周: 要做的事?", "便签");
        assert_eq!(name, "本周 要做的事.md");
        assert_eq!(folder.write(&name, "# 本周: 要做的事?\n\n- [ ] 发布\n", None).unwrap(), Written::Done(folder.stamp(&name).unwrap()));
        assert_eq!(folder.name_for("本周: 要做的事?", "便签"), "本周 要做的事 2.md");
        let notes = folder.notes();
        assert_eq!((notes.len(), notes[0].title().as_str(), notes[0].colour), (1, "本周: 要做的事?", Colour::Blue));
        folder.colour(&name, Colour::Green).unwrap();
        assert_eq!(folder.notes()[0].colour, Colour::Green);
        // (No file of its own writing left beside it.)
        assert_eq!(std::fs::read_dir(&folder.path).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&folder.path);
    }

    /// A note changed outside since it was read is not written over: its words from outside stay, and what was
    /// written here goes to a conflict's copy beside it.
    #[test]
    fn never_writes_over_what_changed_outside() {
        let folder = folder("conflict");
        let Written::Done(stamp) = folder.write("a.md", "here", None).unwrap() else { panic!("written") };
        folder.colour("a.md", Colour::Yellow).unwrap();
        std::fs::write(folder.path.join("a.md"), "outside, longer").unwrap();
        let Written::Apart(apart, _) = folder.write("a.md", "here again", Some(stamp)).unwrap() else { panic!("put apart") };
        assert_eq!(folder.read("a.md").unwrap().0, "outside, longer");
        assert_eq!(folder.read(&apart).unwrap().0, "here again");
        // (The copy in the note's colour.)
        assert_eq!(folder.notes().iter().find(|note| note.name == apart).map(|note| note.colour), Some(Colour::Yellow));
        // A note new here whose name was taken meanwhile: put apart too.
        assert!(matches!(folder.write("a.md", "new", None).unwrap(), Written::Apart(..)));
        // One deleted outside since it was read: not made again in its place, what was written kept apart.
        let Written::Done(stamp) = folder.write("b.md", "b", None).unwrap() else { panic!("written") };
        std::fs::remove_file(folder.path.join("b.md")).unwrap();
        assert!(matches!(folder.write("b.md", "b again", Some(stamp)).unwrap(), Written::Apart(..)));
        assert!(!folder.path.join("b.md").exists());
        let _ = std::fs::remove_dir_all(&folder.path);
    }

    /// Changed outside in the moment between a note being looked at and written: the file it took the place of seen
    /// not to be the one read, and put back; what was written here put apart. Its stamp from the bytes written.
    #[test]
    fn puts_back_what_changed_outside_meanwhile() {
        let folder = folder("meanwhile");
        let Written::Done(stamp) = folder.write("a.md", "here", None).unwrap() else { panic!("written") };
        assert!(stamp.same(&Stamp::of(b"here", 0)));
        std::fs::write(folder.path.join("a.md"), "outside").unwrap();
        // (Past the look before writing, as if it came just after it.)
        let Written::Apart(apart, apart_stamp) = folder.put("a.md", "here again", Some(stamp)).unwrap() else { panic!("put apart") };
        assert_eq!(folder.read("a.md").unwrap().0, "outside");
        assert_eq!(folder.read(&apart).unwrap().0, "here again");
        // (The copy's stamp of the bytes written here.)
        assert!(apart_stamp.same(&Stamp::of(b"here again", 0)));
        // A new note whose name another took meanwhile: not put over it.
        assert!(matches!(folder.put("a.md", "new", None).unwrap(), Written::Apart(..)));
        assert_eq!(folder.read("a.md").unwrap().0, "outside");
        // Nothing of its writing left beside them.
        assert!(std::fs::read_dir(&folder.path).unwrap().flatten().all(|entry| !entry.file_name().to_string_lossy().starts_with(".a.md")));
        let _ = std::fs::remove_dir_all(&folder.path);
    }

    /// A save cut short before (the file it took the place of left where it is kept, never looked at): not written over
    /// or taken away by the next, which keeps its own under another name, and takes that away.
    #[test]
    fn keeps_what_a_save_cut_short_left() {
        let folder = folder("cut-short");
        let Written::Done(stamp) = folder.write("a.md", "one", None).unwrap() else { panic!("written") };
        // (By the name it was left under before each had one of its own.)
        std::fs::write(folder.path.join(".a.md.glance-was"), "left by a save cut short").unwrap();
        assert!(matches!(folder.write("a.md", "two", Some(stamp)).unwrap(), Written::Done(_)));
        assert_eq!(std::fs::read_to_string(folder.path.join(".a.md.glance-was")).unwrap(), "left by a save cut short");
        assert_eq!(std::fs::read_dir(&folder.path).unwrap().count(), 2, "its own taken away");
        assert_eq!(folder.read("a.md").unwrap().0, "two");
        let _ = std::fs::remove_dir_all(&folder.path);
    }

    /// A save cut short between its two moves: the note is there again as it was, under its own name, and one whose name has a
    /// file is left as it is. One held by another program is as it was read before, not gone, and is not written over nor
    /// put apart for that.
    #[test]
    fn a_note_cut_short_or_held_is_not_gone() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = folder("cut-between");
        let Written::Done(_) = folder.write("待办.md", "- [ ] one", None).unwrap() else { panic!("written") };
        crate::os::move_new(&folder.path.join("待办.md"), &folder.hidden_of("待办.md", "was", 7)).unwrap();
        folder.written_at(folder.hidden_of("待办.md", "writing", 7), b"- [ ] one, and more").unwrap();
        // (One whose save was done, what it took the place of left, and which was deleted since.)
        std::fs::write(folder.hidden("gone.md", "was"), "deleted").unwrap();
        folder.beside("gone.md", "writing", b"of another save").unwrap();
        folder.write("b.md", "b", None).unwrap();
        std::fs::write(folder.hidden("b.md", "was"), "before").unwrap();
        assert_eq!(folder.notes().len(), 1);
        assert_eq!(folder.put_back_cut_short(), (true, vec!["待办（冲突副本）.md".to_string()]));
        // (What was being written is there to be seen: beside the note put back, and as the note where there is none.)
        assert_eq!((folder.read("待办（冲突副本）.md").unwrap().0.as_str(), folder.read("gone.md").unwrap().0.as_str()), ("- [ ] one, and more", "of another save"));
        assert_eq!(folder.put_back_cut_short(), (true, Vec::new()));
        for name in ["待办（冲突副本）.md", "gone.md"] {
            std::fs::remove_file(folder.path.join(name)).unwrap();
        }
        folder.put_back_cut_short();
        let notes = folder.notes();
        assert_eq!(notes.len(), 2, "deleted since, it stays so");
        assert_eq!((folder.read("待办.md").unwrap().0.as_str(), folder.read("b.md").unwrap().0.as_str()), ("- [ ] one", "b"));

        let held = std::fs::File::options().read(true).share_mode(0).open(folder.path.join("待办.md")).unwrap();
        let now = folder.found(&notes);
        assert!(!now.is_whole() && now.unread == ["待办.md"] && now.notes.len() == 2 && now.notes.iter().any(|note| note.text == "- [ ] one"));
        let stamp = notes.iter().find(|note| note.name == "待办.md").unwrap().stamp;
        assert!(folder.write("待办.md", "- [ ] two", Some(stamp)).is_err());
        drop(held);
        assert!(matches!(folder.write("待办.md", "- [ ] two", Some(stamp)).unwrap(), Written::Done(_)));
        assert!(folder.found(&notes).is_whole() && folder.notes().len() == 2);
        let _ = std::fs::remove_dir_all(&folder.path);
    }

    /// Saves cut short by 0.5.12 and before (their files with no number), with a name too long to be told whole, before the
    /// note's file was moved, and one whose files are held: nothing written is left where it is not seen.
    #[test]
    fn what_a_save_cut_short_was_writing_is_seen() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = folder("cut-before");
        let _ = std::fs::remove_dir_all(&folder.path);
        std::fs::create_dir_all(&folder.path).unwrap();
        let put = |name: &str, words: &str| std::fs::write(folder.path.join(name), words).unwrap();
        let read = |name: &str| std::fs::read_to_string(folder.path.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
        // Between the two moves, by 0.5.12, one its earlier save had left there too.
        put(".a.md.glance-was", "older");
        std::thread::sleep(std::time::Duration::from_millis(20));
        put(".a.md.glance-was.2", "before");
        put(".a.md.glance-writing", "after");
        // Before the first of them: the note in its place still.
        put("b.md", "b");
        put(&folder.hidden_of("b.md", "writing", 3).file_name().unwrap().to_string_lossy(), "b, and more");
        // Written already, what was written left.
        put("c.md", "c");
        put(".c.md.glance-writing", "c");
        // Never on the disk.
        put(".d.md.glance-writing", "\0\0\0");
        // A new note.
        put(".e.md.glance-writing", "new");
        // A name cut to fit, its number told all the same.
        let long = format!("{}.md", "长".repeat(230));
        for (what, words) in [("was", "long"), ("writing", "long, and more")] {
            put(&folder.hidden_of(&long, what, 9).file_name().unwrap().to_string_lossy(), words);
        }
        // Held, it is to be tried again.
        put(".f.md.glance-was", "f");
        put(".f.md.glance-writing", "f, and more");
        let held = std::fs::File::options().read(true).share_mode(0).open(folder.path.join(".f.md.glance-was")).unwrap();
        let (all, _) = folder.put_back_cut_short();
        assert!(!all && !folder.path.join("f.md").exists() && folder.path.join(".f.md.glance-writing").exists());
        drop(held);
        assert_eq!(folder.put_back_cut_short(), (true, vec!["f（冲突副本）.md".to_string()]));
        for (name, words) in [("a.md", "before"), ("a（冲突副本）.md", "after"), ("b.md", "b"), ("b（冲突副本）.md", "b, and more"), ("c.md", "c"), ("e.md", "new"), ("f.md", "f"), ("f（冲突副本）.md", "f, and more")] {
            assert_eq!(read(name), words, "{name}");
        }
        assert!(!folder.path.join("c（冲突副本）.md").exists() && !folder.path.join("d.md").exists() && !folder.path.join(".c.md.glance-writing").exists());
        let cut = "长".repeat(210);
        assert_eq!((read(&format!("{cut}.md")).as_str(), read(&format!("{cut}（冲突副本）.md")).as_str()), ("long", "long, and more"));
        let _ = std::fs::remove_dir_all(&folder.path);
    }

    /// Many writing one note at once, each having read it as it was (as Glance on several PCs does in a folder they
    /// share): the words of each are in a note after, its own or a conflict's copy.
    #[test]
    fn what_each_of_many_writes_at_once_is_there_after() {
        let folder = folder("many");
        for round in 0..20 {
            let _ = std::fs::remove_dir_all(&folder.path);
            let Written::Done(stamp) = folder.write("a.md", "as it was", None).unwrap() else { panic!("written") };
            let texts: Vec<String> = (0..6).map(|n| format!("words of {n}, round {round}")).collect();
            std::thread::scope(|scope| {
                for text in &texts {
                    // (Windows may refuse one that comes as another is in the midst of it: what is not written is held by whoever
                    // writes it, and written again.)
                    scope.spawn(|| (0..100).any(|_| folder.write("a.md", text, Some(stamp)).is_ok() || { std::thread::sleep(std::time::Duration::from_millis(2)); false }));
                }
            });
            let mut there: Vec<String> = folder.notes().into_iter().map(|note| note.text).filter(|text| text != "as it was").collect();
            there.sort();
            there.dedup();
            assert_eq!(there, texts);
            // (One of its own files may stay, held by what looks through new files as it was to go: nothing is in it alone.)
            for entry in std::fs::read_dir(&folder.path).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with('.')) {
                let left = std::fs::read_to_string(entry.path()).unwrap_or_default();
                assert!(left == "as it was" || there.contains(&left), "{:?} alone has {left}", entry.file_name());
            }
        }
        let _ = std::fs::remove_dir_all(&folder.path);
    }

    /// Words saved by other editors read as written: UTF-8 with its mark, UTF-16 either way round by its mark; and
    /// one in UTF-16 written here again, faithfully, in UTF-8.
    #[test]
    fn reads_what_other_editors_saved() {
        assert_eq!(decoded("\u{FEFF}便签".as_bytes()), ("便签".to_string(), true));
        let le: Vec<u8> = [0xFF, 0xFE].into_iter().chain("便签 a".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let be: Vec<u8> = [0xFE, 0xFF].into_iter().chain("便签 a".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        assert_eq!(decoded(&le), ("便签 a".to_string(), true));
        assert_eq!(decoded(&be), ("便签 a".to_string(), true));
        // Half a unit at its end: read as near as it goes, never written over.
        assert!(!decoded(&le[..le.len() - 1]).1);
        // UTF-32 by its mark (its little-endian mark begins as UTF-16's does), either way round.
        let le32: Vec<u8> = [0xFF, 0xFE, 0, 0].into_iter().chain("便签 a".chars().flat_map(|c| u32::from(c).to_le_bytes())).collect();
        let be32: Vec<u8> = [0, 0, 0xFE, 0xFF].into_iter().chain("便签 a".chars().flat_map(|c| u32::from(c).to_be_bytes())).collect();
        assert_eq!(decoded(&le32), ("便签 a".to_string(), true));
        assert_eq!(decoded(&be32), ("便签 a".to_string(), true));
        // A NUL in what is written: never read faithfully (the box would end the words at it).
        assert!(!decoded(b"a\0b").1);
        let folder = folder("utf16");
        std::fs::create_dir_all(&folder.path).unwrap();
        std::fs::write(folder.path.join("u.md"), &le).unwrap();
        let (text, stamp) = folder.read("u.md").unwrap();
        assert_eq!(text, "便签 a");
        assert!(matches!(folder.write("u.md", &format!("{text}!"), Some(stamp)).unwrap(), Written::Done(_)));
        assert_eq!(std::fs::read(folder.path.join("u.md")).unwrap(), "便签 a!".as_bytes());
        // One not read faithfully: what is written here goes apart.
        std::fs::write(folder.path.join("half.md"), &le[..le.len() - 1]).unwrap();
        let (text, stamp) = folder.read("half.md").unwrap();
        assert!(matches!(folder.write("half.md", &text, Some(stamp)).unwrap(), Written::Apart(..)));
        assert_eq!(std::fs::read(folder.path.join("half.md")).unwrap(), &le[..le.len() - 1]);
        let _ = std::fs::remove_dir_all(&folder.path);
    }
}
