//! To-dos: one note of the notes' folder (`待办.md`, or `To-do.md` where Glance began in English), plain Markdown
//! that reads anywhere: an item a line, `- [ ] words`, ticked `- [x] words`, its time after it as ` @2026-11-04`
//! or ` @2026-11-04 18:00`. What else the note holds (a title, a line of words) stays as it is written.
//!
//! The items not yet done come first, in the order they were put down (a new one at the top); those done after
//! them, the last done first. Ticked, an item goes to the top of those done; unticked, back where it was.
//!
//! The to-do note is not among the notes listed (see `notes::listed`): notes are notes, to-dos are to-dos.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::notes::store::Stamp;
use crate::notes::{Folder, Note, Written};

/// The names the to-do note goes by, in each language: the first of them in the folder is the one.
pub const NAMES: [&str; 2] = ["待办.md", "To-do.md"];

/// A day of the calendar.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Day {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Day {
    /// The days from 1970-01-01 to it (before it, less than none): as the proleptic Gregorian calendar counts them.
    pub fn number(self) -> i64 {
        let (month, day) = (self.month as i64, self.day as i64);
        let year = self.year as i64 - i64::from(month <= 2);
        let era = year.div_euclid(400);
        let of_era = year - era * 400;
        let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
        let of_era_days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
        era * 146_097 + of_era_days - 719_468
    }

    /// The day `number` days from 1970-01-01 (see `number`).
    pub fn from_number(number: i64) -> Day {
        let z = number + 719_468;
        let era = z.div_euclid(146_097);
        let of_era = z - era * 146_097;
        let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let mp = (5 * of_year + 2) / 153;
        let day = (of_year - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        Day { year: (year_of_era + era * 400 + i64::from(month <= 2)) as i32, month, day }
    }

    /// The day `days` after it (before it, less than none).
    pub fn plus(self, days: i64) -> Day {
        Day::from_number(self.number() + days)
    }

    /// Its day of the week: Monday 0 to Sunday 6.
    pub fn weekday(self) -> u32 {
        // (1970-01-01 was a Thursday.)
        (self.number() + 3).rem_euclid(7) as u32
    }

    /// The first day of the week it is in, weeks starting on the weekday `start` (0 Monday to 6 Sunday).
    pub fn week_from(self, start: u32) -> Day {
        self.plus(-i64::from((self.weekday() + 7 - start) % 7))
    }

    /// How many weeks the month `month` of `year` takes, from the first day of the week its first is in (weeks starting
    /// on the weekday `start`) to its last.
    pub fn weeks_of(year: i32, month: u32, start: u32) -> u32 {
        ((Day { year, month, day: 1 }.weekday() + 7 - start) % 7 + Day::month_days(year, month)).div_ceil(7)
    }

    /// How many days its month has.
    pub fn month_days(year: i32, month: u32) -> u32 {
        match month {
            2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }

    /// The day `year`-`month`-`day`, where there is one.
    pub fn of(year: i32, month: u32, day: u32) -> Option<Day> {
        ((1..=12).contains(&month) && (1..=Day::month_days(year, month)).contains(&day)).then_some(Day { year, month, day })
    }

    /// Today, as this PC's clock and time zone have it.
    #[cfg(windows)]
    pub fn today() -> Day {
        let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        Day { year: now.wYear as i32, month: now.wMonth as u32, day: now.wDay as u32 }
    }
}

/// When an item is due: a day, and a time of it (none: the whole day).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Due {
    pub day: Day,
    pub time: Option<(u32, u32)>,
}

impl Due {
    /// As the note writes it: `2026-11-04` or `2026-11-04 18:00`.
    pub fn written(self) -> String {
        let Day { year, month, day } = self.day;
        match self.time {
            Some((hour, minute)) => format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}"),
            None => format!("{year:04}-{month:02}-{day:02}"),
        }
    }

    /// Read as the note writes it (see `written`).
    pub fn read(text: &str) -> Option<Due> {
        let (date, time) = match text.split_once(' ') {
            Some((date, time)) => (date, Some(time)),
            None => (text, None),
        };
        let mut parts = date.split('-');
        let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() || year.len() != 4 || month.len() != 2 || day.len() != 2 {
            return None;
        }
        let day = Day::of(year.parse().ok()?, month.parse().ok()?, day.parse().ok()?)?;
        let time = match time {
            Some(time) => Some(clock(time).filter(|_| time.len() == 5)?),
            None => None,
        };
        Some(Due { day, time })
    }

    /// Whether it is due by `today` (today, or past).
    pub fn by(self, today: Day) -> bool {
        self.day <= today
    }

    /// As its label says it (`today`, as days go): today, tomorrow, the day after, a weekday within the week, else
    /// the month and day (and the year, another year's); and its time.
    pub fn label(self, today: Day, zh: bool) -> String {
        const WEEK_ZH: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
        const WEEK_EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        const MONTHS_EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let days = self.day.number() - today.number();
        let Day { year, month, day } = self.day;
        let mut label = match (days, zh) {
            (0, true) => "今天".to_string(),
            (1, true) => "明天".to_string(),
            (2, true) => "后天".to_string(),
            (0, false) => "Today".to_string(),
            (1, false) => "Tomorrow".to_string(),
            (3..=6, true) => format!("周{}", WEEK_ZH[self.day.weekday() as usize]),
            (2..=6, false) => WEEK_EN[self.day.weekday() as usize].to_string(),
            (_, true) if year == today.year => format!("{month}月{day}日"),
            (_, true) => format!("{year}年{month}月{day}日"),
            (_, false) if year == today.year => format!("{} {day}", MONTHS_EN[month as usize - 1]),
            (_, false) => format!("{} {day}, {year}", MONTHS_EN[month as usize - 1]),
        };
        if let Some((hour, minute)) = self.time {
            let _ = write!(label, " {hour:02}:{minute:02}");
        }
        label
    }
}

/// A time of day written `18:00` or `7:30` (a full-width colon too): its hour and minute.
pub fn clock(text: &str) -> Option<(u32, u32)> {
    let (hour, minute) = text.split_once([':', '：'])?;
    let all_digits = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    if !all_digits(hour) || hour.len() > 2 || !all_digits(minute) || minute.len() != 2 {
        return None;
    }
    let (hour, minute) = (hour.parse().ok()?, minute.parse().ok()?);
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// A to-do: its words, whether it is done, and when it is due.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Item {
    pub text: String,
    pub done: bool,
    pub due: Option<Due>,
}

