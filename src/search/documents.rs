//! What documents written as zipped XML hold, read by Glance itself: Word's, Excel's and PowerPoint's (Office Open
//! XML, as Office and WPS write them) and OpenDocument's (LibreOffice's). Each is a zip of parts: the parts holding
//! what is written are found by what the document says of them (its slides in their order, its sheets with their names)
//! and read as they are inflated, a piece at a time, nothing of them kept. A document locked by a password (a zip no
//! more: Office seals it in a file of another kind), or not written as its kind is, cannot be read.
//!
//! What is looked at for words (see `content::Words`): a Word document's paragraphs (its body, then its footnotes,
//! endnotes, comments, headers and footers), a presentation's slides' paragraphs (then each slide's notes), told by the
//! slide; a workbook's rows, each its cells' values, told by its sheet and row.

use super::content::{Gathered, Place, Searched, Words};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// What made a document, as its kind (its extension) says: how it is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Made {
    Word,
    Excel,
    PowerPoint,
    OpenText,
    OpenSheet,
    OpenSlides,
}

/// What made a document of `kind` (its extension, folded), where it is one of these.
pub fn made(kind: &str) -> Option<Made> {
    Some(match kind {
        "docx" | "docm" | "dotx" | "dotm" => Made::Word,
        "xlsx" | "xlsm" | "xltx" | "xltm" => Made::Excel,
        "pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm" => Made::PowerPoint,
        "odt" | "ott" => Made::OpenText,
        "ods" | "ots" => Made::OpenSheet,
        "odp" | "otp" => Made::OpenSlides,
        _ => return None,
    })
}

/// How many bytes a document's parts hold inflated, all of them, and how many bytes of text it hands to its words to
/// be looked at, at most (a document holding more is not read), and how often, in bytes of text handed, whether the
/// search goes on is asked.
const INFLATED_MOST: u64 = 2 << 30;
const TOLD_MOST: usize = 512 << 20;
const ASK_EVERY: usize = 4 << 20;

/// The document at `path`, made by `made`, read for `words` (`going` asked as it is read, `read` told how many bytes
/// of it each piece was).
pub(super) fn searched(path: &Path, made: Made, words: &mut Words, piece: &mut [u8], going: &dyn Fn() -> bool, read: &dyn Fn(usize)) -> Searched {
    searched_within(path, made, words, piece, going, read, INFLATED_MOST, TOLD_MOST)
}

/// The document at `path` read as `searched` reads it, its parts holding `inflated` bytes inflated at most and the
/// text it hands to its words `told` bytes at most.
#[allow(clippy::too_many_arguments)]
fn searched_within(path: &Path, made: Made, words: &mut Words, piece: &mut [u8], going: &dyn Fn() -> bool, read: &dyn Fn(usize), inflated: u64, told: usize) -> Searched {
    let Ok(file) = File::open(path) else { return Searched::Unread };
    // (One that holds nothing holds no words: it is read, as a text file holding nothing is.)
    if file.metadata().is_ok_and(|held| held.len() == 0) {
        return Searched::Not;
    }
    // (The part a central directory must hold to be this document's, what its package or its text is.)
    let needed = match made {
        Made::Word | Made::Excel | Made::PowerPoint => "_rels/.rels",
        Made::OpenText | Made::OpenSheet | Made::OpenSlides => "content.xml",
    };
    let Some(mut zip) = Zip::open(file, needed) else { return Searched::Unread };
    let words = Told { gathered: Gathered::new(words), left: told, unasked: 0, going };
    let mut reading = Reading { zip: &mut zip, piece, going, read, inflated, words };
    let came = match made {
        Made::Word => reading.word(),
        Made::Excel => reading.excel(),
        Made::PowerPoint => reading.powerpoint(),
        Made::OpenText | Made::OpenSheet | Made::OpenSlides => reading.open_document(made),
    };
    match came {
        Ok(()) => reading.words.gathered.words.ended(),
        Err(Came::Met(met)) => met,
        Err(Came::Unread) => Searched::Unread,
        Err(Came::Ended) => Searched::Ended,
    }
}

/// What reading a document came to before it was read through: the words met (what the search of the file comes to),
/// it could not be read, or the search ended.
enum Came {
    Met(Searched),
    Unread,
    Ended,
}

/// A document being read: its zip, a piece to read it a piece at a time, how many bytes its parts may still hold
/// inflated, and its words gathered.
struct Reading<'r, 'w, 'a> {
    zip: &'r mut Zip,
    piece: &'r mut [u8],
    going: &'r dyn Fn() -> bool,
    read: &'r dyn Fn(usize),
    inflated: u64,
    words: Told<'w, 'a, 'r>,
}

/// What a document says gathered for its words (see `Gathered`), counted: `left` how many more bytes of text it may
/// hand them, `unasked` how many it has handed since whether the search goes on was last asked.
struct Told<'w, 'a, 'g> {
    gathered: Gathered<'w, 'a>,
    left: usize,
    unasked: usize,
    going: &'g dyn Fn() -> bool,
}

impl Told<'_, '_, '_> {
    /// `length` bytes more handed: not read where that is more than it may hand, ended where the search has.
    fn counted(&mut self, length: usize) -> Said {
        if length > self.left {
            return Some(Searched::Unread);
        }
        self.left -= length;
        self.unasked += length;
        if self.unasked >= ASK_EVERY {
            self.unasked = 0;
            if !(self.going)() {
                return Some(Searched::Ended);
            }
        }
        None
    }

    fn add(&mut self, text: &str, at: &Place) -> Said {
        if let Some(said) = self.counted(text.len()) {
            return Some(said);
        }
        self.gathered.add(text, at)
    }

    fn add_char(&mut self, char: char, at: &Place) -> Said {
        self.add(char.encode_utf8(&mut [0; 4]), at)
    }

    fn fresh(&self) -> bool {
        self.gathered.fresh()
    }

    fn ended(&mut self, at: &Place) -> Said {
        self.gathered.ended(at)
    }
}

/// What is read from `from`, as long as `left` (taken as it is read) says more may be: an error past that.
struct Budgeted<'b, R> {
    from: R,
    left: &'b mut u64,
}

impl<R: Read> Read for Budgeted<'_, R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let n = self.from.read(into)?;
        *self.left = self.left.checked_sub(n as u64).ok_or(std::io::ErrorKind::InvalidData)?;
        Ok(n)
    }
}

/// What `each` says of an XML event: to go on, or what reading came to.
type Said = Option<Searched>;

/// A part's relationships by their ids: their kinds (the last of each's type) and the zip's entries they name (those
/// the zip holds only).
type Related = HashMap<String, (String, usize)>;

/// How many relationships a part is taken to have at most, and how many bytes what is kept of a document's
/// relationships (or its sheets' names) holds at most. A document saying more is not read.
const RELATIONSHIPS_MOST: usize = 1 << 16;
const KEPT_MOST: usize = 8 << 20;

/// How many bytes a cell's value (or a string the cells share) holds at most, how many bytes the strings a workbook's
/// cells share hold at most, and how many of them there are at most. A workbook holding more is not read.
const CELL_MOST: usize = 1 << 20;
const SHARED_MOST: usize = 64 << 20;
const SHARED_COUNT_MOST: usize = 1 << 22;

