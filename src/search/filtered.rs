//! What documents Glance does not read itself hold, as Windows' own filters read them (the IFilters Windows Search
//! reads them with: Windows' own for PDF, Office's older documents and RTF, others' where they are put in), asked of
//! no index: each file read through as it is searched. A filter is another's code, and may fail on a file as it will:
//! it is run in a process of its own (Glance run as `ASKED`), one for each of the search's readers that has such a
//! file, so what it does cannot take Glance with it. One that ends, or says nothing of a file for `STALL`, is ended,
//! the file counted as not read, and another started for the next.
//!
//! What the process is told, a line at a time: the words (as JSON), then each file's path. What it says of each: `+`
//! as it reads on (often enough to tell it is not stuck), then `met`, a tab and the line shown, `not`, or `unread`.
//! What a filter ends (a line, a paragraph, a section, a chapter) is looked at as a line. A PDF's filter ends each
//! line within a paragraph with a space: between two characters written without spaces (Chinese, Japanese) it is
//! taken away, as the lines read on (see `Joined`).

use super::content::{Gathered, Place, Searched, Words};
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Glance run to read files through Windows' filters, as told on its input (see the module's).
pub const ASKED: &str = "--read-filtered";

/// The kinds of file read through Windows' filters (their extensions, folded): those Windows has its own filters for.
pub(super) const KINDS: &[&str] = &["pdf", "doc", "dot", "rtf", "xls", "xlt", "xlsb", "ppt", "pps", "pot"];

/// How long a filter may say nothing of a file before it is taken to be stuck.
const STALL: Duration = Duration::from_secs(60);
/// How often, while it waits, whether the search is to go on is asked.
const ASKS_EVERY: Duration = Duration::from_millis(250);
/// How often, at most, the process says it reads on.
const BEATS_EVERY: Duration = Duration::from_secs(1);

/// The process reading files through the filters: told on its input, its lines said on a thread of their own.
pub(super) struct Filters {
    child: Child,
    input: ChildStdin,
    said: Receiver<String>,
}