/// A line of the note: an item (and what its line began with: its indent and mark), or anything else, as written.
#[derive(Clone, PartialEq, Debug)]
enum Line {
    Item { lead: String, item: Item },
    Other(String),
}

/// The to-do note's lines, read.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct List {
    lines: Vec<Line>,
    /// Whether the note ended its last line with a line break.
    ended: bool,
}

impl List {
    /// The note's `text`, read.
    pub fn read(text: &str) -> List {
        let ended = text.ends_with('\n');
        let body = text.strip_suffix('\n').unwrap_or(text);
        let lines = if text.is_empty() { Vec::new() } else { body.split('\n').map(line).collect() };
        List { lines, ended }
    }

    /// The note's text, as it is to be written.
    pub fn written(&self) -> String {
        let mut text = String::new();
        for (at, line) in self.lines.iter().enumerate() {
            if at > 0 {
                text.push('\n');
            }
            match line {
                Line::Other(other) => text.push_str(other),
                Line::Item { lead, item } => {
                    let _ = write!(text, "{lead}[{}] {}", if item.done { 'x' } else { ' ' }, item.text);
                    if let Some(due) = item.due {
                        let _ = write!(text, " @{}", due.written());
                    }
                }
            }
        }
        if self.ended || !self.lines.is_empty() {
            text.push('\n');
        }
        text
    }

    /// The items, in the note's order.
    pub fn items(&self) -> Vec<&Item> {
        self.lines.iter().filter_map(|line| if let Line::Item { item, .. } = line { Some(item) } else { None }).collect()
    }

    /// Where the `n`th item's line is.
    fn line_of(&self, n: usize) -> Option<usize> {
        self.lines.iter().enumerate().filter(|(_, line)| matches!(line, Line::Item { .. })).nth(n).map(|(at, _)| at)
    }

    fn item_mut(&mut self, n: usize) -> Option<&mut Item> {
        let at = self.line_of(n)?;
        match &mut self.lines[at] {
            Line::Item { item, .. } => Some(item),
            Line::Other(_) => None,
        }
    }

    /// The mark items are written with: as the first item has it (none yet: `- `).
    fn lead(&self) -> String {
        self.lines.iter().find_map(|line| if let Line::Item { lead, .. } = line { Some(lead.clone()) } else { None }).unwrap_or_else(|| "- ".into())
    }

    /// Where the line of an item put among those not done, `n`th of them, goes: before the one there now; after the last
    /// of them, `n` past them all (and none: after the note's last item, or at its end, where it has none).
    fn place_among_undone(&self, n: usize) -> usize {
        let undone: Vec<usize> = self.lines.iter().enumerate().filter(|(_, line)| matches!(line, Line::Item { item, .. } if !item.done)).map(|(at, _)| at).collect();
        if let Some(at) = undone.get(n) {
            return *at;
        }
        match undone.last() {
            Some(last) => last + 1,
            None => self.first_done().unwrap_or_else(|| self.after_items()),
        }
    }

    /// Where the first line of a done item is.
    fn first_done(&self) -> Option<usize> {
        self.lines.iter().position(|line| matches!(line, Line::Item { item, .. } if item.done))
    }

    /// Just after the last item's line; the note's end, where it has none (before blank lines ending it).
    fn after_items(&self) -> usize {
        match self.lines.iter().rposition(|line| matches!(line, Line::Item { .. })) {
            Some(last) => last + 1,
            None => self.lines.iter().rposition(|line| !matches!(line, Line::Other(other) if other.trim().is_empty())).map_or(0, |last| last + 1),
        }
    }

    /// `item` put first among those not done.
    pub fn add(&mut self, item: Item) {
        let lead = self.lead();
        let at = self.place_among_undone(0);
        self.lines.insert(at, Line::Item { lead, item: Item { done: false, ..item } });
    }

    /// The `n`th item ticked: done, first among those done. Where it was among those not done (to be put back there,
    /// unticked: see `untick`); none, where it was done already or is not there.
    pub fn tick(&mut self, n: usize) -> Option<usize> {
        let at = self.line_of(n)?;
        let Line::Item { item, .. } = &self.lines[at] else { return None };
        if item.done {
            return None;
        }
        let was = self.lines[..at].iter().filter(|line| matches!(line, Line::Item { item, .. } if !item.done)).count();
        let Line::Item { lead, mut item } = self.lines.remove(at) else { unreachable!() };
        item.done = true;
        let to = self.first_done().unwrap_or_else(|| self.after_items());
        self.lines.insert(to, Line::Item { lead, item });
        Some(was)
    }

    /// The `n`th item unticked: not done, back `was`th among those not done (none: last of them).
    pub fn untick(&mut self, n: usize, was: Option<usize>) {
        let Some(at) = self.line_of(n) else { return };
        let Line::Item { item, .. } = &self.lines[at] else { return };
        if !item.done {
            return;
        }
        let Line::Item { lead, mut item } = self.lines.remove(at) else { unreachable!() };
        item.done = false;
        let to = self.place_among_undone(was.unwrap_or(usize::MAX));
        self.lines.insert(to, Line::Item { lead, item });
    }

    /// The `n`th item's time.
    pub fn set_due(&mut self, n: usize, due: Option<Due>) {
        if let Some(item) = self.item_mut(n) {
            item.due = due;
        }
    }

    /// The `n`th item's words.
    pub fn set_text(&mut self, n: usize, text: String) {
        if let Some(item) = self.item_mut(n) {
            item.text = text;
        }
    }

    /// The `n`th item taken out.
    pub fn remove(&mut self, n: usize) {
        if let Some(at) = self.line_of(n) {
            self.lines.remove(at);
        }
    }

    /// Every item done taken out; how many.
    pub fn clear_done(&mut self) -> usize {
        let before = self.lines.len();
        self.lines.retain(|line| !matches!(line, Line::Item { item, .. } if item.done));
        before - self.lines.len()
    }
}