impl Reading<'_, '_, '_> {
    /// Ended where the search has.
    fn going(&self) -> Result<(), Came> {
        if (self.going)() {
            Ok(())
        } else {
            Err(Came::Ended)
        }
    }

    /// The zip's entry `entry` read through as XML, each of its events told to `each` (until it says what reading
    /// came to).
    fn part(&mut self, entry: usize, mut each: impl FnMut(&mut Told, Event) -> Said) -> Result<(), Came> {
        let read = self.read;
        let Some(from) = self.zip.opened(entry, read) else { return Err(Came::Unread) };
        let from = Budgeted { from, left: &mut self.inflated };
        let words = &mut self.words;
        match scanned(from, self.piece, self.going, |event| each(words, event)) {
            Scanned::Through => Ok(()),
            Scanned::Said(met) => Err(Came::Met(met)),
            Scanned::Broken => Err(Came::Unread),
            Scanned::Ended => Err(Came::Ended),
        }
    }

    /// The relationships the part named `name` has (the package's own where it is empty). A part with no
    /// relationships written has none. (What each names is counted as kept with its part's folder, the name it is
    /// made into within the zip holding that.)
    fn relationships(&mut self, name: &str) -> Result<Related, Came> {
        let (folder, file) = name.rsplit_once('/').unwrap_or(("", name));
        let rels = if folder.is_empty() { format!("_rels/{file}.rels") } else { format!("{folder}/_rels/{file}.rels") };
        let Some(entry) = self.zip.entry(&rels) else { return Ok(HashMap::new()) };
        let mut written = Vec::new();
        let mut kept = 0usize;
        let came = self.part(entry, |_, event| {
            if let Event::Open(b"Relationship", attributes) | Event::Empty(b"Relationship", attributes) = event {
                if let (Some(id), Some(target)) = (attribute(attributes, b"Id", false), attribute(attributes, b"Target", false)) {
                    let kind = attribute(attributes, b"Type", false).unwrap_or_default();
                    let kind = kind.rsplit('/').next().unwrap_or_default().to_string();
                    kept += id.len() + kind.len() + target.len() + folder.len();
                    if written.len() == RELATIONSHIPS_MOST || kept > KEPT_MOST {
                        return Some(Searched::Unread);
                    }
                    written.push((id, kind, target));
                }
            }
            None
        });
        match came {
            Ok(()) => {}
            Err(Came::Ended) => return Err(Came::Ended),
            Err(_) => return Err(Came::Unread),
        }
        let base: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
        let mut related = HashMap::with_capacity(written.len());
        for (id, kind, target) in written {
            self.going()?;
            if let Some(entry) = self.zip.entry(&within(&base, &target)) {
                related.insert(id, (kind, entry));
            }
        }
        Ok(related)
    }

    /// The part the package says is the document itself (by its officeDocument relationship) and its name: none, and
    /// the document is not read, where it says none the zip holds.
    fn main_part(&mut self) -> Result<(usize, String), Came> {
        let package = self.relationships("")?;
        let main = package.iter().filter(|(_, (kind, _))| kind == "officeDocument").min_by(|a, b| a.0.cmp(b.0));
        let &(_, entry) = main.ok_or(Came::Unread)?.1;
        Ok((entry, self.zip.entries[entry].name.clone()))
    }

    /// A Word document: its body, then its notes, comments, headers and footers, a paragraph at a time, each part
    /// read once however often it is named.
    fn word(&mut self) -> Result<(), Came> {
        let (body, name) = self.main_part()?;
        let related = self.relationships(&name)?;
        let mut parts = vec![body];
        let mut seen = HashSet::from([body]);
        for kind in ["footnotes", "endnotes", "comments", "header", "footer"] {
            let mut named: Vec<usize> = related.values().filter(|(of, _)| of == kind).map(|&(_, part)| part).collect();
            let entries = &self.zip.entries;
            named.sort_by(|&a, &b| {
                let (a, b) = (&entries[a].name, &entries[b].name);
                numbered(a).cmp(&numbered(b)).then(a.cmp(b))
            });
            parts.extend(named.into_iter().filter(|&part| seen.insert(part)));
        }
        for part in parts {
            self.going()?;
            let mut texts = false;
            self.part(part, |words, event| word_event(words, event, &mut texts, &Place::Paragraph))?;
        }
        Ok(())
    }

    /// A presentation: its slides in the order it shows them (each told by its place in that order), each's
    /// paragraphs, then its notes'. A part is read once however often it is named.
    fn powerpoint(&mut self) -> Result<(), Came> {
        let (shown, name) = self.main_part()?;
        let related = self.relationships(&name)?;
        let mut slides = Vec::new();
        let mut seen = HashSet::new();
        let mut number = 0u32;
        self.part(shown, |_, event| {
            if let Event::Open(b"sldId", attributes) | Event::Empty(b"sldId", attributes) = event {
                number = number.saturating_add(1);
                if let Some(&(_, part)) = attribute(attributes, b"id", true).and_then(|id| related.get(&id)) {
                    if seen.insert(part) {
                        slides.push((number, part));
                    }
                }
            }
            None
        })?;
        for (number, slide) in slides {
            self.going()?;
            let at = Place::Slide(number);
            let name = self.zip.entries[slide].name.clone();
            let notes = self.relationships(&name)?.into_values().filter(|(kind, _)| kind == "notesSlide").map(|(_, part)| part).min();
            for part in std::iter::once(slide).chain(notes.filter(|&notes| seen.insert(notes))) {
                let mut texts = false;
                self.part(part, |words, event| word_event(words, event, &mut texts, &at))?;
            }
        }
        Ok(())
    }

    /// A workbook: its sheets in its order (each read once however often it is named), a row at a time, each its
    /// cells' values (the strings they share as each says).
    fn excel(&mut self) -> Result<(), Came> {
        let (book, name) = self.main_part()?;
        let related = self.relationships(&name)?;
        let mut sheets = Vec::new();
        let mut seen = HashSet::new();
        let mut kept = 0usize;
        self.part(book, |_, event| {
            if let Event::Open(b"sheet", attributes) | Event::Empty(b"sheet", attributes) = event {
                if let (Some(name), Some(&(_, part))) = (attribute(attributes, b"name", false), attribute(attributes, b"id", true).and_then(|id| related.get(&id))) {
                    if seen.insert(part) {
                        kept += name.len();
                        if kept > KEPT_MOST {
                            return Some(Searched::Unread);
                        }
                        sheets.push((name, part));
                    }
                }
            }
            None
        })?;
        // (The strings the cells share, each its text, its runs' but not what tells how it is read aloud.)
        let mut shared = Shared::default();
        if let Some(part) = related.values().filter(|(kind, _)| kind == "sharedStrings").map(|&(_, part)| part).min() {
            let (mut texts, mut aloud) = (false, false);
            self.part(part, |_, event| {
                match event {
                    Event::Open(b"si", _) => shared.begin(),
                    Event::Close(b"si") => {
                        if !shared.end() {
                            return Some(Searched::Unread);
                        }
                    }
                    Event::Empty(b"si", _) => {
                        shared.begin();
                        if !shared.end() {
                            return Some(Searched::Unread);
                        }
                    }
                    Event::Open(b"rPh", _) => aloud = true,
                    Event::Close(b"rPh") => aloud = false,
                    Event::Open(b"t", _) => texts = !aloud,
                    Event::Close(b"t") => texts = false,
                    Event::Text(raw, cdata) if texts => {
                        if !shared.write(raw, cdata) {
                            return Some(Searched::Unread);
                        }
                    }
                    _ => {}
                }
                None
            })?;
        }
        for (sheet, part) in sheets {
            self.going()?;
            // (The place told is changed as its rows are read, its sheet's name not written again for each.)
            let mut at = Place::Row { sheet, row: 0 };
            let mut cell = Cell::default();
            let mut value = String::new();
            self.part(part, |words, event| {
                match event {
                    Event::Open(b"row", attributes) | Event::Empty(b"row", attributes) => {
                        if let Place::Row { row, .. } = &mut at {
                            *row = attribute(attributes, b"r", false).and_then(|r| r.parse().ok()).unwrap_or(row.saturating_add(1));
                        }
                    }
                    Event::Close(b"row") => return words.ended(&at),
                    Event::Open(b"c", attributes) => {
                        cell = Cell { kind: attribute(attributes, b"t", false).unwrap_or_default(), ..Cell::default() };
                        value.clear();
                    }
                    Event::Close(b"c") => {
                        let text = if cell.kind == "s" { value.trim().parse::<usize>().ok().and_then(|at| shared.get(at)).unwrap_or("") } else { value.as_str() };
                        if !text.is_empty() {
                            return put(words, &mut Some(CELLS), text, &at);
                        }
                    }
                    Event::Open(b"v", _) => cell.value = true,
                    Event::Close(b"v") => cell.value = false,
                    Event::Open(b"is", _) => cell.inline = true,
                    Event::Close(b"is") => cell.inline = false,
                    Event::Open(b"rPh", _) => cell.aloud = true,
                    Event::Close(b"rPh") => cell.aloud = false,
                    Event::Open(b"t", _) => cell.texts = cell.inline && !cell.aloud,
                    Event::Close(b"t") => cell.texts = false,
                    Event::Text(raw, cdata) if cell.value || cell.texts => {
                        unescaped_into(raw, cdata, &mut value);
                        if value.len() > CELL_MOST {
                            return Some(Searched::Unread);
                        }
                    }
                    _ => {}
                }
                None
            })?;
        }
        Ok(())
    }

    /// An OpenDocument: a text's paragraphs, a spreadsheet's rows (each its cells' paragraphs) told by sheet and row,
    /// a presentation's paragraphs told by page. What is written within its body only (not its styles, which hold
    /// text of their own, a number's format's).
    fn open_document(&mut self, made: Made) -> Result<(), Came> {
        let Some(content) = self.zip.entry("content.xml") else { return Err(Came::Unread) };
        let sheets = made == Made::OpenSheet;
        // (The place told is changed as rows and pages are read, a sheet's name not written again for each.)
        let mut at = match made {
            Made::OpenSheet => Place::Row { sheet: String::new(), row: 0 },
            Made::OpenSlides => Place::Slide(0),
            _ => Place::Paragraph,
        };
        let mut repeats = 0u64;
        // (What is put between a sheet's paragraphs and cells before what follows them in its row.)
        let mut gap: Option<&str> = None;
        // (How deep in the document the element read is, and whether it is within the body, the root's child.)
        let mut depth = 0u32;
        let mut body = false;
        self.part(content, |words, event| {
            match event {
                Event::Open(name, _) => {
                    body |= depth == 1 && name == b"body";
                    depth = depth.saturating_add(1);
                }
                Event::Close(_) => {
                    depth = depth.saturating_sub(1);
                    body &= depth != 1;
                }
                _ => {}
            }
            if !body {
                return None;
            }
            match event {
                Event::Open(b"table", attributes) if sheets => {
                    at = Place::Row { sheet: attribute(attributes, b"name", true).unwrap_or_default(), row: 0 };
                }
                Event::Open(b"table-row", attributes) | Event::Empty(b"table-row", attributes) if sheets => {
                    // (A row repeated is told by the first of it: what it holds is the same.)
                    let repeated: u64 = attribute(attributes, b"number-rows-repeated", true).and_then(|n| n.parse().ok()).unwrap_or(1).max(1);
                    repeats = repeated - 1;
                    if let Place::Row { row, .. } = &mut at {
                        *row = row.saturating_add(1);
                        if let Event::Empty(..) = event {
                            *row = row.saturating_add(repeats);
                        }
                    }
                }
                Event::Close(b"table-row") if sheets => {
                    gap = None;
                    let met = words.ended(&at);
                    if let Place::Row { row, .. } = &mut at {
                        *row = row.saturating_add(repeats);
                    }
                    return met;
                }
                Event::Close(b"table-cell") if sheets => gap = Some(CELLS),
                Event::Close(b"p" | b"h") if sheets => gap = gap.or(Some(" ")),
                Event::Close(b"p" | b"h") => return words.ended(&at),
                Event::Open(b"page", _) | Event::Empty(b"page", _) if made == Made::OpenSlides => {
                    if let Place::Slide(page) = &mut at {
                        *page = page.saturating_add(1);
                    }
                }
                Event::Open(b"s", attributes) | Event::Empty(b"s", attributes) => {
                    let spaces: usize = attribute(attributes, b"c", true).and_then(|n| n.parse().ok()).unwrap_or(1);
                    return put(words, &mut gap, &" ".repeat(spaces.min(64)), &at);
                }
                Event::Open(b"tab" | b"line-break", _) | Event::Empty(b"tab" | b"line-break", _) => return put(words, &mut gap, " ", &at),
                Event::Text(raw, cdata) => {
                    let mut text = String::new();
                    unescaped_into(raw, cdata, &mut text);
                    return put(words, &mut gap, &text, &at);
                }
                _ => {}
            }
            None
        })
    }
}