impl Filters {
    /// The process started, told `words`.
    fn started(words: &[String]) -> Option<Filters> {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        let mut child = Command::new(program()?).arg(ASKED).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0).spawn().ok()?;
        crate::ai::statusline::ends_with_this(&child);
        let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return None;
        };
        let (tell, said) = std::sync::mpsc::channel();
        let telling = std::thread::Builder::new().name("glance: filters' lines".into()).spawn(move || {
            for line in std::io::BufReader::new(output).lines() {
                let Ok(line) = line else { return };
                if tell.send(line).is_err() {
                    return;
                }
            }
        });
        if telling.is_err() || writeln!(input, "{}", serde_json::to_string(words).ok()?).and_then(|_| input.flush()).is_err() {
            let _ = child.kill();
            return None;
        }
        Some(Filters { child, input, said })
    }

    fn ended(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The program run as `ASKED`: this one (Glance), or where tests run (their program is not Glance) the Glance
/// `GLANCE_TEST_PROGRAM` names.
fn program() -> Option<std::path::PathBuf> {
    if cfg!(test) {
        return std::env::var_os("GLANCE_TEST_PROGRAM").map(Into::into);
    }
    std::env::current_exe().ok()
}

/// The file at `path` (of `size` bytes) read through the filters for `words` (`filters` started where none are, ended
/// where they fail; `going` asked as it is read, `read` told its size once it is).
pub(super) fn searched(filters: &mut Option<Filters>, path: &Path, size: u64, words: &[String], going: &dyn Fn() -> bool, read: &dyn Fn(usize)) -> Searched {
    // (One that holds nothing holds no words: it is read, as a text file holding nothing is.)
    match std::fs::metadata(path) {
        Ok(held) if held.len() == 0 => return Searched::Not,
        Ok(_) => {}
        Err(_) => return Searched::Unread,
    }
    if filters.is_none() {
        *filters = Filters::started(words);
    }
    let Some(running) = filters.as_mut() else { return Searched::Unread };
    let came = said_of(running, path, going);
    if !matches!(came, Some(Searched::Met(..) | Searched::Not)) {
        if let Some(failed) = filters.take() {
            failed.ended();
        }
    }
    read(size as usize);
    came.unwrap_or(Searched::Unread)
}

/// What the process says of the file at `path`: none where it fails (ends, is stuck, says what it should not).
fn said_of(filters: &mut Filters, path: &Path, going: &dyn Fn() -> bool) -> Option<Searched> {
    writeln!(filters.input, "{}", path.to_string_lossy()).and_then(|_| filters.input.flush()).ok()?;
    let mut heard = Instant::now();
    loop {
        if !going() {
            return Some(Searched::Ended);
        }
        match filters.said.recv_timeout(ASKS_EVERY) {
            Ok(line) if line == "+" => heard = Instant::now(),
            Ok(line) if line == "not" => return Some(Searched::Not),
            Ok(line) if line == "unread" => return Some(Searched::Unread),
            Ok(line) => return line.strip_prefix("met\t").map(|text| Searched::Met(Place::Paragraph, text.to_string())),
            Err(RecvTimeoutError::Timeout) if heard.elapsed() < STALL => {}
            Err(_) => return None,
        }
    }
}

/// Run as `ASKED`: files read through the filters as the input asks, what each holds said on the output, till the
/// input ends.
pub fn run_asked() -> i32 {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, PROCESS_MODE_BACKGROUND_BEGIN};
    unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_BEGIN);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut lines = std::io::stdin().lock().lines();
    let Some(Ok(words)) = lines.next() else { return 1 };
    let Ok(words) = serde_json::from_str::<Vec<String>>(&words) else { return 1 };
    let mut output = std::io::stdout().lock();
    for path in lines {
        let Ok(path) = path else { break };
        let mut beaten = Instant::now();
        let mut beat = || {
            if beaten.elapsed() >= BEATS_EVERY {
                beaten = Instant::now();
                let _ = writeln!(std::io::stdout().lock(), "+").and_then(|_| std::io::stdout().flush());
            }
        };
        let said = match filtered(Path::new(&path), &words, &mut beat) {
            Searched::Met(_, text) => format!("met\t{}", text.replace(['\t', '\r', '\n'], " ")),
            Searched::Not => "not".into(),
            Searched::Unread | Searched::Ended => "unread".into(),
        };
        if writeln!(output, "{said}").and_then(|_| output.flush()).is_err() {
            break;
        }
    }
    0
}

/// The file at `path` read through its filter for `words` (`beat` told as it reads on).
fn filtered(path: &Path, words: &[String], beat: &mut dyn FnMut()) -> Searched {
    use windows::core::PWSTR;
    use windows::Win32::Storage::IndexServer::*;
    let mut words = Words::new(words);
    let mut gathered = Gathered::new(&mut words);
    let Some(filter) = filter_of(path) else { return Searched::Unread };
    let mut flags = 0u32;
    let asked = IFILTER_INIT_CANON_PARAGRAPHS.0 | IFILTER_INIT_CANON_HYPHENS.0 | IFILTER_INIT_CANON_SPACES.0 | IFILTER_INIT_APPLY_INDEX_ATTRIBUTES.0;
    if unsafe { filter.Init(asked as u32, &[], &mut flags) } < 0 {
        return Searched::Unread;
    }
    let mut lines = Joined { rewrapped: path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("pdf")), spaced: false };
    let mut buffer = vec![0u16; 8192];
    let mut chunks = 0usize;
    loop {
        let mut chunk = STAT_CHUNK::default();
        let got = unsafe { filter.GetChunk(&mut chunk) };
        if got == FILTER_E_END_OF_CHUNKS.0 {
            break;
        }
        if got == FILTER_E_EMBEDDING_UNAVAILABLE.0 || got == FILTER_E_LINK_UNAVAILABLE.0 {
            continue;
        }
        if got < 0 {
            // (A filter failing part of the way: what it read is what the file is taken to hold, none where it read nothing.)
            if chunks == 0 {
                return Searched::Unread;
            }
            break;
        }
        chunks += 1;
        if matches!(chunk.breakType, CHUNK_EOP | CHUNK_EOS | CHUNK_EOC) {
            lines.spaced = false;
            if let Some(met) = gathered.ended(&Place::Paragraph) {
                return met;
            }
        }
        if chunk.flags.0 & CHUNK_TEXT.0 == 0 {
            continue;
        }
        loop {
            let mut length = buffer.len() as u32;
            let got = unsafe { filter.GetText(&mut length, PWSTR(buffer.as_mut_ptr())) };
            if got < 0 {
                break;
            }
            let text = String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len())]);
            if let Some(met) = lines.add(&text, &mut gathered) {
                return met;
            }
            beat();
            if got == FILTER_S_LAST_TEXT.0 {
                break;
            }
        }
    }
    if let Some(met) = gathered.ended(&Place::Paragraph) {
        return met;
    }
    gathered.words.ended()
}