/// A line of the note, read: an item where it is a task list's (`- [ ] `, `* [x] `, `+ [X] `, indented or not), its
/// time taken from its end.
fn line(text: &str) -> Line {
    let trimmed = text.trim_start();
    let indent = &text[..text.len() - trimmed.len()];
    let mut chars = trimmed.chars();
    let item = match (chars.next(), chars.next(), chars.next(), chars.next(), chars.next(), chars.next()) {
        (Some(mark @ ('-' | '*' | '+')), Some(' '), Some('['), Some(state @ (' ' | 'x' | 'X')), Some(']'), Some(' ') | None) => Some((mark, state != ' ')),
        _ => None,
    };
    let Some((mark, done)) = item else { return Line::Other(text.to_string()) };
    let words = trimmed.get(6..).unwrap_or("").trim_end();
    let (words, due) = match words.rsplit_once(" @").and_then(|(words, due)| Some((words, Due::read(due)?))) {
        Some((words, due)) => (words.trim_end(), Some(due)),
        None => (words, None),
    };
    Line::Item { lead: format!("{indent}{mark} "), item: Item { text: words.to_string(), done, due } }
}

/// Words written to add an item (`today` as days go): the time they name taken from them, where they name one —
/// 今天, 明天, 后天, 周五 (星期五), 11月4日, and a time (18:00), in Chinese; today, tomorrow, a weekday (fri,
/// friday), and a time, in English. A weekday is the next of it (today's: a week on); a month and day this year's,
/// or next year's where it has gone; a time alone, today's. What is left, the item's words; all of them, where that
/// leaves nothing.
pub fn words(text: &str, today: Day) -> (String, Option<Due>) {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut kept: Vec<String> = Vec::new();
    let (mut day, mut time) = (None, None);
    for token in tokens {
        let (rest, found_day, found_time) = token_time(token, today);
        if found_day.is_some() && day.is_none() {
            day = found_day;
        } else if found_day.is_some() {
            kept.push(token.to_string());
            continue;
        }
        if found_time.is_some() && time.is_none() {
            time = found_time;
        }
        if !rest.is_empty() {
            kept.push(rest);
        }
    }
    let words = kept.join(" ");
    if words.is_empty() {
        return (text.trim().to_string(), None);
    }
    let due = match (day, time) {
        (Some(day), time) => Some(Due { day, time }),
        (None, Some(time)) => Some(Due { day: today, time: Some(time) }),
        (None, None) => None,
    };
    (words, due)
}

/// The day and the time a word written names (Chinese ones may run on into the words: `明天交报表`), and what of it
/// is left.
fn token_time(token: &str, today: Day) -> (String, Option<Day>, Option<(u32, u32)>) {
    let lower = token.to_lowercase();
    if let Some(time) = clock(token) {
        return (String::new(), None, Some(time));
    }
    const EN: [(&str, &str); 7] = [("mon", "monday"), ("tue", "tuesday"), ("wed", "wednesday"), ("thu", "thursday"), ("fri", "friday"), ("sat", "saturday"), ("sun", "sunday")];
    let english = match lower.as_str() {
        "today" => Some(today),
        "tomorrow" => Some(today.plus(1)),
        _ => EN.iter().position(|(short, long)| lower == *short || lower == *long).map(|weekday| next_weekday(today, weekday as u32)),
    };
    if english.is_some() {
        return (String::new(), english, None);
    }
    // Chinese: a day word anywhere in it, then a time after it (`明天18:00`).
    let (mut rest, mut day) = (token.to_string(), None);
    for (word, days) in [("今天", 0), ("明天", 1), ("后天", 2)] {
        if let Some(at) = rest.find(word) {
            day = Some(today.plus(days));
            rest.replace_range(at..at + word.len(), " ");
            break;
        }
    }
    if day.is_none() {
        for lead in ["星期", "周"] {
            let found = rest.find(lead).and_then(|at| {
                let after = &rest[at + lead.len()..];
                let c = after.chars().next()?;
                let weekday = "一二三四五六日".chars().position(|d| d == c).or((c == '天').then_some(6))?;
                Some((at, at + lead.len() + c.len_utf8(), weekday as u32))
            });
            if let Some((from, to, weekday)) = found {
                day = Some(next_weekday(today, weekday));
                rest.replace_range(from..to, " ");
                break;
            }
        }
    }
    if day.is_none() {
        day = month_day(&mut rest, today);
    }
    let mut time = None;
    if let Some((from, to, found)) = time_in(&rest) {
        time = Some(found);
        rest.replace_range(from..to, " ");
    }
    if day.is_none() && time.is_none() {
        return (token.to_string(), None, None);
    }
    (rest.split_whitespace().collect::<Vec<_>>().join(" "), day, time)
}

/// The next `weekday` (Monday 0) after `today`: a week on, today's.
fn next_weekday(today: Day, weekday: u32) -> Day {
    let ahead = (weekday as i64 - today.weekday() as i64).rem_euclid(7);
    today.plus(if ahead == 0 { 7 } else { ahead })
}

/// A month and day written in `rest` (`11月4日`, `11月4号`), taken out of it: this year's, or next year's where it
/// has gone.
fn month_day(rest: &mut String, today: Day) -> Option<Day> {
    let month_at = rest.find('月')?;
    let digits_before = rest[..month_at].chars().rev().take_while(char::is_ascii_digit).count();
    let from = month_at - digits_before;
    let after = &rest[month_at + '月'.len_utf8()..];
    let digits_after = after.chars().take_while(char::is_ascii_digit).count();
    let mark = after[digits_after..].chars().next().filter(|c| *c == '日' || *c == '号')?;
    if digits_before == 0 || digits_before > 2 || digits_after == 0 || digits_after > 2 {
        return None;
    }
    let (month, day): (u32, u32) = (rest[from..month_at].parse().ok()?, after[..digits_after].parse().ok()?);
    let this_year = Day::of(today.year, month, day);
    let found = match this_year {
        Some(this) if this >= today => this,
        _ => Day::of(today.year + 1, month, day)?,
    };
    let to = month_at + '月'.len_utf8() + digits_after + mark.len_utf8();
    rest.replace_range(from..to, " ");
    Some(found)
}

/// A time of day written in `text` (`18:00`, `7：30`): where it is, and the time.
fn time_in(text: &str) -> Option<(usize, usize, (u32, u32))> {
    let colon = text.find([':', '：'])?;
    let before = text[..colon].chars().rev().take_while(char::is_ascii_digit).count();
    let colon_len = text[colon..].chars().next()?.len_utf8();
    let after = text[colon + colon_len..].chars().take_while(char::is_ascii_digit).count();
    let (from, to) = (colon - before, colon + colon_len + after);
    Some((from, to, clock(&text[from..to])?))
}

