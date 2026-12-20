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
use std::collections::HashMap;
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

/// The document at `path`, made by `made`, read for `words` (`going` asked as it is read, `read` told how many bytes
/// of it each piece was).
pub(super) fn searched(path: &Path, made: Made, words: &mut Words, piece: &mut [u8], going: &dyn Fn() -> bool, read: &dyn Fn(usize)) -> Searched {
    let Ok(file) = File::open(path) else { return Searched::Unread };
    // (One that holds nothing holds no words: it is read, as a text file holding nothing is.)
    if file.metadata().is_ok_and(|held| held.len() == 0) {
        return Searched::Not;
    }
    let Some(mut zip) = Zip::open(file) else { return Searched::Unread };
    let mut reading = Reading { zip: &mut zip, piece, going, read, words: Gathered::new(words) };
    let came = match made {
        Made::Word => reading.word(),
        Made::Excel => reading.excel(),
        Made::PowerPoint => reading.powerpoint(),
        Made::OpenText | Made::OpenSheet | Made::OpenSlides => reading.open_document(made),
    };
    match came {
        Came::Met(met) => met,
        Came::Through => reading.words.words.ended(),
        Came::Unread => Searched::Unread,
        Came::Ended => Searched::Ended,
    }
}

/// What reading a part of a document came to: the words met (what the search of the file comes to), read through, it
/// could not be read, or the search ended.
enum Came {
    Met(Searched),
    Through,
    Unread,
    Ended,
}

/// A document being read: its zip, a piece to read it a piece at a time, and its words gathered.
struct Reading<'r, 'w, 'a> {
    zip: &'r mut Zip,
    piece: &'r mut [u8],
    going: &'r dyn Fn() -> bool,
    read: &'r dyn Fn(usize),
    words: Gathered<'w, 'a>,
}

/// What `each` says of an XML event: to go on, or what reading came to.
type Said = Option<Searched>;