/// The filter for the file at `path`, given the file: as Windows Search gives it (by its path, to a filter that reads
/// a file so), else (a filter reading only what is read from the file, as Windows' PDF filter does, or a Windows with
/// Windows Search taken out) to the filter its kind is registered with, as what it reads.
fn filter_of(path: &Path) -> Option<windows::Win32::Storage::IndexServer::IFilter> {
    use windows::core::{Interface, HSTRING, IUnknown};
    use windows::Win32::Foundation::E_NOINTERFACE;
    use windows::Win32::Storage::IndexServer::{IFilter, LoadIFilter};
    use windows::Win32::System::Com::{CoCreateInstance, IPersistStream, CLSCTX_INPROC_SERVER, STGM_READ, STGM_SHARE_DENY_NONE};
    use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
    let wide = HSTRING::from(path.as_os_str());
    if crate::system_libraries::Optional::Search.present() {
        let mut found: *mut core::ffi::c_void = std::ptr::null_mut();
        match unsafe { LoadIFilter(&wide, None, &mut found) } {
            Ok(()) if !found.is_null() => return unsafe { IUnknown::from_raw(found) }.cast::<IFilter>().ok(),
            Err(error) if error.code() == E_NOINTERFACE => {}
            _ => return None,
        }
    }
    let kind = path.extension()?.to_str()?;
    let class = registered_filter(kind)?;
    let filter: IFilter = unsafe { CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let stream = unsafe { SHCreateStreamOnFileEx(&wide, (STGM_READ | STGM_SHARE_DENY_NONE).0, 0, false, None) }.ok()?;
    unsafe { filter.cast::<IPersistStream>().ok()?.Load(&stream) }.ok()?;
    Some(filter)
}

/// The class of the filter files of `kind` (an extension) are registered to be read with: their kind's persistent
/// handler's filter.
fn registered_filter(kind: &str) -> Option<windows::core::GUID> {
    use windows::core::{GUID, HSTRING};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CLASSES_ROOT, RRF_RT_REG_SZ};
    let value = |key: String| -> Option<String> {
        let mut text = [0u16; 128];
        let mut size = std::mem::size_of_val(&text) as u32;
        let read = unsafe { RegGetValueW(HKEY_CLASSES_ROOT, &HSTRING::from(key), None, RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut size)) };
        read.is_ok().then(|| String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]))
    };
    let handler = value(format!(".{kind}\\PersistentHandler"))?;
    // (IID_IFilter: the handler's filter is registered under it.)
    let filter = value(format!("CLSID\\{handler}\\PersistentAddinsRegistered\\{{89BCB740-6119-101A-BCB7-00DD010655AF}}"))?;
    GUID::try_from(filter.trim_matches(['{', '}'])).ok()
}