/// How long after the note could not be written it is tried again (or as another change is made).
const AGAIN: Duration = Duration::from_secs(5);

/// The to-do note among `notes`: the first of its names there (see `NAMES`).
pub fn note_of(notes: &[Note]) -> Option<&Note> {
    NAMES.iter().find_map(|name| notes.iter().find(|note| note.name.eq_ignore_ascii_case(name)))
}

/// `notes` but the to-do note.
pub fn but_todo(notes: &[Note]) -> Vec<Note> {
    let todo = note_of(notes).map(|note| note.name.clone());
    notes.iter().filter(|note| Some(&note.name) != todo.as_ref()).cloned().collect()
}

/// The notes as they were read, and when that reading of them was begun (none: they never were yet).
#[derive(Clone, Default)]
pub struct Reading {
    pub notes: Arc<Vec<Note>>,
    pub begun: Option<Instant>,
    /// The folder they were read in.
    pub folder: PathBuf,
    pub todo: There,
}

/// Whether the to-do note is known, as the notes were read.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum There {
    /// It is not: the notes were never read, or it cannot be read now (it may be among them as it was read last).
    #[default]
    Unread,
    /// The notes' folder is not there (its drive taken out, or none made yet).
    Away,
    /// It is as it was read, or there is none.
    Read,
}

impl Reading {
    /// `folder` read now, `last` the reading before, and whether all that is there could be read.
    pub fn of(folder: &Folder, last: &Reading) -> (Reading, bool) {
        let begun = Some(Instant::now());
        let found = folder.found(if last.folder == folder.path { &last.notes } else { &[] });
        let todo = match found.there {
            Some(false) => There::Away,
            Some(true) if !found.unread.iter().any(|name| NAMES.iter().any(|todo| name.eq_ignore_ascii_case(todo))) => There::Read,
            _ => There::Unread,
        };
        let whole = found.is_whole();
        (Reading { notes: Arc::new(found.notes), begun, folder: folder.path.clone(), todo }, whole)
    }
}

/// The to-dos, as far as they are known (see `Todos::standing`).
#[derive(Clone, PartialEq, Debug)]
pub enum Standing {
    /// They were not read yet, for their note cannot be.
    Unread,
    /// The notes' folder is not there, nor was anything changed here since.
    Away,
    /// As they are now (none where there is no note of them).
    Known(List),
    /// As they were read last, and changed here since: their note cannot be read now, or was changed outside and is not taken
    /// yet, what was changed here waiting to be written. What else it has now is not known.
    Was(List),
}

/// Where the to-do note is, as the program that follows the notes' folder has it.
pub trait Within: Sync {
    /// The notes as they were read last.
    fn notes(&self) -> Reading;

    /// The folder it is written in, now.
    fn folder(&self) -> Folder;

    /// What a to-do note begun now is called (one of `NAMES`).
    fn name(&self) -> &'static str;

    /// The folder was written to: it is to be read again.
    fn written(&self);
}

/// The to-dos of the notes' folder.
pub struct Todos {
    within: &'static dyn Within,
    state: Mutex<State>,
    write: Condvar,
    /// Told as a write is over, however it went.
    wrote: Condvar,
}

/// The items as they are now, and the note as Glance last read or wrote it: a change made here shows at once, and is
/// written on a thread of its own (see `change`); one made outside (another editor, a sync) is taken as the notes are
/// read again, where nothing made here waits to be written.
struct State {
    /// Whether the note was known as the notes were last read, and whether it is not known to be as it is here, but for what was
    /// changed here (see `Standing::Was`).
    there: There,
    outdated: bool,
    /// The note's name in the folder (none: there is none yet).
    name: Option<String>,
    list: List,
    /// Its file as last read or written here (none: never, or it was gone).
    stamp: Option<Stamp>,
    /// The note as the notes read last had it, as it was last looked at (none: not there): what they read is taken only
    /// as it changes (written here, they still have it as it was, till they are read again).
    seen: Option<(String, Stamp)>,
    /// When the note was last written here. What was read from before then may be the note as it was before, however late
    /// that is told.
    wrote: Option<Instant>,
    /// How many changes were made here, and how many of them have been written.
    made: u64,
    written: u64,
    /// Which of them the last write was of, where it failed: what is made here is on no disk yet, and is written again (see
    /// `AGAIN`).
    failed: Option<u64>,
    /// It is being written now.
    writing: bool,
    /// Where each item ticked here was among those not done, to go back there unticked (see `List::tick`).
    was: Vec<(Item, usize)>,
}

impl State {
    /// As the folder was last read: the note there taken, where the notes read changed since last looked at, it is not
    /// as last read or written here, and nothing made here waits to be written, nor was written since that reading was
    /// begun. Gone from the folder: no items.
    fn follow(&mut self, read: &Reading) {
        if self.wrote.is_some_and(|wrote| read.begun.is_none_or(|begun| begun < wrote)) {
            return;
        }
        let note = note_of(&read.notes);
        let now = note.map(|note| (note.name.clone(), note.stamp));
        let waits = self.made != self.written;
        let is_same = |note: &Note| self.name.as_deref() == Some(note.name.as_str()) && self.stamp.is_some_and(|stamp| stamp.same(&note.stamp));
        self.outdated = read.todo == There::Unread || (waits && now != self.seen && !note.is_some_and(is_same));
        self.there = read.todo;
        if waits {
            return;
        }
        if now == self.seen {
            return;
        }
        self.seen = now;
        match note {
            Some(note) if self.name.as_deref() == Some(note.name.as_str()) && self.stamp.is_some_and(|stamp| stamp.same(&note.stamp)) => {}
            Some(note) => {
                self.list = List::read(&note.text);
                self.stamp = Some(note.stamp);
                self.name = Some(note.name.clone());
            }
            None => {
                (self.list, self.stamp, self.name) = (List::default(), None, None);
            }
        }
    }
}

/// Where `item` is among those of `list`: the `n`th, where it was last seen, or, the list having changed outside since, the
/// nearest there that is as it was. None: it is there no more.
fn place(list: &List, n: usize, item: &Item) -> Option<usize> {
    list.items().iter().enumerate().filter(|(_, there)| **there == item).map(|(at, _)| at).min_by_key(|at| at.abs_diff(n))
}