impl Reading<'_, '_, '_> {
    /// The part named `name` read through, each of its events told to `each` (until it says what reading came to).
    fn part(&mut self, name: &str, mut each: impl FnMut(&mut Gathered, Event) -> Said) -> Came {
        let Some(entry) = self.zip.entry(name) else { return Came::Unread };
        let read = self.read;
        let Some(from) = self.zip.opened(&entry, read) else { return Came::Unread };
        let words = &mut self.words;
        match scanned(from, self.piece, self.going, |event| each(words, event)) {
            Scanned::Through => Came::Through,
            Scanned::Said(met) => Came::Met(met),
            Scanned::Broken => Came::Unread,
            Scanned::Ended => Came::Ended,
        }
    }

    /// The part named `name`, where there is one, read through as `part` reads it.
    fn part_if_any(&mut self, name: &str, each: impl FnMut(&mut Gathered, Event) -> Said) -> Came {
        if self.zip.entry(name).is_some() {
            self.part(name, each)
        } else {
            Came::Through
        }
    }

    /// The relationships the part named `name` has (by their ids: their kinds, the last of each's type, and the parts
    /// they name, as names within the zip).
    fn relationships(&mut self, name: &str) -> Option<HashMap<String, (String, String)>> {
        let (folder, file) = name.rsplit_once('/').unwrap_or(("", name));
        let rels = if folder.is_empty() { format!("_rels/{file}.rels") } else { format!("{folder}/_rels/{file}.rels") };
        let mut found = HashMap::new();
        let came = self.part_if_any(&rels, |_, event| {
            if let Event::Open(b"Relationship", attributes) | Event::Empty(b"Relationship", attributes) = event {
                if let (Some(id), Some(target)) = (attribute(attributes, b"Id", false), attribute(attributes, b"Target", false)) {
                    let kind = attribute(attributes, b"Type", false).unwrap_or_default();
                    let kind = kind.rsplit('/').next().unwrap_or_default().to_string();
                    found.insert(id, (kind, within(folder, &target)));
                }
            }
            None
        });
        matches!(came, Came::Through).then_some(found)
    }

    /// A Word document: its body, then its notes, comments, headers and footers, a paragraph at a time.
    fn word(&mut self) -> Came {
        let body = "word/document.xml";
        let mut parts = vec![body.to_string()];
        let Some(related) = self.relationships(body) else { return Came::Unread };
        for kind in ["footnotes", "endnotes", "comments", "header", "footer"] {
            let mut named: Vec<&String> = related.values().filter(|(of, _)| of == kind).map(|(_, part)| part).collect();
            named.sort_by(|a, b| numbered(a).cmp(&numbered(b)).then(a.cmp(b)));
            parts.extend(named.into_iter().cloned());
        }
        for part in parts {
            let mut texts = false;
            let came = self.part_if_any(&part, |words, event| word_event(words, event, &mut texts, &Place::Paragraph));
            if !matches!(came, Came::Through) {
                return came;
            }
        }
        Came::Through
    }

    /// A presentation: its slides in the order it shows them, each's paragraphs, then its notes'.
    fn powerpoint(&mut self) -> Came {
        let shown = "ppt/presentation.xml";
        let Some(related) = self.relationships(shown) else { return Came::Unread };
        let mut slides = Vec::new();
        let came = self.part(shown, |_, event| {
            if let Event::Open(b"sldId", attributes) | Event::Empty(b"sldId", attributes) = event {
                if let Some((_, part)) = attribute(attributes, b"id", true).and_then(|id| related.get(&id)) {
                    slides.push(part.clone());
                }
            }
            None
        });
        if !matches!(came, Came::Through) {
            return came;
        }
        for (number, slide) in slides.iter().enumerate() {
            let at = Place::Slide(number as u32 + 1);
            let notes = self.relationships(slide).and_then(|related| related.into_values().find(|(kind, _)| kind == "notesSlide")).map(|(_, part)| part);
            for part in std::iter::once(slide.clone()).chain(notes) {
                let mut texts = false;
                let came = self.part_if_any(&part, |words, event| word_event(words, event, &mut texts, &at));
                if !matches!(came, Came::Through) {
                    return came;
                }
            }
        }
        Came::Through
    }

    /// A workbook: its sheets in its order, a row at a time, each its cells' values (the strings they share as each
    /// says).
    fn excel(&mut self) -> Came {
        let book = "xl/workbook.xml";
        let Some(related) = self.relationships(book) else { return Came::Unread };
        let mut sheets = Vec::new();
        let came = self.part(book, |_, event| {
            if let Event::Open(b"sheet", attributes) | Event::Empty(b"sheet", attributes) = event {
                if let (Some(name), Some((_, part))) = (attribute(attributes, b"name", false), attribute(attributes, b"id", true).and_then(|id| related.get(&id))) {
                    sheets.push((name, part.clone()));
                }
            }
            None
        });
        if !matches!(came, Came::Through) {
            return came;
        }
        // (The strings the cells share, each its text, its runs' but not what tells how it is read aloud.)
        let mut shared: Vec<String> = Vec::new();
        if let Some((_, part)) = related.values().find(|(kind, _)| kind == "sharedStrings") {
            let (mut string, mut texts, mut aloud) = (String::new(), false, false);
            let came = self.part_if_any(part, |_, event| {
                match event {
                    Event::Open(b"si", _) => string.clear(),
                    Event::Close(b"si") => shared.push(std::mem::take(&mut string)),
                    Event::Empty(b"si", _) => shared.push(String::new()),
                    Event::Open(b"rPh", _) => aloud = true,
                    Event::Close(b"rPh") => aloud = false,
                    Event::Open(b"t", _) => texts = !aloud,
                    Event::Close(b"t") => texts = false,
                    Event::Text(raw, cdata) if texts => unescaped_into(raw, cdata, &mut string),
                    _ => {}
                }
                None
            });
            if !matches!(came, Came::Through) {
                return came;
            }
        }
        for (sheet, part) in sheets {
            let mut cell = Cell::default();
            let mut row = 0u64;
            let mut value = String::new();
            let came = self.part_if_any(&part, |words, event| {
                let at = || Place::Row { sheet: sheet.clone(), row };
                match event {
                    Event::Open(b"row", attributes) | Event::Empty(b"row", attributes) => {
                        row = attribute(attributes, b"r", false).and_then(|r| r.parse().ok()).unwrap_or(row.saturating_add(1));
                    }
                    Event::Close(b"row") => return words.ended(&at()),
                    Event::Open(b"c", attributes) => {
                        cell = Cell { kind: attribute(attributes, b"t", false).unwrap_or_default(), ..Cell::default() };
                        value.clear();
                    }
                    Event::Close(b"c") => {
                        let text = if cell.kind == "s" { value.trim().parse::<usize>().ok().and_then(|at| shared.get(at)).map_or("", String::as_str) } else { value.as_str() };
                        if !text.is_empty() {
                            return put(words, &mut Some(CELLS), text, &at());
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
                    Event::Text(raw, cdata) if cell.value || cell.texts => unescaped_into(raw, cdata, &mut value),
                    _ => {}
                }
                None
            });
            if !matches!(came, Came::Through) {
                return came;
            }
        }
        Came::Through
    }

    /// An OpenDocument: a text's paragraphs, a spreadsheet's rows (each its cells' paragraphs) told by sheet and row,
    /// a presentation's paragraphs told by page.
    fn open_document(&mut self, made: Made) -> Came {
        let sheets = made == Made::OpenSheet;
        let mut sheet = String::new();
        let mut row = 0u64;
        let mut repeats = 0u64;
        let mut page = 0u32;
        // (What is put between a sheet's paragraphs and cells before what follows them in its row.)
        let mut gap: Option<&str> = None;
        self.part("content.xml", |words, event| {
            let at = match made {
                Made::OpenSheet => Place::Row { sheet: sheet.clone(), row },
                Made::OpenSlides => Place::Slide(page),
                _ => Place::Paragraph,
            };
            match event {
                Event::Open(b"table", attributes) if sheets => {
                    sheet = attribute(attributes, b"name", true).unwrap_or_default();
                    row = 0;
                }
                Event::Open(b"table-row", attributes) | Event::Empty(b"table-row", attributes) if sheets => {
                    // (A row repeated is told by the first of it: what it holds is the same.)
                    let repeated: u64 = attribute(attributes, b"number-rows-repeated", true).and_then(|n| n.parse().ok()).unwrap_or(1).max(1);
                    row = row.saturating_add(1);
                    repeats = repeated - 1;
                    if let Event::Empty(..) = event {
                        row = row.saturating_add(repeats);
                    }
                }
                Event::Close(b"table-row") if sheets => {
                    gap = None;
                    row = row.saturating_add(repeats);
                    return words.ended(&at);
                }
                Event::Close(b"table-cell") if sheets => gap = Some(CELLS),
                Event::Close(b"p" | b"h") if sheets => gap = gap.or(Some(" ")),
                Event::Close(b"p" | b"h") => return words.ended(&at),
                Event::Open(b"page", _) if made == Made::OpenSlides => page = page.saturating_add(1),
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

/// What is put between a row's cells.
const CELLS: &str = " · ";

/// `text` added to the paragraph (or row) `at` is in, after the `gap` that is to come before it (taken), where it holds
/// anything before it.
fn put(words: &mut Gathered, gap: &mut Option<&str>, text: &str, at: &Place) -> Said {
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
fn word_event(words: &mut Gathered, event: Event, texts: &mut bool, at: &Place) -> Said {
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

/// The part `target` names, as a relationship of a part in `folder` names it, as its name within the zip.
fn within(folder: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if let Some(absolute) = target.strip_prefix('/') {
        return absolute.to_string();
    } else {
        folder.split('/').filter(|part| !part.is_empty()).collect()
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

/// A zip's file and what its central directory says of its entries.
struct Zip {
    file: File,
    entries: Vec<Entry>,
}

/// A zip's entry: its name, how it is packed (stored or deflated), how many bytes it takes and holds, where its
/// local header is, and whether it is encrypted.
#[derive(Clone, Debug)]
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
    /// ZIP64 one where the sizes do not fit the first).
    fn open(mut file: File) -> Option<Zip> {
        let length = file.seek(SeekFrom::End(0)).ok()?;
        let tail_length = length.min(22 + 0xFFFF);
        file.seek(SeekFrom::Start(length - tail_length)).ok()?;
        let mut tail = vec![0u8; tail_length as usize];
        file.read_exact(&mut tail).ok()?;
        let end = (0..=tail.len().checked_sub(22)?).rev().find(|&at| tail[at..at + 4] == [0x50, 0x4B, 5, 6])?;
        let mut count = u64::from(le16(&tail, end + 10)?);
        let mut size = u64::from(le32(&tail, end + 12)?);
        let mut start = u64::from(le32(&tail, end + 16)?);
        if count == 0xFFFF || size == 0xFFFF_FFFF || start == 0xFFFF_FFFF {
            let locator = end.checked_sub(20)?;
            if tail[locator..locator + 4] != [0x50, 0x4B, 6, 7] {
                return None;
            }
            file.seek(SeekFrom::Start(le64(&tail, locator + 8)?)).ok()?;
            let mut record = [0u8; 56];
            file.read_exact(&mut record).ok()?;
            if record[..4] != [0x50, 0x4B, 6, 6] {
                return None;
            }
            count = le64(&record, 32)?;
            size = le64(&record, 40)?;
            start = le64(&record, 48)?;
        }
        if size > DIRECTORY_MOST {
            return None;
        }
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
        Some(Zip { file, entries })
    }

    /// The entry named `name` (as names are compared within a zip: in any case).
    fn entry(&self, name: &str) -> Option<Entry> {
        self.entries.iter().find(|entry| entry.name.eq_ignore_ascii_case(name)).cloned()
    }

    /// What `entry` holds, as it is read (inflated where it is deflated): `read` told how many of the zip's bytes
    /// each piece read. None where it is encrypted, or packed in another way.
    fn opened<'z>(&'z mut self, entry: &Entry, read: &'z dyn Fn(usize)) -> Option<Box<dyn Read + 'z>> {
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

/// How much text, with no tag after it, is held before it is told in parts.
const TEXT_MOST: usize = 1 << 20;

/// The XML `from` holds, read a piece at a time into `piece` (`going` asked before each), each event told to `each`.
fn scanned(mut from: impl Read, piece: &mut [u8], going: &dyn Fn() -> bool, mut each: impl FnMut(Event) -> Said) -> Scanned {
    let mut held: Vec<u8> = Vec::new();
    let mut at = 0;
    let mut begun = false;
    let mut drained = false;
    loop {
        // Every whole event held told.
        loop {
            let Some(open) = memchr::memchr(b'<', &held[at..]).map(|open| at + open) else {
                // (Text with no tag after it: told when there is no more to come, or in parts where it is long.)
                if held.len() - at > TEXT_MOST || (drained && held.len() > at) {
                    let mut cut = if drained { held.len() } else { held.len() - 16 };
                    while cut > at && cut < held.len() && (held[cut] & 0xC0) == 0x80 {
                        cut -= 1;
                    }
                    if let Some(entity) = memchr::memrchr(b'&', &held[at..cut]).map(|entity| at + entity) {
                        if !held[entity..cut].contains(&b';') && !drained {
                            cut = entity;
                        }
                    }
                    if let Some(said) = each(Event::Text(&held[at..cut], false)) {
                        return Scanned::Said(said);
                    }
                    at = cut;
                }
                break;
            };
            if open > at {
                if let Some(said) = each(Event::Text(&held[at..open], false)) {
                    return Scanned::Said(said);
                }
                at = open;
            }
            let rest = &held[open..];
            let (event, length) = if rest.starts_with(b"<!--") {
                let Some(end) = memchr::memmem::find(rest, b"-->") else { break };
                (None, end + 3)
            } else if rest.starts_with(b"<![CDATA[") {
                let Some(end) = memchr::memmem::find(rest, b"]]>") else { break };
                (Some(Event::Text(&rest[9..end], true)), end + 3)
            } else if rest.len() < 9 && !drained && (b"<![CDATA[".starts_with(rest) || b"<!--".starts_with(rest)) {
                break;
            } else {
                let Some(end) = tag_end(rest) else { break };
                let inside = &rest[1..end];
                (tag(inside), end + 1)
            };
            if let Some(event) = event {
                if let Some(said) = each(event) {
                    return Scanned::Said(said);
                }
            }
            at = open + length;
        }
        if drained {
            return Scanned::Through;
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

/// Where the tag `rest` starts with ends (its `>`, not one within its attributes' quotes), where it is all held.
fn tag_end(rest: &[u8]) -> Option<usize> {
    let mut quote = None;
    for (at, &byte) in rest.iter().enumerate().skip(1) {
        match (quote, byte) {
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(q), _) if byte == q => quote = None,
            (None, b'>') => return Some(at),
            _ => {}
        }
    }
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
        let folder = std::env::temp_dir().join(format!("glance-documents-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        static WRITTEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = folder.join(format!("{}.{kind}", WRITTEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::File::create(&path).unwrap().write_all(bytes).unwrap();
        let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        let came = searched(&path, made(kind).unwrap(), &mut Words::new(&words), &mut vec![0u8; 4096], &|| true, &|_| {});
        let _ = std::fs::remove_file(&path);
        came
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
            let docx = zipped(&[("word/document.xml", body), ("word/_rels/document.xml.rels", WORD_RELS), ("word/footer1.xml", footer)], deflated);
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
            &[("ppt/presentation.xml", shown), ("ppt/_rels/presentation.xml.rels", rels), ("ppt/slides/slide1.xml", &second), ("ppt/slides/slide2.xml", &first), ("ppt/slides/_rels/slide1.xml.rels", notes_rels), ("ppt/notesSlides/notesSlide1.xml", notes)],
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
        let xlsx = zipped(&[("xl/workbook.xml", book), ("xl/_rels/workbook.xml.rels", rels), ("xl/sharedStrings.xml", shared), ("xl/worksheets/sheet1.xml", first), ("xl/worksheets/sheet2.xml", second)], true);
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
        let sheet = r#"<office:document-content xmlns:table="t" xmlns:text="x"><table:table table:name="表一"><table:table-row table:number-rows-repeated="3"><table:table-cell/></table:table-row><table:table-row><table:table-cell><text:p>年度</text:p></table:table-cell><table:table-cell><text:p>预算</text:p></table:table-cell></table:table-row></table:table></office:document-content>"#;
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
            ("docx", zipped(&[("word/document.xml", body), ("word/_rels/document.xml.rels", WORD_RELS)], true)),
            ("xlsx", zipped(&[("xl/workbook.xml", book), ("xl/_rels/workbook.xml.rels", book_rels), ("xl/s.xml", sheet), ("xl/t.xml", "<sst><si><t>年度预算</t></si></sst>")], true)),
            ("odt", zipped(&[("content.xml", "<text:p>年度<text:s text:c=\"99999999999\"/>年度预算</text:p>")], false)),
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
        assert_eq!(within("ppt/slides", "../notesSlides/notesSlide1.xml"), "ppt/notesSlides/notesSlide1.xml");
        assert_eq!(within("ppt", "slides/slide1.xml"), "ppt/slides/slide1.xml");
        assert_eq!(within("ppt", "/ppt/slides/slide2.xml"), "ppt/slides/slide2.xml");
    }
}