/// A filter's text joined as it comes: a line's end the end of a paragraph (or a cell), spaces one space; where
/// `rewrapped` (a PDF's, whose filter ends each line within a paragraph with a space), none between two characters
/// written without them (Chinese, Japanese), as the lines read on. Whether what came last was space.
struct Joined {
    rewrapped: bool,
    spaced: bool,
}

impl Joined {
    /// `text` added to what is gathered.
    fn add(&mut self, text: &str, gathered: &mut Gathered) -> Option<Searched> {
        let at = Place::Paragraph;
        for char in text.chars() {
            if matches!(char, '\r' | '\n' | '\u{000B}' | '\u{000C}' | '\u{2028}' | '\u{2029}') {
                self.spaced = false;
                if let Some(met) = gathered.ended(&at) {
                    return Some(met);
                }
                continue;
            }
            if char.is_whitespace() {
                self.spaced = true;
                continue;
            }
            if std::mem::take(&mut self.spaced) && !gathered.fresh() && !(self.rewrapped && gathered.last().is_some_and(unspaced) && unspaced(char)) {
                if let Some(met) = gathered.add_char(' ', &at) {
                    return Some(met);
                }
            }
            if let Some(met) = gathered.add_char(char, &at) {
                return Some(met);
            }
        }
        None
    }
}

/// Whether `char` is of a script written without spaces between its words: Chinese, Japanese, their punctuation and
/// full-width forms.
fn unspaced(char: char) -> bool {
    matches!(char as u32, 0x3000..=0x303F | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3134F)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(rewrapped: bool, pieces: &[&str], words: &[&str]) -> Searched {
        let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        let mut words = Words::new(&words);
        let mut gathered = Gathered::new(&mut words);
        let mut lines = Joined { rewrapped, spaced: false };
        for piece in pieces {
            if let Some(met) = lines.add(piece, &mut gathered) {
                return met;
            }
        }
        gathered.ended(&Place::Paragraph).unwrap_or_else(|| gathered.words.ended())
    }

    /// A PDF's lines are joined as they read on, Chinese with nothing between them, other words with a space: other
    /// spaces are as they are, a line's end the end of a paragraph.
    #[test]
    fn a_filter_s_lines_are_joined_as_they_read() {
        assert_eq!(joined(true, &["增加百分 ", "之十五，研发部"], &["百分之十五"]), Searched::Met(Place::Paragraph, "增加百分之十五，研发部".into()));
        assert_eq!(joined(true, &["the annual  ", "budget"], &["annual budget"]), Searched::Met(Place::Paragraph, "the annual budget".into()));
        assert_eq!(joined(true, &["2027 预算"], &["2027 预算"]), Searched::Met(Place::Paragraph, "2027 预算".into()));
        // (A presentation's boxes, an older document's paragraphs: apart.)
        assert_eq!(joined(false, &["年度预算 开场"], &["预算开场"]), Searched::Not);
        assert_eq!(joined(false, &["第一段开场", "\r\n", "讨论"], &["开场讨论"]), Searched::Not);
        assert_eq!(joined(false, &["第一段开场", "\r\n", "讨论"], &["开场", "讨论"]), Searched::Met(Place::Paragraph, "第一段开场".into()));
    }

    /// The file `GLANCE_TEST_FILTERED` names read through its filter for the words in `GLANCE_TEST_WORDS` (by hand: a
    /// document of this PC's).
    #[test]
    #[ignore = "reads a document of this PC's through Windows' filters"]
    fn a_document_is_read_through_its_filter() {
        let Ok(path) = std::env::var("GLANCE_TEST_FILTERED") else { return };
        let words: Vec<String> = std::env::var("GLANCE_TEST_WORDS").unwrap_or_else(|_| "年度预算".into()).split_whitespace().map(str::to_lowercase).collect();
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let mut beats = 0;
        let came = filtered(Path::new(&path), &words, &mut || beats += 1);
        println!("{came:?} ({beats} beats)");
    }
}