impl Todos {
    pub const fn new(within: &'static dyn Within) -> Todos {
        Todos { within, state: Mutex::new(State { there: There::Unread, outdated: false, name: None, list: List { lines: Vec::new(), ended: false }, stamp: None, seen: None, wrote: None, made: 0, written: 0, failed: None, writing: false, was: Vec::new() }), write: Condvar::new(), wrote: Condvar::new() }
    }

    /// As the notes read last have it, where nothing made here waits to be written.
    fn now(&self) -> std::sync::MutexGuard<'_, State> {
        let read = self.within.notes();
        let mut state = self.state.lock().unwrap();
        state.follow(&read);
        state
    }

    /// Whether the items are others once `publish` has put another reading of the notes in the last one's place.
    pub fn others_with(&self, publish: impl FnOnce()) -> bool {
        let were = self.list();
        publish();
        self.list() != were
    }

    /// The to-do note's items as they are now.
    pub fn list(&self) -> List {
        self.now().list.clone()
    }

    /// The to-do note's items as they are now, as far as they are known.
    pub fn standing(&self) -> Standing {
        let state = self.now();
        let waits = state.made != state.written;
        match state.there {
            There::Unread if state.name.is_none() && !waits => Standing::Unread,
            There::Away if !waits => Standing::Away,
            _ if state.outdated => Standing::Was(state.list.clone()),
            _ => Standing::Known(state.list.clone()),
        }
    }

    /// `text` added as an item, first among those not done, its time the one its words name (see `words`), or `due`
    /// where one is set for it: its words as kept. Nothing, with no words left.
    pub fn add(&self, text: &str, due: Option<Due>) -> Option<String> {
        let (words, named) = words(text, Day::today());
        if words.trim().is_empty() {
            return None;
        }
        self.change(|list| list.add(Item { text: words.clone(), done: false, due: due.or(named) }));
        Some(words)
    }

    /// The items changed here by `change`: shown so at once, and written (see `start`). What it gives back.
    pub fn change<R>(&self, change: impl FnOnce(&mut List) -> R) -> R {
        let mut state = self.now();
        let given = change(&mut state.list);
        state.made += 1;
        self.write.notify_one();
        given
    }

    /// The `n`th item, as `item`, ticked or unticked (`done`): unticked, back where it was among those not done, where it
    /// was ticked here. Nothing, where that item is there no more (see `place`).
    pub fn tick(&self, n: usize, item: &Item, done: bool) {
        let mut state = self.now();
        let Some(n) = place(&state.list, n, item) else { return };
        if done {
            if let Some(was) = state.list.tick(n) {
                state.was.retain(|(kept, _)| kept != item);
                state.was.push((Item { done: true, ..item.clone() }, was));
            }
        } else {
            let at = state.was.iter().position(|(kept, _)| kept == item);
            let was = at.map(|at| state.was.remove(at).1);
            state.list.untick(n, was);
        }
        state.made += 1;
        self.write.notify_one();
    }

    /// The `n`th item, as `item`, changed by `change` (its time set, taken out): nothing, where that item is there no more (see
    /// `place`).
    pub fn change_item(&self, n: usize, item: &Item, change: impl FnOnce(&mut List, usize)) {
        let mut state = self.now();
        let Some(n) = place(&state.list, n, item) else { return };
        change(&mut state.list, n);
        state.made += 1;
        self.write.notify_one();
    }

    /// The `n`th item, `was` as it began to be written in, as it is written `now`. Where that item is there no more (changed
    /// outside meanwhile, or taken out), what was written is an item of its own, first among those not done: neither it nor
    /// what is there now is lost.
    pub fn rewrite(&self, n: usize, was: &Item, now: Item) {
        self.change(|list| match place(list, n, was) {
            Some(n) => {
                list.set_text(n, now.text);
                list.set_due(n, now.due);
            }
            None => list.add(now),
        });
    }

    /// Writes what is changed here (see `change`), on a thread of its own: the last of the changes made by the time it
    /// writes, in the note's place, unless it was changed outside since it was read (then kept beside it as a conflict's
    /// copy, as a note is: see `notes::store`). Where it cannot be written (its disk full, its folder's drive gone), it is as it was
    /// changed here all the same, and written again in a while, or with the next change. `told` as it was written, and as it
    /// first could not be (see `unsaved`).
    pub fn start(&'static self, told: impl Fn() + Send + 'static) {
        let _ = std::thread::Builder::new().name("glance: to-do".into()).spawn(move || loop {
            let (made, name, text, was) = {
                let state = self.state.lock().unwrap();
                let mut state = match state.failed {
                    Some(failed) => self.write.wait_timeout_while(state, AGAIN, |state| state.made == failed).unwrap().0,
                    None => self.write.wait_while(state, |state| state.made == state.written).unwrap(),
                };
                let name = state.name.get_or_insert_with(|| self.within.name().to_string()).clone();
                state.writing = true;
                (state.made, name, state.list.written(), state.stamp)
            };
            let folder = self.within.folder();
            let written = folder.write(&name, &text, was);
            let mut state = self.state.lock().unwrap();
            state.writing = false;
            let failed = state.failed.take();
            match written {
                Ok(written) => {
                    (state.there, state.outdated) = (There::Read, matches!(written, Written::Apart(..)));
                    // (Changed outside meanwhile: what was written here is beside it; it is taken as it is there now.)
                    state.stamp = if let Written::Done(stamp) = written { Some(stamp) } else { None };
                    state.written = made;
                    state.wrote = Some(Instant::now());
                }
                Err(error) => {
                    state.failed = Some(made);
                    if failed.is_none() {
                        crate::journal::note(format!("to-do: not written, to be tried again ({error})"));
                    }
                }
            }
            let is_written = state.failed.is_none();
            drop(state);
            self.wrote.notify_all();
            if is_written {
                self.within.written();
            }
            if is_written || failed.is_none() {
                told();
            }
        });
    }

    /// Whether what was changed here could not be written (see `start`).
    pub fn unsaved(&self) -> bool {
        self.state.lock().unwrap().failed.is_some()
    }

    /// Glance going: what was changed here is waited for to be written, till `until`. Where it is not then, or could not be,
    /// the note as it is here is put in the folder `aside`, as a note that cannot be kept is, not lost with it.
    pub fn ends(&self, until: Instant, aside: &Path) {
        let state = self.state.lock().unwrap();
        let state = self.wrote.wait_timeout_while(state, until.saturating_duration_since(Instant::now()), |state| state.writing || (state.made != state.written && state.failed != Some(state.made))).unwrap().0;
        if state.made == state.written {
            return;
        }
        let name = state.name.as_deref().unwrap_or_else(|| self.within.name());
        let (path, put) = crate::notes::store::put_aside(aside, name, &state.list.written());
        crate::journal::note(match put {
            Ok(()) => format!("to-do: what was changed could not be written; it is in {}", path.display()),
            Err(error) => format!("to-do: what was changed could not be written, nor put in {} ({error})", path.display()),
        });
    }
}