/// The strings a workbook's cells share, written one after another, and where each ends.
#[derive(Default)]
struct Shared {
    text: String,
    ends: Vec<usize>,
}

impl Shared {
    /// The string numbered `at`.
    fn get(&self, at: usize) -> Option<&str> {
        let end = *self.ends.get(at)?;
        let start = if at == 0 { 0 } else { self.ends[at - 1] };
        Some(&self.text[start..end])
    }

    /// Where the string being written begins.
    fn begun(&self) -> usize {
        self.ends.last().copied().unwrap_or(0)
    }

    /// A string begun (what was written of one not ended let go).
    fn begin(&mut self) {
        self.text.truncate(self.begun());
    }

    /// XML text (as it is written) added to the string being written: false where it, or all the strings, then hold
    /// more than they are taken to.
    fn write(&mut self, raw: &[u8], cdata: bool) -> bool {
        unescaped_into(raw, cdata, &mut self.text);
        self.text.len() - self.begun() <= CELL_MOST && self.text.len() <= SHARED_MOST
    }

    /// The string being written ended: false where there are then more of them than they are taken to be.
    fn end(&mut self) -> bool {
        self.ends.push(self.text.len());
        self.ends.len() <= SHARED_COUNT_MOST
    }
}

/// What is put between a row's cells.
const CELLS: &str = " · ";

/// `text` added to the paragraph (or row) `at` is in, after the `gap` that is to come before it (taken), where it holds
/// anything before it.
fn put(words: &mut Told, gap: &mut Option<&str>, text: &str, at: &Place) -> Said {
    if text.is_empty() {
        return None;
    }
    if let Some(gap) = gap.take().filter(|_| !words.fresh()) {
        if let Some(met) = words.add(gap, at) {
            return Some(met);
        }
    }
    words.add(text, at)
}

/// What a cell being read is: its type, and whether its value, its text inline, or what tells how it is read aloud is
/// being read.
#[derive(Default)]
struct Cell {
    kind: String,
    value: bool,
    inline: bool,
    texts: bool,
    aloud: bool,
}

/// An event of a Word document's (or a slide's) XML: its texts (`w:t`, `a:t`) gathered, a tab or a break a space, a
/// paragraph (`w:p`, `a:p`) ended looked at, at `at`.
fn word_event(words: &mut Told, event: Event, texts: &mut bool, at: &Place) -> Said {
    match event {
        Event::Open(b"t", _) => *texts = true,
        Event::Close(b"t") => *texts = false,
        Event::Text(raw, cdata) if *texts => {
            let mut text = String::new();
            unescaped_into(raw, cdata, &mut text);
            return words.add(&text, at);
        }
        Event::Open(b"tab" | b"br" | b"cr", _) | Event::Empty(b"tab" | b"br" | b"cr", _) => return words.add_char(' ', at),
        Event::Close(b"p") => return words.ended(at),
        _ => {}
    }
    None
}

/// The number a part's name ends with (`header12.xml`: 12), to put them in order.
fn numbered(name: &str) -> u32 {
    let stem = name.rsplit('/').next().unwrap_or(name).split('.').next().unwrap_or_default();
    let digits = stem.trim_start_matches(|c: char| !c.is_ascii_digit());
    digits.parse().unwrap_or(0)
}

/// The part `target` names, as a relationship of a part in the folder `base` (its names, from the zip's top) names
/// it, as its name within the zip.
fn within(base: &[&str], target: &str) -> String {
    let mut parts: Vec<&str> = if let Some(absolute) = target.strip_prefix('/') {
        return absolute.to_string();
    } else {
        base.to_vec()
    };
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// A zip's file, what its central directory says of its entries, and each entry by its name (folded, as names are
/// compared within a zip: in any case, the first of a name where two are written).
struct Zip {
    file: File,
    entries: Vec<Entry>,
    named: HashMap<String, usize>,
}

/// A zip's entry: its name, how it is packed (stored or deflated), how many bytes it takes and holds, where its
/// local header is, and whether it is encrypted.
#[derive(Debug)]
struct Entry {
    name: String,
    method: u16,
    packed: u64,
    at: u64,
    sealed: bool,
}

/// How long a central directory is taken to be at most (a document's has a few hundred entries).
const DIRECTORY_MOST: u64 = 64 << 20;

impl Zip {
    /// The zip `file` is, where it is one: its entries read from its central directory (by its end's record, the
    /// ZIP64 one where the sizes do not fit the first), where it holds the entry named `needed`. The record is looked
    /// for from the file's end, and one that is not whole, or whose directory is not one holding `needed` (its
    /// signature can be written in a zip's comment), passed over for one before it.
    fn open(mut file: File, needed: &str) -> Option<Zip> {
        let length = file.seek(SeekFrom::End(0)).ok()?;
        // (The longest comment, and the ZIP64 locator before the record, held as well.)
        let tail_length = length.min(20 + 22 + 0xFFFF);
        let base = length - tail_length;
        file.seek(SeekFrom::Start(base)).ok()?;
        let mut tail = vec![0u8; tail_length as usize];
        file.read_exact(&mut tail).ok()?;
        let mut looked = 0u64;
        for end in (0..=tail.len().checked_sub(22)?).rev().filter(|&at| tail[at..at + 4] == [0x50, 0x4B, 5, 6]) {
            let Some((count, size, start)) = directory(&mut file, &tail, base, end) else { continue };
            looked = looked.saturating_add(size);
            if looked > DIRECTORY_MOST {
                return None;
            }
            let Some(entries) = entries(&mut file, count, size, start) else { continue };
            let mut named = HashMap::with_capacity(entries.len());
            for (index, entry) in entries.iter().enumerate() {
                named.entry(entry.name.to_ascii_lowercase()).or_insert(index);
            }
            if named.contains_key(&needed.to_ascii_lowercase()) {
                return Some(Zip { file, entries, named });
            }
        }
        None
    }

    /// The entry named `name` (as names are compared within a zip: in any case).
    fn entry(&self, name: &str) -> Option<usize> {
        self.named.get(&name.to_ascii_lowercase()).copied()
    }

    /// What the entry `entry` holds, as it is read (inflated where it is deflated): `read` told how many of the zip's
    /// bytes each piece read. None where it is encrypted, or packed in another way.
    fn opened<'z>(&'z mut self, entry: usize, read: &'z dyn Fn(usize)) -> Option<Box<dyn Read + 'z>> {
        let entry = &self.entries[entry];
        if entry.sealed {
            return None;
        }
        self.file.seek(SeekFrom::Start(entry.at)).ok()?;
        let mut header = [0u8; 30];
        self.file.read_exact(&mut header).ok()?;
        if header[..4] != [0x50, 0x4B, 3, 4] {
            return None;
        }
        let skipped = i64::from(le16(&header, 26)?) + i64::from(le16(&header, 28)?);
        self.file.seek(SeekFrom::Current(skipped)).ok()?;
        let packed = Counted { from: (&mut self.file).take(entry.packed), read };
        match entry.method {
            0 => Some(Box::new(packed)),
            8 => Some(Box::new(Inflated::new(packed))),
            _ => None,
        }
    }
}

/// The `count` entries the central directory `size` bytes long at `start` in `file` says the zip has, where it says
/// them as a zip's is written, no two of them read from the same bytes.
fn entries(file: &mut File, count: u64, size: u64, start: u64) -> Option<Vec<Entry>> {
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut directory = vec![0u8; size as usize];
    file.read_exact(&mut directory).ok()?;
    let mut entries = Vec::new();
    let mut at = 0;
    for _ in 0..count {
        if directory.get(at..at + 4)? != [0x50, 0x4B, 1, 2] {
            return None;
        }
        let flags = le16(&directory, at + 8)?;
        let method = le16(&directory, at + 10)?;
        let mut packed = u64::from(le32(&directory, at + 20)?);
        let held = u64::from(le32(&directory, at + 24)?);
        let name_length = usize::from(le16(&directory, at + 28)?);
        let extra_length = usize::from(le16(&directory, at + 30)?);
        let comment_length = usize::from(le16(&directory, at + 32)?);
        let mut local = u64::from(le32(&directory, at + 42)?);
        let name = String::from_utf8_lossy(directory.get(at + 46..at + 46 + name_length)?).into_owned();
        // (ZIP64's sizes and place, in its extra field, for those that do not fit: in this order, those only.)
        let mut extra = directory.get(at + 46 + name_length..at + 46 + name_length + extra_length)?;
        while extra.len() >= 4 {
            let (id, length) = (le16(extra, 0)?, usize::from(le16(extra, 2)?));
            let field = extra.get(4..4 + length)?;
            if id == 1 {
                let mut taken = 0;
                let mut next = || {
                    let value = le64(field, taken);
                    taken += 8;
                    value
                };
                if held == 0xFFFF_FFFF {
                    next()?;
                }
                if packed == 0xFFFF_FFFF {
                    packed = next()?;
                }
                if local == 0xFFFF_FFFF {
                    local = next()?;
                }
            }
            extra = &extra[4 + length..];
        }
        entries.push(Entry { name, method, packed, at: local, sealed: flags & 1 != 0 });
        at += 46 + name_length + extra_length + comment_length;
    }
    // (No two entries are read from the same bytes: each local header and what is packed after it, 30 bytes and its
    // packed ones at least, ends before the next begins.)
    let mut places: Vec<(u64, u64)> = entries.iter().map(|entry| (entry.at, entry.packed)).collect();
    places.sort_unstable();
    for pair in places.windows(2) {
        if pair[0].0.checked_add(30)?.checked_add(pair[0].1)? > pair[1].0 {
            return None;
        }
    }
    Some(entries)
}

/// What the end of central directory record at `end` in `tail` (the file's last bytes, from `base` on) says of the
/// central directory (how many entries it has, how long it is, where it starts), the ZIP64 record's where it says the
/// sizes do not fit it: where the record is whole, its comment reaching the file's end, the directory ending where the
/// record begins (or the ZIP64 record, where there is one) and long enough for its entries.
fn directory(file: &mut File, tail: &[u8], base: u64, end: usize) -> Option<(u64, u64, u64)> {
    if end + 22 + usize::from(le16(tail, end + 20)?) != tail.len() {
        return None;
    }
    let mut before = base + end as u64;
    let mut count = u64::from(le16(tail, end + 10)?);
    let mut size = u64::from(le32(tail, end + 12)?);
    let mut start = u64::from(le32(tail, end + 16)?);
    // (The ZIP64 record's locator, written just before the record where there is one, and where that record is.)
    let locator = end.checked_sub(20).filter(|&locator| tail[locator..locator + 4] == [0x50, 0x4B, 6, 7]);
    let record_at = match locator {
        Some(locator) => Some(le64(tail, locator + 8)?),
        None => None,
    };
    if count == 0xFFFF || size == 0xFFFF_FFFF || start == 0xFFFF_FFFF {
        let (locator, record_at) = (locator?, record_at?);
        if record_at.checked_add(56)? > base + locator as u64 {
            return None;
        }
        file.seek(SeekFrom::Start(record_at)).ok()?;
        let mut record = [0u8; 56];
        file.read_exact(&mut record).ok()?;
        if record[..4] != [0x50, 0x4B, 6, 6] {
            return None;
        }
        count = le64(&record, 32)?;
        size = le64(&record, 40)?;
        start = le64(&record, 48)?;
        before = record_at;
    }
    // (Each entry's header is 46 bytes at least.)
    let ends = start.checked_add(size)?;
    ((ends == before || Some(ends) == record_at) && count <= size / 46).then_some((count, size, start))
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn le64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// What is read from `from`, `read` told how many bytes each read was.
struct Counted<'c, R> {
    from: R,
    read: &'c dyn Fn(usize),
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let n = self.from.read(into)?;
        (self.read)(n);
        Ok(n)
    }
}

/// What is deflated (raw, as a zip's entries are) read inflated, as it is read.
struct Inflated<R> {
    from: R,
    state: Box<miniz_oxide::inflate::stream::InflateState>,
    input: Vec<u8>,
    start: usize,
    end: usize,
    /// Whether all of `from` has been read, and whether what it deflated has all been inflated.
    drained: bool,
    ended: bool,
}

impl<R: Read> Inflated<R> {
    fn new(from: R) -> Self {
        Inflated { from, state: miniz_oxide::inflate::stream::InflateState::new_boxed(miniz_oxide::DataFormat::Raw), input: vec![0; 64 << 10], start: 0, end: 0, drained: false, ended: false }
    }
}

impl<R: Read> Read for Inflated<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        use miniz_oxide::{MZError, MZFlush, MZStatus};
        loop {
            if self.ended || out.is_empty() {
                return Ok(0);
            }
            if self.start == self.end && !self.drained {
                self.end = self.from.read(&mut self.input)?;
                self.start = 0;
                self.drained = self.end == 0;
            }
            let flush = if self.drained { MZFlush::Finish } else { MZFlush::None };
            let result = miniz_oxide::inflate::stream::inflate(&mut self.state, &self.input[self.start..self.end], out, flush);
            self.start += result.bytes_consumed;
            match result.status {
                Ok(MZStatus::StreamEnd) => {
                    self.ended = true;
                    return Ok(result.bytes_written);
                }
                Ok(_) | Err(MZError::Buf) if result.bytes_written > 0 => return Ok(result.bytes_written),
                Ok(_) | Err(MZError::Buf) if result.bytes_consumed > 0 || (self.start == self.end && !self.drained) => continue,
                _ => return Err(std::io::ErrorKind::InvalidData.into()),
            }
        }
    }
}

/// An event of XML read: an element opened (its local name, what is written of its attributes), opened and closed at
/// once, closed; text (as it is written, entities and all, and whether it is a CDATA section's, written as it is).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Event<'x> {
    Open(&'x [u8], &'x [u8]),
    Empty(&'x [u8], &'x [u8]),
    Close(&'x [u8]),
    Text(&'x [u8], bool),
}

/// What reading XML came to: read through, `each` said what reading came to, not written as XML is (UTF-8, as these
/// documents are), or the search ended.
enum Scanned {
    Through,
    Said(Searched),
    Broken,
    Ended,
}

/// How much text, with no tag after it, is held before it is told in parts, and how much of a tag, a comment or a
/// CDATA section not yet ended is held at most (XML holding a longer one is not read).
const TEXT_MOST: usize = 1 << 20;
const TOKEN_MOST: usize = 4 << 20;
/// How many bytes an entity is at most (`&#x10FFFF;`, with room to spare): an `&` further than this before the end
/// of the text held begins none still to come.
const ENTITY_MOST: usize = 12;

/// The XML `from` holds, read a piece at a time into `piece` (`going` asked before each), each event told to `each`.
fn scanned(mut from: impl Read, piece: &mut [u8], going: &dyn Fn() -> bool, mut each: impl FnMut(Event) -> Said) -> Scanned {
    let mut held: Vec<u8> = Vec::new();
    let mut at = 0;
    // (How far past `at` what begins there has been looked through for its end, and the quote a tag is within there:
    // what is held is looked through once, however many pieces it takes to end.)
    let mut looked = 0;
    let mut quote = None;
    let mut begun = false;
    let mut drained = false;
    loop {
        // Every whole event held told (once whether it begins with a byte order mark is known).
        while begun && at < held.len() {
            if held[at] != b'<' {
                if let Some(open) = memchr::memchr(b'<', &held[at + looked..]).map(|open| at + looked + open) {
                    if let Some(said) = each(Event::Text(&held[at..open], false)) {
                        return Scanned::Said(said);
                    }
                    (at, looked) = (open, 0);
                    continue;
                }
                looked = held.len() - at;
                // (Text with no tag after it: told when there is no more to come, or in parts where it is long.)
                if held.len() - at > TEXT_MOST || drained {
                    let mut cut = if drained { held.len() } else { held.len() - 16 };
                    while cut > at && cut < held.len() && (held[cut] & 0xC0) == 0x80 {
                        cut -= 1;
                    }
                    let near = cut.saturating_sub(ENTITY_MOST).max(at);
                    if let Some(entity) = memchr::memrchr(b'&', &held[near..cut]).map(|entity| near + entity) {
                        if !held[entity..cut].contains(&b';') && !drained {
                            cut = entity;
                        }
                    }
                    if let Some(said) = each(Event::Text(&held[at..cut], false)) {
                        return Scanned::Said(said);
                    }
                    (at, looked) = (cut, held.len() - cut);
                }
                break;
            }
            let rest = &held[at..];
            let (event, length) = if rest.starts_with(b"<!--") || rest.starts_with(b"<![CDATA[") {
                // (Looked for again from just before where it was not found, its end perhaps cut between pieces.)
                let (comment, ends) = if rest[2] == b'-' { (true, b"-->") } else { (false, b"]]>") };
                let from = looked.saturating_sub(2);
                let Some(end) = memchr::memmem::find(&rest[from..], ends).map(|end| from + end) else {
                    looked = rest.len();
                    break;
                };
                (if comment { None } else { Some(Event::Text(&rest[9..end], true)) }, end + 3)
            } else if rest.len() < 9 && !drained && (b"<![CDATA[".starts_with(rest) || b"<!--".starts_with(rest)) {
                break;
            } else {
                let Some(end) = tag_end(rest, &mut looked, &mut quote) else { break };
                (tag(&rest[1..end]), end + 1)
            };
            if let Some(event) = event {
                if let Some(said) = each(event) {
                    return Scanned::Said(said);
                }
            }
            (at, looked, quote) = (at + length, 0, None);
        }
        if drained {
            return Scanned::Through;
        }
        if held.len() - at > TOKEN_MOST {
            return Scanned::Broken;
        }
        if !going() {
            return Scanned::Ended;
        }
        held.drain(..at);
        at = 0;
        let n = match from.read(piece) {
            Ok(n) => n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Scanned::Broken,
        };
        held.extend_from_slice(&piece[..n]);
        drained = n == 0;
        if !begun && (held.len() >= 3 || drained) {
            begun = true;
            if held.starts_with(&[0xFF, 0xFE]) || held.starts_with(&[0xFE, 0xFF]) {
                return Scanned::Broken;
            }
            if held.starts_with(&[0xEF, 0xBB, 0xBF]) {
                at = 3;
            }
        }
    }
}

/// Where the tag `rest` starts with ends (its `>`, not one within its attributes' quotes), where it is all held: looked
/// for from `looked` on, `quote` the quote what is there is within, both left as far as it was looked through.
fn tag_end(rest: &[u8], looked: &mut usize, quote: &mut Option<u8>) -> Option<usize> {
    for (at, &byte) in rest.iter().enumerate().skip((*looked).max(1)) {
        match (*quote, byte) {
            (None, b'"' | b'\'') => *quote = Some(byte),
            (Some(q), _) if byte == q => *quote = None,
            (None, b'>') => return Some(at),
            _ => {}
        }
    }
    *looked = rest.len();
    None
}

/// The event a tag is (what is between its `<` and `>`): none for a declaration or a processing instruction.
fn tag(inside: &[u8]) -> Option<Event<'_>> {
    if inside.first().is_some_and(|&first| first == b'?' || first == b'!') {
        return None;
    }
    if let Some(name) = inside.strip_prefix(b"/") {
        return Some(Event::Close(local(name.trim_ascii())));
    }
    let (inside, empty) = match inside.strip_suffix(b"/") {
        Some(inside) => (inside, true),
        None => (inside, false),
    };
    let name_end = inside.iter().position(|byte| byte.is_ascii_whitespace()).unwrap_or(inside.len());
    let (name, attributes) = (local(&inside[..name_end]), &inside[name_end..]);
    Some(if empty { Event::Empty(name, attributes) } else { Event::Open(name, attributes) })
}