/// The notes as `notes` follows them.
struct Followed;

impl Within for Followed {
    fn notes(&self) -> Reading {
        crate::notes::read_last()
    }

    fn folder(&self) -> crate::notes::Folder {
        crate::notes::folder()
    }

    fn name(&self) -> &'static str {
        crate::update::language().pick(NAMES[0], NAMES[1])
    }

    fn written(&self) {
        crate::notes::read_again();
    }
}

pub static TODOS: Todos = Todos::new(&Followed);

pub fn list() -> List {
    TODOS.list()
}

/// As far as they are known (see `Todos::standing`).
pub fn standing() -> Standing {
    TODOS.standing()
}

pub fn add(text: &str, due: Option<Due>) -> Option<String> {
    TODOS.add(text, due)
}

pub fn tick(n: usize, item: &Item, done: bool) {
    TODOS.tick(n, item, done);
}

pub fn change_item(n: usize, item: &Item, change: impl FnOnce(&mut List, usize)) {
    TODOS.change_item(n, item, change);
}

/// The items changed here by `change` (see `Todos::change`).
pub fn change<R>(change: impl FnOnce(&mut List) -> R) -> R {
    TODOS.change(change)
}

/// What is written in an item where it shows (see `Todos::rewrite`).
pub fn rewrite(n: usize, was: &Item, now: Item) {
    TODOS.rewrite(n, was, now);
}

/// What is changed here written from now on, `told` after each time.
pub fn start(told: impl Fn() + Send + 'static) {
    TODOS.start(told);
}

/// Whether what is changed here could not be written (see `Todos::unsaved`).
pub fn unsaved() -> bool {
    TODOS.unsaved()
}