/// A name without its namespace's prefix.
fn local(name: &[u8]) -> &[u8] {
    memchr::memrchr(b':', name).map_or(name, |colon| &name[colon + 1..])
}

/// The value of the attribute named `name` (its local name, with a namespace's prefix where `prefixed`, none where
/// not) of what is written of an element's attributes.
fn attribute(attributes: &[u8], name: &[u8], prefixed: bool) -> Option<String> {
    let mut rest = attributes;
    loop {
        rest = rest.trim_ascii_start();
        let equals = memchr::memchr(b'=', rest)?;
        let written = rest[..equals].trim_ascii();
        let after = rest[equals + 1..].trim_ascii_start();
        let quote = *after.first()?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        let end = memchr::memchr(quote, &after[1..])? + 1;
        let value = &after[1..end];
        let has_prefix = written.contains(&b':');
        if local(written) == name && has_prefix == prefixed {
            let mut said = String::new();
            unescaped_into(value, false, &mut said);
            return Some(said);
        }
        rest = &after[end + 1..];
    }
}

/// XML text as it is written (`raw`) added to `into` as it says: its entities read (where it is not a CDATA
/// section's), as UTF-8.
fn unescaped_into(raw: &[u8], cdata: bool, into: &mut String) {
    let text = String::from_utf8_lossy(raw);
    if cdata || !text.contains('&') {
        into.push_str(&text);
        return;
    }
    let mut rest: &str = &text;
    while let Some(amp) = rest.find('&') {
        into.push_str(&rest[..amp]);
        rest = &rest[amp..];
        // (Looked for among its bytes: a `;` is one, wherever the characters before it end.)
        let Some(semicolon) = rest.as_bytes()[..rest.len().min(12)].iter().position(|&byte| byte == b';') else {
            into.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semicolon];
        let char = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .map(|hex| u32::from_str_radix(hex, 16))
                .or_else(|| entity.strip_prefix('#').map(str::parse))
                .and_then(Result::ok)
                .and_then(char::from_u32),
        };
        match char {
            Some(char) => {
                into.push(char);
                rest = &rest[semicolon + 1..];
            }
            None => {
                into.push('&');
                rest = &rest[1..];
            }
        }
    }
    into.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A zip of `parts` (names and what they hold), each deflated where `deflated`.
    fn zipped(parts: &[(&str, &str)], deflated: bool) -> Vec<u8> {
        let mut zip = Vec::new();
        let mut directory = Vec::new();
        for (name, held) in parts {
            let packed = if deflated { miniz_oxide::deflate::compress_to_vec(held.as_bytes(), 6) } else { held.as_bytes().to_vec() };
            let method: u16 = if deflated { 8 } else { 0 };
            let at = zip.len() as u32;
            let mut header = Vec::new();
            header.extend([0x50, 0x4B, 3, 4]);
            header.extend(20u16.to_le_bytes());
            header.extend(0u16.to_le_bytes());
            header.extend(method.to_le_bytes());
            header.extend([0; 8]);
            header.extend((packed.len() as u32).to_le_bytes());
            header.extend((held.len() as u32).to_le_bytes());
            header.extend((name.len() as u16).to_le_bytes());
            header.extend(0u16.to_le_bytes());
            zip.extend(&header);
            zip.extend(name.as_bytes());
            zip.extend(&packed);
            directory.extend([0x50, 0x4B, 1, 2]);
            directory.extend(20u16.to_le_bytes());
            directory.extend(20u16.to_le_bytes());
            directory.extend(0u16.to_le_bytes());
            directory.extend(method.to_le_bytes());
            directory.extend([0; 8]);
            directory.extend((packed.len() as u32).to_le_bytes());
            directory.extend((held.len() as u32).to_le_bytes());
            directory.extend((name.len() as u16).to_le_bytes());
            directory.extend([0; 12]);
            directory.extend(at.to_le_bytes());
            directory.extend(name.as_bytes());
        }
        let start = zip.len() as u32;
        zip.extend(&directory);
        zip.extend([0x50, 0x4B, 5, 6, 0, 0, 0, 0]);
        zip.extend((parts.len() as u16).to_le_bytes());
        zip.extend((parts.len() as u16).to_le_bytes());
        zip.extend((directory.len() as u32).to_le_bytes());
        zip.extend(start.to_le_bytes());
        zip.extend(0u16.to_le_bytes());
        zip
    }

    /// The document `bytes` is (of `kind`), written to a file and read for `words`.
    fn read(kind: &str, bytes: &[u8], words: &[&str]) -> Searched {
        read_while(kind, bytes, words, &|| true).0
    }

    /// The document `bytes` is (of `kind`), read for `words` while `going` says the search goes on: what it came to,
    /// and how many of its bytes were read.
    fn read_while(kind: &str, bytes: &[u8], words: &[&str], going: &dyn Fn() -> bool) -> (Searched, usize) {
        let folder = std::env::temp_dir().join(format!("glance-documents-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        static WRITTEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = folder.join(format!("{}.{kind}", WRITTEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::File::create(&path).unwrap().write_all(bytes).unwrap();
        let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        let bytes_read = std::cell::Cell::new(0);
        let came = searched(&path, made(kind).unwrap(), &mut Words::new(&words), &mut vec![0u8; 4096], going, &|n| bytes_read.set(bytes_read.get() + n));
        let _ = std::fs::remove_file(&path);
        (came, bytes_read.get())
    }

    /// A package's relationships, naming `main` the document itself.
    fn package(main: &str) -> String {
        format!(r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="{main}"/></Relationships>"#)
    }

    const WORD_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer1.xml"/></Relationships>"#;

    /// A Word document's paragraphs are read as they are written, a word cut between runs met, its entities read;
    /// its footers after its body; what is not text (the field codes, a zip's comment) not looked at.
    #[test]
    fn a_word_document_is_read_by_its_paragraphs() {
        let body = r#"<?xml version="1.0"?><w:document xmlns:w="w"><w:body><w:p><w:r><w:t>第一段</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">讨论下一年度</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>预算</w:t></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:t>&amp;分配&#x4E00;</w:t></w:r></w:p></w:body></w:document>"#;
        let footer = r#"<w:ftr xmlns:w="w"><w:p><w:r><w:t>机密 Draft</w:t></w:r></w:p></w:ftr>"#;
        for deflated in [true, false] {
            let docx = zipped(&[("_rels/.rels", &package("word/document.xml")), ("word/document.xml", body), ("word/_rels/document.xml.rels", WORD_RELS), ("word/footer1.xml", footer)], deflated);
            assert_eq!(read("docx", &docx, &["年度预算"]), Searched::Met(Place::Paragraph, "讨论下一年度预算&分配一".into()));
            assert_eq!(read("docx", &docx, &["draft"]), Searched::Met(Place::Paragraph, "机密 Draft".into()));
            assert_eq!(read("docx", &docx, &["预算", "机密"]), Searched::Met(Place::Paragraph, "讨论下一年度预算&分配一".into()));
            assert_eq!(read("docx", &docx, &["page"]), Searched::Not);
        }
        assert_eq!(read("docx", b"not a zip at all", &["x"]), Searched::Unread);
        assert_eq!(read("docx", b"", &["x"]), Searched::Not);
    }

    /// A presentation's slides are told by the order it shows them in, its notes with each.
    #[test]
    fn a_presentation_is_read_by_its_slides() {
        let shown = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst></p:presentation>"#;
        let rels = r#"<Relationships><Relationship Id="rId2" Type="x/slide" Target="slides/slide1.xml"/><Relationship Id="rId3" Type="x/slide" Target="/ppt/slides/slide2.xml"/></Relationships>"#;
        let slide = |text: &str| format!(r#"<p:sld xmlns:a="a"><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r><a:br/><a:r><a:t>下一行</a:t></a:r></a:p></p:txBody></p:sld>"#);
        let notes_rels = r#"<Relationships><Relationship Id="rId1" Type="x/notesSlide" Target="../notesSlides/notesSlide1.xml"/></Relationships>"#;
        let notes = r#"<p:notes xmlns:a="a"><a:p><a:r><a:t>讲稿里的预算</a:t></a:r></a:p></p:notes>"#;
        let (first, second) = (slide("开场"), slide("年度预算"));
        let pptx = zipped(
            &[("_rels/.rels", &package("ppt/presentation.xml")), ("ppt/presentation.xml", shown), ("ppt/_rels/presentation.xml.rels", rels), ("ppt/slides/slide1.xml", &second), ("ppt/slides/slide2.xml", &first), ("ppt/slides/_rels/slide1.xml.rels", notes_rels), ("ppt/notesSlides/notesSlide1.xml", notes)],
            true,
        );
        assert_eq!(read("pptx", &pptx, &["年度预算"]), Searched::Met(Place::Slide(2), "年度预算 下一行".into()));
        assert_eq!(read("pptx", &pptx, &["开场"]), Searched::Met(Place::Slide(1), "开场 下一行".into()));
        assert_eq!(read("pptx", &pptx, &["讲稿"]), Searched::Met(Place::Slide(2), "讲稿里的预算".into()));
    }

    /// A workbook's rows are told by sheet and row, each its cells' values: shared strings (their runs, not how they
    /// are read aloud), strings inline, numbers.
    #[test]
    fn a_workbook_is_read_by_its_rows() {
        let book = r#"<workbook xmlns:r="r"><sheets><sheet name="汇总" sheetId="1" r:id="rId1"/><sheet name="明细" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
        let rels = r#"<Relationships><Relationship Id="rId1" Type="x/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="x/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="x/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#;
        let shared = r#"<sst><si><t>年度</t></si><si><r><t>预</t></r><r><t>算</t></r><rPh><t>よさん</t></rPh></si><si/></sst>"#;
        let first = r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row></sheetData></worksheet>"#;
        let second = r#"<worksheet><sheetData><row r="1"><c r="A1"><v>1</v></c></row><row r="7"><c r="A7" t="s"><v>1</v></c><c r="B7"><f>SUM(B1:B6)</f><v>2027</v></c><c r="C7" t="inlineStr"><is><t>草案</t></is></c></row></sheetData></worksheet>"#;
        let xlsx = zipped(&[("_rels/.rels", &package("xl/workbook.xml")), ("xl/workbook.xml", book), ("xl/_rels/workbook.xml.rels", rels), ("xl/sharedStrings.xml", shared), ("xl/worksheets/sheet1.xml", first), ("xl/worksheets/sheet2.xml", second)], true);
        let row = |sheet: &str, row| Place::Row { sheet: sheet.into(), row };
        assert_eq!(read("xlsx", &xlsx, &["预算", "2027"]), Searched::Met(row("明细", 7), "预算 · 2027 · 草案".into()));
        assert_eq!(read("xlsx", &xlsx, &["年度"]), Searched::Met(row("汇总", 1), "年度".into()));
        assert_eq!(read("xlsx", &xlsx, &["よさん"]), Searched::Not);
        assert_eq!(read("xlsx", &xlsx, &["sum"]), Searched::Not);
    }

    /// OpenDocument's: a text's paragraphs (spaces as it counts them), a spreadsheet's rows (repeated ones counted).
    #[test]
    fn an_open_document_is_read_as_it_is_made() {
        let text = r#"<office:document-content xmlns:text="t"><office:body><office:text><text:p>年度<text:s text:c="2"/>预算<text:span>草案</text:span></text:p></office:text></office:body></office:document-content>"#;
        assert_eq!(read("odt", &zipped(&[("content.xml", text)], true), &["预算草案"]), Searched::Met(Place::Paragraph, "年度  预算草案".into()));
        let sheet = r#"<office:document-content xmlns:table="t" xmlns:text="x"><office:body><office:spreadsheet><table:table table:name="表一"><table:table-row table:number-rows-repeated="3"><table:table-cell/></table:table-row><table:table-row><table:table-cell><text:p>年度</text:p></table:table-cell><table:table-cell><text:p>预算</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#;
        assert_eq!(read("ods", &zipped(&[("content.xml", sheet)], true), &["预算"]), Searched::Met(Place::Row { sheet: "表一".into(), row: 4 }, "年度 · 预算".into()));
    }

    /// Text and tags cut between the pieces read are read whole.
    #[test]
    fn xml_cut_between_pieces_is_read_whole() {
        let xml = format!("<a x='1>2'>{}&amp;<![CDATA[<raw>]]><!-- <b> --><b/></a>", "字".repeat(3000));
        for piece in [1, 2, 3, 7, 4096] {
            let mut events = Vec::new();
            let came = scanned(xml.as_bytes(), &mut vec![0u8; piece], &|| true, |event| {
                events.push(match event {
                    Event::Open(name, attributes) => format!("open {} {}", String::from_utf8_lossy(name), attribute(attributes, b"x", false).unwrap_or_default()),
                    Event::Empty(name, _) => format!("empty {}", String::from_utf8_lossy(name)),
                    Event::Close(name) => format!("close {}", String::from_utf8_lossy(name)),
                    Event::Text(raw, cdata) => {
                        let mut text = String::new();
                        unescaped_into(raw, cdata, &mut text);
                        format!("text {text}")
                    }
                });
                None
            });
            assert!(matches!(came, Scanned::Through));
            let texts: String = events.iter().filter_map(|event| event.strip_prefix("text ")).collect();
            assert_eq!(texts, format!("{}&<raw>", "字".repeat(3000)), "piece {piece}");
            assert_eq!(events.first().unwrap(), "open a 1>2");
            assert_eq!(&events[events.len() - 2..], ["empty b", "close a"]);
        }
    }

    /// The document `GLANCE_TEST_DOCUMENT` names read for the words in `GLANCE_TEST_WORDS` (by hand: a document of
    /// this PC's).
    #[test]
    #[ignore = "reads a document of this PC's"]
    fn a_document_of_this_pc_is_read() {
        let Ok(path) = std::env::var("GLANCE_TEST_DOCUMENT") else { return };
        let words: Vec<String> = std::env::var("GLANCE_TEST_WORDS").unwrap_or_else(|_| "年度预算".into()).split_whitespace().map(str::to_lowercase).collect();
        let path = Path::new(&path);
        let kind = path.extension().unwrap().to_string_lossy().to_lowercase();
        println!("{:?}", searched(path, made(&kind).unwrap(), &mut Words::new(&words), &mut vec![0u8; 256 << 10], &|| true, &|_| {}));
    }

    /// A document cut short anywhere, or with any of its bytes changed, is read as far as it can be, or not read: never
    /// taken for more than it holds (Glance would end where reading it panicked).
    #[test]
    fn a_broken_document_is_read_as_far_as_it_is_whole() {
        let body = r#"<w:document><w:body><w:p><w:r><w:t>讨论&amp;年度预算&#x4E00;</w:t></w:r></w:p><w:p><w:r><w:t><![CDATA[a<b]]></w:t></w:r></w:p></w:body></w:document>"#;
        let book = r#"<workbook xmlns:r="r"><sheets><sheet name="表" r:id="rId1"/></sheets></workbook>"#;
        let book_rels = r#"<Relationships><Relationship Id="rId1" Type="x/worksheet" Target="s.xml"/><Relationship Id="rId2" Type="x/sharedStrings" Target="t.xml"/></Relationships>"#;
        let sheet = r#"<worksheet><sheetData><row r="3"><c t="s"><v>0</v></c><c><v>99999999999999999999</v></c><c t="s"><v>7</v></c></row></sheetData></worksheet>"#;
        let documents = [
            ("docx", zipped(&[("_rels/.rels", &package("word/document.xml")), ("word/document.xml", body), ("word/_rels/document.xml.rels", WORD_RELS)], true)),
            ("xlsx", zipped(&[("_rels/.rels", &package("xl/workbook.xml")), ("xl/workbook.xml", book), ("xl/_rels/workbook.xml.rels", book_rels), ("xl/s.xml", sheet), ("xl/t.xml", "<sst><si><t>年度预算</t></si></sst>")], true)),
            ("odt", zipped(&[("content.xml", "<office:document-content><office:body><text:p>年度<text:s text:c=\"99999999999\"/>年度预算</text:p></office:body></office:document-content>")], false)),
        ];
        let mut seed = 0x9E37_79B9_u32;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize
        };
        for (kind, whole) in &documents {
            assert!(matches!(read(kind, whole, &["年度预算"]), Searched::Met(..)), "{kind}");
            for cut in (0..whole.len()).step_by(7) {
                let _ = read(kind, &whole[..cut], &["年度预算"]);
            }
            for _ in 0..300 {
                let mut changed = whole.clone();
                for _ in 0..1 + random() % 4 {
                    let at = random() % changed.len();
                    changed[at] = random() as u8;
                }
                let _ = read(kind, &changed, &["年度预算"]);
            }
        }
    }

    /// Entities are read wherever the characters round them end, an `&` that begins none kept as it is.
    #[test]
    fn entities_are_read_among_any_characters() {
        let mut text = String::new();
        unescaped_into("&amp;&amp;\u{f0f3}  and &lt;预算&gt; &#x4E00;&#19968; & &bogus; &amp".as_bytes(), false, &mut text);
        assert_eq!(text, "&&\u{f0f3}  and <预算> 一一 & &bogus; &amp");
        let mut text = String::new();
        unescaped_into("&预算预算预算预算;".as_bytes(), false, &mut text);
        assert_eq!(text, "&预算预算预算预算;");
    }

    #[test]
    fn a_relationship_s_target_is_named_within_the_zip() {
        assert_eq!(within(&["ppt", "slides"], "../notesSlides/notesSlide1.xml"), "ppt/notesSlides/notesSlide1.xml");
        assert_eq!(within(&["ppt"], "slides/slide1.xml"), "ppt/slides/slide1.xml");
        assert_eq!(within(&["ppt"], "/ppt/slides/slide2.xml"), "ppt/slides/slide2.xml");
        assert_eq!(within(&[], "word/document.xml"), "word/document.xml");
    }

    /// A relationship named over and over is not copied for each time it is: a target a megabyte long, a part the zip
    /// does not hold, named by twenty thousand slides is passed over, and a slide named three times is read once, told
    /// by its first place.
    #[test]
    fn a_part_named_often_is_kept_once_and_read_once() {
        let long = "x".repeat(1 << 20);
        let rels = format!(r#"<Relationships><Relationship Id="r1" Type="x/slide" Target="{long}"/><Relationship Id="r2" Type="x/slide" Target="slides/slide1.xml"/></Relationships>"#);
        let shown = format!("<p:presentation><p:sldIdLst>{}{}</p:sldIdLst></p:presentation>", r#"<p:sldId r:id="r1"/>"#.repeat(20_000), r#"<p:sldId r:id="r2"/>"#.repeat(3));
        let slide = "<p:sld><a:p><a:r><a:t>年度预算</a:t></a:r></a:p></p:sld>";
        let package = package("ppt/presentation.xml");
        let parts = [("_rels/.rels", package.as_str()), ("ppt/presentation.xml", &shown), ("ppt/_rels/presentation.xml.rels", &rels), ("ppt/slides/slide1.xml", slide)];
        let pptx = zipped(&parts, true);
        assert_eq!(read("pptx", &pptx, &["年度预算"]), Searched::Met(Place::Slide(20_001), "年度预算".into()));
        let packed: usize = parts.iter().map(|(_, held)| miniz_oxide::deflate::compress_to_vec(held.as_bytes(), 6).len()).sum();
        assert_eq!(read_while("pptx", &pptx, &["草案"], &|| true), (Searched::Not, packed));
    }

    /// What a tag, a comment, a CDATA section or a quoted value not yet ended holds is held only so far (XML holding
    /// more is not read), what is shorter is read whole however many pieces it takes, and an `&` with no `;` after it
    /// does not keep a long text from being told in parts.
    #[test]
    fn what_is_not_ended_is_held_only_so_far() {
        let scan = |begun: &str, length: usize, ended: &str, piece: usize| {
            let from = begun.as_bytes().chain(std::io::repeat(b'x').take(length as u64)).chain(ended.as_bytes());
            let (mut texts, mut longest) = (0, 0);
            let came = scanned(from, &mut vec![0u8; piece], &|| true, |event| {
                if let Event::Text(text, _) = event {
                    texts += text.len();
                    longest = longest.max(text.len());
                }
                None
            });
            (came, texts, longest)
        };
        for (begun, ended) in [("<a><!--", "--></a>"), ("<a><![CDATA[", "]]></a>"), ("<a b=\"", "\"/></a>"), ("<a ", "/></a>")] {
            assert!(matches!(scan(begun, TOKEN_MOST + (1 << 20), ended, 64 << 10).0, Scanned::Broken), "{begun}");
            let (came, texts, _) = scan(begun, TOKEN_MOST - (1 << 20), ended, 4096);
            assert!(matches!(came, Scanned::Through), "{begun}");
            assert_eq!(texts, if begun.contains("CDATA") { TOKEN_MOST - (1 << 20) } else { 0 }, "{begun}");
        }
        let (came, texts, longest) = scan("<a>&", 3 * TEXT_MOST, "</a>", 64 << 10);
        assert!(matches!(came, Scanned::Through));
        assert_eq!(texts, 3 * TEXT_MOST + 1);
        assert!(longest <= TEXT_MOST + (64 << 10), "{longest}");
    }

    /// A workbook's cell, or a string its cells share, longer than any a workbook holds is not read, nor are more
    /// strings, or more of their text, than one holds.
    #[test]
    fn a_workbook_holding_more_than_one_can_is_not_read() {
        let book = r#"<workbook xmlns:r="r"><sheets><sheet name="表" r:id="rId1"/></sheets></workbook>"#;
        let rels = r#"<Relationships><Relationship Id="rId1" Type="x/worksheet" Target="s.xml"/><Relationship Id="rId2" Type="x/sharedStrings" Target="t.xml"/></Relationships>"#;
        let xlsx = |sheet: &str, shared: &str| zipped(&[("_rels/.rels", &package("xl/workbook.xml")), ("xl/workbook.xml", book), ("xl/_rels/workbook.xml.rels", rels), ("xl/s.xml", sheet), ("xl/t.xml", shared)], true);
        let long = "预".repeat(CELL_MOST / 3 + 1);
        let inline = format!(r#"<worksheet><sheetData><row r="1"><c t="inlineStr"><is><t>{long}</t></is></c></row></sheetData></worksheet>"#);
        let shared = r#"<worksheet><sheetData><row r="1"><c t="s"><v>0</v></c></row></sheetData></worksheet>"#;
        assert_eq!(read("xlsx", &xlsx(&inline, "<sst/>"), &["算"]), Searched::Unread);
        assert_eq!(read("xlsx", &xlsx(shared, &format!("<sst><si><t>{long}</t></si></sst>")), &["算"]), Searched::Unread);
        assert_eq!(read("xlsx", &xlsx(shared, "<sst><si><t>年度预算</t></si></sst>"), &["预算"]), Searched::Met(Place::Row { sheet: "表".into(), row: 1 }, "年度预算".into()));
        let mut strings = Shared::default();
        for _ in 0..SHARED_COUNT_MOST {
            strings.begin();
            assert!(strings.end());
        }
        assert!(!strings.end());
        let mut strings = Shared::default();
        let most = "x".repeat(CELL_MOST);
        for _ in 0..SHARED_MOST / CELL_MOST {
            strings.begin();
            assert!(strings.write(most.as_bytes(), true) && strings.end());
        }
        assert!(!strings.write(b"x", true));
        assert_eq!(strings.get(1).map(str::len), Some(CELL_MOST));
    }

    /// Parts are found in the zip by their names in any case, at once among thousands, slides naming parts it does
    /// not hold passed over (the slides after still told by their places), and a presentation's reading ends where the
    /// search ends.
    #[test]
    fn slides_are_found_at_once_and_their_reading_ends_with_the_search() {
        let mut rels = String::from("<Relationships>");
        let mut shown = String::from("<p:presentation><p:sldIdLst>");
        for missing in 0..20_000 {
            rels += &format!(r#"<Relationship Id="m{missing}" Type="x/slide" Target="slides/missing{missing}.xml"/>"#);
            shown += &format!(r#"<p:sldId r:id="m{missing}"/>"#);
        }
        let mut slides = Vec::new();
        for number in 1..=50 {
            rels += &format!(r#"<Relationship Id="s{number}" Type="x/slide" Target="slides/slide{number}.xml"/>"#);
            shown += &format!(r#"<p:sldId r:id="s{number}"/>"#);
            let text = if number == 50 { "年度预算" } else { "开场" };
            slides.push((format!("PPT/Slides/Slide{number}.XML"), format!("<p:sld><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:sld>")));
        }
        rels += "</Relationships>";
        shown += "</p:sldIdLst></p:presentation>";
        let package = package("ppt/presentation.xml");
        let images: Vec<String> = (0..3000).map(|image| format!("ppt/media/image{image}.png")).collect();
        let mut parts: Vec<(&str, &str)> = vec![("_rels/.rels", &package), ("ppt/presentation.xml", &shown), ("ppt/_rels/presentation.xml.rels", &rels)];
        parts.extend(images.iter().map(|image| (image.as_str(), "x")));
        parts.extend(slides.iter().map(|(name, held)| (name.as_str(), held.as_str())));
        let pptx = zipped(&parts, false);
        let asked = std::cell::Cell::new(0);
        let counted = || {
            asked.set(asked.get() + 1);
            true
        };
        assert_eq!(read_while("pptx", &pptx, &["年度预算"], &counted).0, Searched::Met(Place::Slide(20_050), "年度预算".into()));
        // (The search ends as the last slides are read, each asking whether it goes on three times.)
        let most = asked.get() - 30;
        asked.set(0);
        let going = || {
            asked.set(asked.get() + 1);
            asked.get() < most
        };
        assert_eq!(read_while("pptx", &pptx, &["年度预算"], &going).0, Searched::Ended);
    }

    /// An OpenDocument's text is what its body holds, not its styles' (a number's format writes text of its own).
    #[test]
    fn an_open_document_s_styles_are_not_its_text() {
        let sheet = r#"<office:document-content><office:automatic-styles><number:currency-style style:name="N1"><number:text>USD</number:text></number:currency-style></office:automatic-styles><office:body><office:spreadsheet><table:table table:name="S"><table:table-row><table:table-cell><text:p>Budget</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#;
        let ods = zipped(&[("content.xml", sheet)], true);
        assert_eq!(read("ods", &ods, &["usd"]), Searched::Not);
        assert_eq!(read("ods", &ods, &["budget"]), Searched::Met(Place::Row { sheet: "S".into(), row: 1 }, "Budget".into()));
    }

    /// A presentation's page holding nothing, written opened and closed at once, is a page as well.
    #[test]
    fn an_empty_page_is_counted() {
        let shown = r#"<office:document-content><office:body><office:presentation><draw:page draw:name="Blank"/><draw:page><draw:frame><draw:text-box><text:p>Budget</text:p></draw:text-box></draw:frame></draw:page></office:presentation></office:body></office:document-content>"#;
        assert_eq!(read("odp", &zipped(&[("content.xml", shown)], true), &["budget"]), Searched::Met(Place::Slide(2), "Budget".into()));
    }

    /// The document itself is the part the package says it is, wherever it is (its relationships beside it), and a
    /// package saying none the zip holds is not read.
    #[test]
    fn the_document_is_the_part_its_package_names() {
        let body = r#"<w:document><w:body><w:p><w:r><w:t>年度预算</w:t></w:r></w:p></w:body></w:document>"#;
        let footer = r#"<w:ftr><w:p><w:r><w:t>机密</w:t></w:r></w:p></w:ftr>"#;
        let docx = |package: &str| zipped(&[("_rels/.rels", package), ("Document.XML", body), ("_rels/document.xml.rels", WORD_RELS), ("footer1.xml", footer)], true);
        assert_eq!(read("docx", &docx(&package("document.xml")), &["年度预算"]), Searched::Met(Place::Paragraph, "年度预算".into()));
        assert_eq!(read("docx", &docx(&package("/document.xml")), &["机密"]), Searched::Met(Place::Paragraph, "机密".into()));
        assert_eq!(read("docx", &docx(&package("word/document.xml")), &["年度预算"]), Searched::Unread);
        assert_eq!(read("docx", &docx("<Relationships/>"), &["年度预算"]), Searched::Unread);
        let unpackaged = zipped(&[("word/document.xml", body)], true);
        assert_eq!(read("docx", &unpackaged, &["年度预算"]), Searched::Unread);
    }

    /// A zip's comment holding what looks like the end of its central directory does not hide its entries.
    #[test]
    fn a_zip_s_comment_is_not_taken_for_its_end() {
        let body = r#"<w:document><w:body><w:p><w:r><w:t>年度预算</w:t></w:r></w:p></w:body></w:document>"#;
        let docx = zipped(&[("_rels/.rels", &package("word/document.xml")), ("word/document.xml", body)], true);
        let commented = |comment: &[u8]| {
            let mut zip = docx.clone();
            let length = zip.len();
            zip[length - 2..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
            zip.extend(comment);
            zip
        };
        let mut false_end = vec![0x50, 0x4B, 5, 6];
        false_end.extend([0; 18]);
        assert_eq!(read("docx", &commented(&false_end), &["年度预算"]), Searched::Met(Place::Paragraph, "年度预算".into()));
        false_end[20] = 9;
        false_end.extend(b"and more");
        assert_eq!(read("docx", &commented(&false_end), &["年度预算"]), Searched::Met(Place::Paragraph, "年度预算".into()));
        let mut moved = docx.clone();
        let length = moved.len();
        moved[length - 6..length - 2].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(read("docx", &moved, &["年度预算"]), Searched::Unread);
        // (A record in the comment saying a directory of nothing, ending where the record begins, is passed over too.)
        let mut empty = vec![0x50, 0x4B, 5, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        empty.extend((docx.len() as u32).to_le_bytes());
        empty.extend([0, 0]);
        assert_eq!(read("docx", &commented(&empty), &["年度预算"]), Searched::Met(Place::Paragraph, "年度预算".into()));
    }

    /// A ZIP64 zip's records are found where its comment is as long as a comment can be, its locator before the
    /// furthest the end's record can be from the file's end.
    #[test]
    fn a_zip64_zip_with_the_longest_comment_is_read() {
        let body = r#"<w:document><w:body><w:p><w:r><w:t>年度预算</w:t></w:r></w:p></w:body></w:document>"#;
        let mut zip = zipped(&[("_rels/.rels", &package("word/document.xml")), ("word/document.xml", body)], true);
        let end = zip.split_off(zip.len() - 22);
        let (count, size, start) = (u64::from(le16(&end, 10).unwrap()), u64::from(le32(&end, 12).unwrap()), u64::from(le32(&end, 16).unwrap()));
        let record_at = zip.len() as u64;
        zip.extend([0x50, 0x4B, 6, 6]);
        zip.extend(44u64.to_le_bytes());
        zip.extend([45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        for value in [count, count, size, start] {
            zip.extend(value.to_le_bytes());
        }
        zip.extend([0x50, 0x4B, 6, 7, 0, 0, 0, 0]);
        zip.extend(record_at.to_le_bytes());
        zip.extend(1u32.to_le_bytes());
        zip.extend([0x50, 0x4B, 5, 6, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        zip.extend(vec![b'c'; 0xFFFF]);
        assert_eq!(read("docx", &zip, &["年度预算"]), Searched::Met(Place::Paragraph, "年度预算".into()));
    }

    /// A byte order mark cut between the pieces read is read as one, whatever follows it.
    #[test]
    fn a_byte_order_mark_cut_between_pieces_is_read() {
        for xml in ["\u{FEFF}<a>年度</a>", "\u{FEFF} 年度<a/>", "\u{FEFF}年度"] {
            for piece in [1, 2, 3, 4096] {
                let mut text = String::new();
                let came = scanned(xml.as_bytes(), &mut vec![0u8; piece], &|| true, |event| {
                    if let Event::Text(raw, cdata) = event {
                        unescaped_into(raw, cdata, &mut text);
                    }
                    None
                });
                assert!(matches!(came, Scanned::Through), "{xml} {piece}");
                assert_eq!(text.trim(), "年度", "{xml} {piece}");
            }
        }
    }

    /// The document `bytes` is (of `kind`) read for `words`, its parts holding `inflated` bytes at most, the text it
    /// hands to its words `told` bytes at most.
    fn read_within(kind: &str, bytes: &[u8], words: &[&str], inflated: u64, told: usize) -> Searched {
        let path = std::env::temp_dir().join(format!("glance-documents-{}-within-{inflated}-{told}.{kind}", std::process::id()));
        std::fs::File::create(&path).unwrap().write_all(bytes).unwrap();
        let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        let came = searched_within(&path, made(kind).unwrap(), &mut Words::new(&words), &mut vec![0u8; 4096], &|| true, &|_| {}, inflated, told);
        let _ = std::fs::remove_file(&path);
        came
    }

    /// A string the cells share, named by cell after cell, is looked at as often as it is named, as far as a
    /// document's text handed to be looked at goes: past that it is not read, and whether the search goes on is asked
    /// as it is handed.
    #[test]
    fn what_a_document_hands_to_be_looked_at_is_bounded() {
        let book = r#"<workbook xmlns:r="r"><sheets><sheet name="表" r:id="rId1"/></sheets></workbook>"#;
        let rels = r#"<Relationships><Relationship Id="rId1" Type="x/worksheet" Target="s.xml"/><Relationship Id="rId2" Type="x/sharedStrings" Target="t.xml"/></Relationships>"#;
        let cells = r#"<c t="s"><v>0</v></c>"#.repeat(10);
        let sheet = format!(r#"<worksheet><sheetData><row r="1">{cells}</row></sheetData></worksheet>"#);
        let shared = format!("<sst><si><t>{}</t></si></sst>", "x".repeat(CELL_MOST - 16));
        let xlsx = zipped(&[("_rels/.rels", &package("xl/workbook.xml")), ("xl/workbook.xml", book), ("xl/_rels/workbook.xml.rels", rels), ("xl/s.xml", &sheet), ("xl/t.xml", &shared)], true);
        assert_eq!(read_within("xlsx", &xlsx, &["预算"], INFLATED_MOST, 32 << 20), Searched::Not);
        assert_eq!(read_within("xlsx", &xlsx, &["预算"], INFLATED_MOST, 5 << 20), Searched::Unread);
        let wanted = ["预算".to_string()];
        let mut words = Words::new(&wanted);
        let mut told = Told { gathered: Gathered::new(&mut words), left: usize::MAX, unasked: 0, going: &|| false };
        let text = "x".repeat(ASK_EVERY / 2);
        assert_eq!(told.add(&text, &Place::Paragraph), None);
        assert_eq!(told.add(&text, &Place::Paragraph), Some(Searched::Ended));
    }

    /// A document's parts are inflated only so far, all of them together, and no two of its entries are read from
    /// the same bytes (as many names as a zip can hold could each name one part, to have it read again and again).
    #[test]
    fn a_document_s_parts_are_read_only_so_far_and_once() {
        let body = format!(r#"<w:document><w:body><w:p><w:r><w:t>{}年度预算</w:t></w:r></w:p></w:body></w:document>"#, "x".repeat(5000));
        let docx = zipped(&[("_rels/.rels", &package("word/document.xml")), ("word/document.xml", &body)], true);
        assert!(matches!(read_within("docx", &docx, &["年度预算"], INFLATED_MOST, TOLD_MOST), Searched::Met(..)));
        assert_eq!(read_within("docx", &docx, &["年度预算"], 4000, TOLD_MOST), Searched::Unread);
        let shown = r#"<p:presentation><p:sldIdLst><p:sldId r:id="r1"/><p:sldId r:id="r2"/></p:sldIdLst></p:presentation>"#;
        let rels = r#"<Relationships><Relationship Id="r1" Type="x/slide" Target="slides/slide1.xml"/><Relationship Id="r2" Type="x/slide" Target="slides/slide2.xml"/></Relationships>"#;
        let slide = "<p:sld><a:p><a:r><a:t>年度预算</a:t></a:r></a:p></p:sld>";
        let mut pptx = zipped(&[("_rels/.rels", &package("ppt/presentation.xml")), ("ppt/presentation.xml", shown), ("ppt/_rels/presentation.xml.rels", rels), ("ppt/slides/slide1.xml", slide), ("ppt/slides/slide2.xml", slide)], false);
        assert_eq!(read("pptx", &pptx, &["年度预算"]), Searched::Met(Place::Slide(1), "年度预算".into()));
        // (The second slide's entry made to name the first's bytes.)
        let length = pptx.len();
        let mut at = le32(&pptx, length - 6).unwrap() as usize;
        let mut places = HashMap::new();
        while pptx[at..at + 4] == [0x50, 0x4B, 1, 2] {
            let name_length = usize::from(le16(&pptx, at + 28).unwrap());
            places.insert(String::from_utf8(pptx[at + 46..at + 46 + name_length].to_vec()).unwrap(), at + 42);
            at += 46 + name_length;
        }
        let first = le32(&pptx, places["ppt/slides/slide1.xml"]).unwrap();
        let second = places["ppt/slides/slide2.xml"];
        pptx[second..second + 4].copy_from_slice(&first.to_le_bytes());
        assert_eq!(read("pptx", &pptx, &["年度预算"]), Searched::Unread);
    }

    /// A part's relationships named from a folder deeper than any document's are not resolved one by one for as long
    /// as that takes: the document is not read.
    #[test]
    fn relationships_from_a_folder_too_deep_are_not_read() {
        let folder = "a/".repeat(30_000);
        let main = format!("{folder}d.xml");
        let rels: String = (0..60_000).map(|n| format!(r#"<Relationship Id="r{n}" Type="x/footer" Target="f{n}.xml"/>"#)).collect();
        let rels = format!("<Relationships>{rels}</Relationships>");
        let body = r#"<w:document><w:body><w:p><w:r><w:t>年度预算</w:t></w:r></w:p></w:body></w:document>"#;
        let docx = zipped(&[("_rels/.rels", &package(&main)), (&main, body), (&format!("{folder}_rels/d.xml.rels"), &rels)], true);
        assert_eq!(read("docx", &docx, &["年度预算"]), Searched::Unread);
    }
}