/// Glance going: what is changed here written, or put aside (see `Todos::ends`).
pub fn ends(until: Instant) {
    TODOS.ends(until, &crate::notes::aside());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(year: i32, month: u32, d: u32) -> Day {
        Day { year, month, day: d }
    }

    #[test]
    fn days_count_as_the_calendar_does() {
        assert_eq!(day(1970, 1, 1).number(), 0);
        assert_eq!(day(2000, 3, 1).number() - day(2000, 2, 28).number(), 2);
        assert_eq!(day(1900, 3, 1).number() - day(1900, 2, 28).number(), 1);
        for number in [-800_000, -1, 0, 59, 10_957, 20_760, 800_000] {
            assert_eq!(Day::from_number(number).number(), number);
        }
        // 2026-11-03 is a Tuesday.
        assert_eq!(day(2026, 11, 3).weekday(), 1);
        assert_eq!(day(2026, 12, 31).plus(1), day(2027, 1, 1));
        assert_eq!(Day::of(2026, 2, 29), None);
        assert_eq!(Day::of(2028, 2, 29), Some(day(2028, 2, 29)));
    }

    #[test]
    fn reads_and_writes_the_note_as_it_was() {
        let text = "# 待办\n\n- [ ] 交季度报表 @2026-11-04 18:00\n  * [x] 续订网盘 @2026-11-10\n- [ ] 写 @ 符号的说明\n普通的一行\n";
        let list = List::read(text);
        assert_eq!(list.written(), text);
        let items = list.items();
        assert_eq!(items[0], &Item { text: "交季度报表".into(), done: false, due: Some(Due { day: day(2026, 11, 4), time: Some((18, 0)) }) });
        assert_eq!(items[1], &Item { text: "续订网盘".into(), done: true, due: Some(Due { day: day(2026, 11, 10), time: None }) });
        // (An @ that is not followed by a time is words.)
        assert_eq!(items[2].text, "写 @ 符号的说明");
        assert_eq!(items[2].due, None);
        assert_eq!(List::read("").written(), "");
        assert_eq!(List::read("- [ ] a").written(), "- [ ] a\n");
    }

    #[test]
    fn ticked_goes_first_among_the_done_and_unticked_back_where_it_was() {
        let mut list = List::read("# 待办\n- [ ] a\n- [ ] b\n- [ ] c\n- [x] old\n");
        let was = list.tick(1);
        assert_eq!(was, Some(1));
        assert_eq!(list.written(), "# 待办\n- [ ] a\n- [ ] c\n- [x] b\n- [x] old\n");
        // (The 3rd item now: b.)
        list.untick(2, was);
        assert_eq!(list.written(), "# 待办\n- [ ] a\n- [ ] b\n- [ ] c\n- [x] old\n");
        // Unticked with no place known: last of those not done.
        list.untick(3, None);
        assert_eq!(list.written(), "# 待办\n- [ ] a\n- [ ] b\n- [ ] c\n- [ ] old\n");
        // All done, and one unticked: first, before those done.
        let mut all = List::read("- [x] a\n- [x] b\n");
        all.untick(1, Some(0));
        assert_eq!(all.written(), "- [ ] b\n- [x] a\n");
        assert_eq!(all.tick(1), None);
    }

    #[test]
    fn added_first_and_cleared() {
        let mut list = List::read("# 待办\n\n* [ ] a\n* [x] b\n");
        list.add(Item { text: "new".into(), done: true, due: Some(Due { day: day(2026, 11, 5), time: None }) });
        assert_eq!(list.written(), "# 待办\n\n* [ ] new @2026-11-05\n* [ ] a\n* [x] b\n");
        assert_eq!(list.clear_done(), 1);
        list.set_due(1, Some(Due { day: day(2026, 11, 6), time: Some((9, 30)) }));
        list.remove(0);
        assert_eq!(list.written(), "# 待办\n\n* [ ] a @2026-11-06 09:30\n");
        // A note of words alone: the first item after them, before the blank lines ending it.
        let mut words = List::read("# 待办\n\n");
        words.add(Item { text: "x".into(), done: false, due: None });
        assert_eq!(words.written(), "# 待办\n- [ ] x\n\n");
        let mut empty = List::default();
        empty.add(Item { text: "x".into(), done: false, due: None });
        assert_eq!(empty.written(), "- [ ] x\n");
    }

    #[test]
    fn time_words_are_taken_from_the_words() {
        // A Tuesday.
        let today = day(2026, 11, 3);
        let due = |d: Day, time: Option<(u32, u32)>| Some(Due { day: d, time });
        assert_eq!(words("买牛奶 明天", today), ("买牛奶".into(), due(day(2026, 11, 4), None)));
        assert_eq!(words("周五 18:00 交报表", today), ("交报表".into(), due(day(2026, 11, 6), Some((18, 0)))));
        assert_eq!(words("明天18:00交报表", today), ("交报表".into(), due(day(2026, 11, 4), Some((18, 0)))));
        assert_eq!(words("周二开会", today), ("开会".into(), due(day(2026, 11, 10), None)));
        assert_eq!(words("星期天 爬山", today), ("爬山".into(), due(day(2026, 11, 8), None)));
        assert_eq!(words("1月2日 续费", today), ("续费".into(), due(day(2027, 1, 2), None)));
        assert_eq!(words("11月30号续费", today), ("续费".into(), due(day(2026, 11, 30), None)));
        assert_eq!(words("call mom tomorrow 7:30", today), ("call mom".into(), due(day(2026, 11, 4), Some((7, 30)))));
        assert_eq!(words("pay rent fri", today), ("pay rent".into(), due(day(2026, 11, 6), None)));
        assert_eq!(words("standup 9:15", today), ("standup".into(), due(today, Some((9, 15)))));
        assert_eq!(words("整理桌面截图", today), ("整理桌面截图".into(), None));
        // Only a time word: the words as written, no time taken.
        assert_eq!(words("明天", today), ("明天".into(), None));
        // (Not a time: 25:00, 1:5.)
        assert_eq!(words("25:00 x", today), ("25:00 x".into(), None));
    }

    #[test]
    fn labels_say_when() {
        let today = day(2026, 11, 3);
        let label = |d: Day, time| Due { day: d, time }.label(today, true);
        assert_eq!(label(today, Some((17, 0))), "今天 17:00");
        assert_eq!(label(day(2026, 11, 4), None), "明天");
        assert_eq!(label(day(2026, 11, 5), None), "后天");
        assert_eq!(label(day(2026, 11, 6), None), "周五");
        assert_eq!(label(day(2026, 11, 10), None), "11月10日");
        assert_eq!(label(day(2026, 11, 1), None), "11月1日");
        assert_eq!(label(day(2027, 1, 2), None), "2027年1月2日");
        assert_eq!(Due { day: day(2026, 11, 5), time: None }.label(today, false), "Thu");
        assert_eq!(Due { day: day(2026, 12, 25), time: Some((9, 0)) }.label(today, false), "Dec 25 09:00");
        assert!(Due { day: day(2026, 11, 1), time: None }.by(today) && !Due { day: day(2026, 11, 4), time: None }.by(today));
    }

    #[test]
    fn a_month_s_weeks_start_on_the_weekday_asked() {
        // December 2026: its 1st a Tuesday, its 31st a Thursday.
        let first = Day { year: 2026, month: 12, day: 1 };
        assert_eq!(first.weekday(), 1);
        assert_eq!(first.week_from(0), Day { year: 2026, month: 11, day: 30 });
        assert_eq!(first.week_from(6), Day { year: 2026, month: 11, day: 29 });
        assert_eq!(Day::weeks_of(2026, 12, 0), 5);
        assert_eq!(Day::weeks_of(2026, 12, 6), 5);
        // February 2026: its 1st a Sunday, 28 days. Four weeks from Sunday, five from Monday.
        let february = Day { year: 2026, month: 2, day: 1 };
        assert_eq!(february.week_from(6), february);
        assert_eq!(Day::weeks_of(2026, 2, 6), 4);
        assert_eq!(Day::weeks_of(2026, 2, 0), 5);
        // A Sunday is the first of its own week from Sunday, the last of its week from Monday.
        let sunday = Day { year: 2026, month: 11, day: 29 };
        assert_eq!(sunday.week_from(0), Day { year: 2026, month: 11, day: 23 });
    }

    use std::sync::mpsc::channel;
    use std::sync::OnceLock;

    static AT: OnceLock<PathBuf> = OnceLock::new();

    /// The folder read anew each time it is asked.
    struct Read;

    impl Within for Read {
        fn notes(&self) -> Reading {
            Reading::of(&self.folder(), &Reading::default()).0
        }

        fn folder(&self) -> Folder {
            Folder { path: AT.get().unwrap().clone(), apart: " (conflicted copy)" }
        }

        fn name(&self) -> &'static str {
            NAMES[1]
        }

        fn written(&self) {}
    }

    /// Where the note cannot be written, what was changed here stays, is said not to be saved, and is written as soon as it
    /// can be. Glance going before, it is put aside whole.
    #[test]
    fn what_cannot_be_written_is_not_lost() {
        static PLACE: OnceLock<PathBuf> = OnceLock::new();
        struct There;
        impl Within for There {
            fn notes(&self) -> Reading {
                Reading::default()
            }
            fn folder(&self) -> Folder {
                Folder { path: PLACE.get().unwrap().join("notes"), apart: " (conflicted copy)" }
            }
            fn name(&self) -> &'static str {
                NAMES[1]
            }
            fn written(&self) {}
        }
        static TODOS: Todos = Todos::new(&There);
        let place = PLACE.get_or_init(|| crate::test_path("todos-unwritten"));
        std::fs::create_dir_all(place).unwrap();
        // (A file where their folder is to be: nothing is written in it.)
        std::fs::write(place.join("notes"), "").unwrap();
        let (tell, told) = channel();
        TODOS.start(move || _ = tell.send(()));
        let is_told = || told.recv_timeout(AGAIN * 3).expect("told");

        TODOS.add("Water the plants", None);
        is_told();
        assert!(TODOS.unsaved() && TODOS.list().items().len() == 1);
        let aside = place.join("aside");
        TODOS.ends(Instant::now() + Duration::from_secs(30), &aside);
        let put: Vec<_> = std::fs::read_dir(&aside).unwrap().map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap()).collect();
        assert_eq!(put, ["- [ ] Water the plants\n"]);

        // Written again of itself, once it can be.
        std::fs::remove_file(place.join("notes")).unwrap();
        is_told();
        assert!(!TODOS.unsaved());
        assert_eq!(std::fs::read_to_string(place.join("notes").join(NAMES[1])).unwrap(), "- [ ] Water the plants\n");
        TODOS.add("Read", None);
        TODOS.ends(Instant::now() + Duration::from_secs(30), &aside);
        assert_eq!(std::fs::read_dir(&aside).unwrap().count(), 1, "written, nothing more is put aside");
        assert!(std::fs::read_to_string(place.join("notes").join(NAMES[1])).unwrap().contains("Read"));
        std::fs::remove_dir_all(place).unwrap();
    }

    /// The folder read as the note was written here, and told of only after: the items stay as they were changed here, and
    /// changed again they are written in the note, not in a conflict's copy. Read once more, what another wrote is taken.
    #[test]
    fn what_was_read_before_a_change_is_not_taken_after_it() {
        static LAST: Mutex<Option<Reading>> = Mutex::new(None);
        static PLACE: OnceLock<PathBuf> = OnceLock::new();
        struct Slow;
        impl Within for Slow {
            fn notes(&self) -> Reading {
                LAST.lock().unwrap().clone().unwrap_or_default()
            }
            fn folder(&self) -> Folder {
                Folder { path: PLACE.get().unwrap().clone(), apart: " (conflicted copy)" }
            }
            fn name(&self) -> &'static str {
                NAMES[1]
            }
            fn written(&self) {}
        }
        static TODOS: Todos = Todos::new(&Slow);
        let place = PLACE.get_or_init(|| crate::test_path("todos-slow"));
        let (tell, told) = channel();
        TODOS.start(move || _ = tell.send(()));
        let is_written = || told.recv_timeout(Duration::from_secs(5)).expect("written");
        let read = || {
            let last = LAST.lock().unwrap().clone().unwrap_or_default();
            Reading::of(&Slow.folder(), &last).0
        };
        let publish = |reading: Reading| TODOS.others_with(|| *LAST.lock().unwrap() = Some(reading));

        TODOS.add("Post the letter", None);
        is_written();
        let before = read();
        TODOS.add("Water the plants", None);
        is_written();
        assert!(!publish(before), "the one added last is gone");
        TODOS.add("Read", None);
        is_written();
        let files = || std::fs::read_dir(place).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
        assert_eq!((files(), TODOS.list().items().len()), (vec![NAMES[1].to_string()], 3));
        assert!(!publish(read()));
        assert!(matches!(TODOS.standing(), Standing::Known(_)));
        // (Held by another program, they are as they were read last, and known to be that.)
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::File::options().read(true).share_mode(0).open(place.join(NAMES[1])).unwrap()
        };
        assert!(!publish(read()));
        assert!(matches!(TODOS.standing(), Standing::Was(list) if list.items().len() == 3));
        drop(held);
        std::fs::write(place.join(NAMES[1]), "- [ ] Call home\n").unwrap();
        assert!(publish(read()) && TODOS.list().items().len() == 1);
        std::fs::remove_dir_all(place).unwrap();
    }

    /// Changed here it shows at once and is written, changed by another it is taken as that has it, and what is no longer the
    /// item meant is left alone.
    #[test]
    fn the_to_dos_are_kept_in_their_note() {
        static TODOS: Todos = Todos::new(&Read);
        let folder = AT.get_or_init(|| crate::test_path("todos"));
        assert!(matches!(TODOS.standing(), Standing::Away | Standing::Known(_)) && TODOS.list().items().is_empty(), "there is no note of them yet");
        let (told, written) = channel();
        TODOS.start(move || _ = told.send(()));
        let is_written = || written.recv_timeout(Duration::from_secs(5)).expect("written");
        let note = || std::fs::read_to_string(folder.join(NAMES[1])).unwrap();

        assert_eq!(TODOS.add("Water the plants", None).as_deref(), Some("Water the plants"));
        assert_eq!(TODOS.add("  ", None), None);
        assert_eq!(TODOS.list().items().len(), 1);
        is_written();
        assert!(note().contains("- [ ] Water the plants"), "{}", note());
        let due = Due::read("2026-12-27 18:00");
        TODOS.add("Post the letter", due);
        is_written();
        let items = || TODOS.list().items().into_iter().map(|item| (item.text.clone(), item.done)).collect::<Vec<_>>();
        assert_eq!(items(), [("Post the letter".into(), false), ("Water the plants".into(), false)]);

        // Ticked it goes among those done, unticked back where it was.
        let first = TODOS.list().items()[0].clone();
        assert_eq!(first.due, due);
        TODOS.tick(0, &first, true);
        is_written();
        assert_eq!(items(), [("Water the plants".into(), false), ("Post the letter".into(), true)]);
        assert!(note().contains("- [x] Post the letter @2026-12-27 18:00"), "{}", note());
        TODOS.tick(1, &Item { done: true, ..first.clone() }, false);
        is_written();
        assert_eq!(items()[0].0, "Post the letter");

        // Another writes it: taken so. What was meant for what is there no more changes nothing.
        std::fs::write(folder.join(NAMES[1]), "# Today\n\n- [ ] Call home, soon\n").unwrap();
        assert_eq!(items(), [("Call home, soon".into(), false)]);
        TODOS.change_item(0, &first, |list, n| list.remove(n));
        assert_eq!(items().len(), 1);
        // Written in here as another puts one before it, it is that item still. As another changes it, both are kept.
        let home = TODOS.list().items()[0].clone();
        std::fs::write(folder.join(NAMES[1]), "# Today\n\n- [ ] Sleep\n- [ ] Call home, soon\n").unwrap();
        TODOS.rewrite(0, &home, Item { text: "Call home".into(), ..home.clone() });
        is_written();
        assert_eq!(items(), [("Sleep".into(), false), ("Call home".into(), false)]);
        std::fs::write(folder.join(NAMES[1]), "# Today\n\n- [ ] Sleep\n- [ ] Call them\n").unwrap();
        TODOS.rewrite(1, &Item { text: "Call home".into(), ..home.clone() }, Item { text: "Call home at six".into(), ..home });
        is_written();
        assert_eq!(items(), [("Call home at six".into(), false), ("Sleep".into(), false), ("Call them".into(), false)]);
        TODOS.add("Read", None);
        is_written();
        assert!(note().starts_with("# Today") && note().contains("- [ ] Read"), "{}", note());
        // Not among the notes.
        assert!(but_todo(&Read.notes().notes).is_empty() && Read.notes().notes.len() == 1);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
