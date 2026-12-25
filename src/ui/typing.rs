//! Words written in a box Glance draws itself: what is written (UTF-16, as Windows hands it over and DirectWrite
//! counts it), the caret and the selection, and where in a laid-out text a point or a caret is. The box, its keys and
//! its input method are its window's (see `ask`, `beside`), but for what every such box does alike with a key or the
//! pointer: that is here (see `key`, `Typing::press`), so that no box does less than another.
//!
//! A word, for a step by words or a double press, is as Windows finds words in a text of its language (see `words`):
//! Chinese and Japanese write none apart, theirs are known by a dictionary.

use std::ops::Range;

use windows::core::BOOL;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::DirectWrite::{IDWriteTextLayout, DWRITE_HIT_TEST_METRICS, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_A, VK_BACK, VK_C, VK_CONTROL, VK_DELETE, VK_END, VK_HOME, VK_INSERT, VK_LEFT, VK_MENU, VK_RIGHT, VK_SHIFT, VK_V, VK_X};

/// The words being written: UTF-16, as Windows hands them over and
/// DirectWrite counts them; where the caret is and where the selection
/// started (the same, with none); how far the box is scrolled; and whether
/// it is to scroll to show the caret when next drawn.
#[derive(Clone, Default)]
pub struct Typing {
    pub text: Vec<u16>,
    pub caret: usize,
    pub anchor: usize,
    pub top: f32,
    pub follow: bool,
    /// The most it holds (UTF-16 units).
    most: usize,
    /// Written so as not to be read out of it (a password, a PIN): none of it copied, its words not told apart.
    secret: bool,
    /// The word a double press chose, held: moved, the pointer chooses whole words from it.
    word: Option<Range<usize>>,
}

/// Where a point is in a text: the caret a press there puts, and the character it is on (that caret is after it, on
/// its further half).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Place {
    pub caret: usize,
    pub on: usize,
}

pub fn high(unit: u16) -> bool {
    (0xD800..0xDC00).contains(&unit)
}

pub fn low(unit: u16) -> bool {
    (0xDC00..0xE000).contains(&unit)
}

impl Typing {
    /// Words holding no more than `most` units.
    pub fn most(most: usize) -> Self {
        Typing { most, ..Default::default() }
    }

    /// The same, written so as not to be read out of it (see `secret`).
    pub fn secret(most: usize) -> Self {
        Typing { most, secret: true, ..Default::default() }
    }

    /// All of it chosen.
    pub fn choose_all(&mut self) {
        self.go(0, false);
        self.go(self.text.len(), true);
    }

    /// What is chosen, to be copied: none where nothing is, or it is not to be read.
    pub fn chosen(&self) -> Option<String> {
        let chosen = self.selection();
        (!self.secret && !chosen.is_empty()).then(|| String::from_utf16_lossy(&self.text[chosen]))
    }

    /// Its words (see `words`): all of it one where it is not to be read (where one ends would tell of it).
    fn words(&self) -> Vec<Range<usize>> {
        if self.secret { std::iter::once(0..self.text.len()).filter(|all| !all.is_empty()).collect() } else { words(&self.text) }
    }

    /// From `at`, on to where the next word begins (or its end), or back to where the one before does (or its start).
    pub fn step_word(&self, at: usize, forward: bool) -> usize {
        let words = self.words();
        if forward { words.iter().map(|word| word.start).find(|start| *start > at).unwrap_or(self.text.len()) } else { words.iter().rev().map(|word| word.start).find(|start| *start < at).unwrap_or(0) }
    }

    /// The word the `on`th unit is in, or the spaces it is among. Past its end, its last word.
    fn word_on(&self, on: usize) -> Range<usize> {
        let words = self.words();
        let on = on.min(self.text.len().saturating_sub(1));
        match words.iter().find(|word| word.contains(&on)) {
            Some(word) => word.clone(),
            None => {
                let from = words.iter().rev().map(|word| word.end).find(|end| *end <= on).unwrap_or(0);
                let to = words.iter().map(|word| word.start).find(|start| *start > on).unwrap_or(self.text.len());
                from..to
            }
        }
    }

    /// Pressed at `at`: the caret put there (with `extend`, the selection to there), or, the second of a double press
    /// (`twice`), the word there chosen.
    pub fn press(&mut self, at: Place, extend: bool, twice: bool) {
        if twice {
            let word = self.word_on(at.on);
            self.go(word.start, false);
            self.go(word.end, true);
            self.word = Some(word);
        } else {
            self.word = None;
            self.go(at.caret, extend);
        }
    }

    /// The pointer moved to `at`, held down since it was pressed: chosen from there to here, by whole words where a
    /// double press began it.
    pub fn drag(&mut self, at: Place) {
        let Some(held) = self.word.clone() else { return self.go(at.caret, true) };
        let word = self.word_on(at.on);
        if word.start < held.start {
            self.anchor = held.end;
            self.go(word.start, true);
        } else {
            self.anchor = held.start;
            self.go(word.end.max(held.end), true);
        }
    }

    /// `edit` done, but what the clipboard is needed for (see `edit`): with `extend`, the caret moved with the
    /// selection kept from where it began.
    fn take(&mut self, edit: Edit, extend: bool) {
        match edit {
            Edit::Step { forward, by_word } => {
                let chosen = self.selection();
                let to = match by_word {
                    true => self.step_word(self.caret, forward),
                    // (From a selection, to its end that way.)
                    false if !extend && !chosen.is_empty() => if forward { chosen.end } else { chosen.start },
                    false => self.step(self.caret, forward),
                };
                self.go(to, extend);
            }
            Edit::End { forward } => self.go(if forward { self.text.len() } else { 0 }, extend),
            Edit::Erase { forward, by_word } => {
                if by_word && self.caret == self.anchor {
                    self.anchor = self.step_word(self.caret, forward);
                }
                // (At its very end by words: nothing, not the character on the other side.)
                if !(by_word && self.caret == self.anchor) {
                    self.erase(forward);
                }
            }
            Edit::All => self.choose_all(),
            Edit::Copy | Edit::Cut | Edit::Paste => {}
        }
    }

    pub fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn string(&self) -> String {
        String::from_utf16_lossy(&self.text)
    }

    /// The caret at `to`, the selection kept from where it started if `extend`.
    pub fn go(&mut self, to: usize, extend: bool) {
        self.caret = to.min(self.text.len());
        if !extend {
            self.anchor = self.caret;
        }
        self.follow = true;
    }

    /// From `at`, one character on (or back): a pair of surrogates is one.
    pub fn step(&self, at: usize, forward: bool) -> usize {
        if forward {
            if at >= self.text.len() {
                return at;
            }
            if high(self.text[at]) && self.text.get(at + 1).is_some_and(|&next| low(next)) { at + 2 } else { at + 1 }
        } else {
            if at == 0 {
                return 0;
            }
            if at >= 2 && low(self.text[at - 1]) && high(self.text[at - 2]) { at - 2 } else { at - 1 }
        }
    }

    /// `put` in place of the selection, as much of it as there is room for (no pair of surrogates cut).
    pub fn put(&mut self, put: &[u16]) {
        let selection = self.selection();
        let room = self.most.saturating_sub(self.text.len() - selection.len());
        let mut taken = put.len().min(room);
        if taken > 0 && taken < put.len() && high(put[taken - 1]) {
            taken -= 1;
        }
        self.word = None;
        self.text.splice(selection.clone(), put[..taken].iter().copied());
        self.go(selection.start + taken, false);
    }

    /// The selection taken away, or with none, the character before (or after) the caret.
    pub fn erase(&mut self, forward: bool) {
        if self.caret == self.anchor {
            self.anchor = self.step(self.caret, forward);
        }
        self.put(&[]);
    }
}

/// How the pointer is on words being written: pressed there (with Shift, on from where the selection began, the second
/// of a double press), or moved there held down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hand {
    Pressed { extend: bool, twice: bool },
    Moved,
}

impl Typing {
    pub fn by_hand(&mut self, at: Place, how: Hand) {
        match how {
            Hand::Pressed { extend, twice } => self.press(at, extend, twice),
            Hand::Moved => self.drag(at),
        }
    }
}

/// Shift and Ctrl, held down as a key comes. (Ctrl with Alt is AltGr, writing a character on many keyboards: not held.)
#[derive(Clone, Copy, Default, Debug)]
pub struct Held {
    pub shift: bool,
    pub ctrl: bool,
}

impl Held {
    pub fn now() -> Held {
        let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(key.0)) } < 0;
        Held { shift: down(VK_SHIFT), ctrl: down(VK_CONTROL) && !down(VK_MENU) }
    }
}

/// What a key does with words being written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edit {
    Step { forward: bool, by_word: bool },
    End { forward: bool },
    Erase { forward: bool, by_word: bool },
    All,
    Copy,
    Cut,
    Paste,
}

impl Edit {
    /// What `key` does, with what is held: none, a key for the box's window.
    pub fn of(key: VIRTUAL_KEY, held: Held) -> Option<Edit> {
        Some(match key {
            VK_LEFT | VK_RIGHT => Edit::Step { forward: key == VK_RIGHT, by_word: held.ctrl },
            VK_HOME | VK_END => Edit::End { forward: key == VK_END },
            VK_DELETE if held.shift && !held.ctrl => Edit::Cut,
            VK_BACK | VK_DELETE => Edit::Erase { forward: key == VK_DELETE, by_word: held.ctrl },
            VK_INSERT if held.ctrl => Edit::Copy,
            VK_INSERT if held.shift => Edit::Paste,
            VK_A if held.ctrl => Edit::All,
            VK_C if held.ctrl => Edit::Copy,
            VK_X if held.ctrl => Edit::Cut,
            VK_V if held.ctrl => Edit::Paste,
            _ => return None,
        })
    }

    /// Whether it changes what is written.
    pub fn writes(self) -> bool {
        matches!(self, Edit::Erase { .. } | Edit::Cut | Edit::Paste)
    }
}

/// How much of what is pasted a box takes: the first line of it, a line itself, or all of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lines {
    One,
    Many,
}

/// `edit` done in the box whose words `with` lends what it is given to, each time it is asked (the window `hwnd` reads
/// and writes the clipboard, never while they are lent: it may be asked something else meanwhile).
pub fn edit(hwnd: HWND, edit: Edit, held: Held, lines: Lines, with: &mut dyn FnMut(&mut dyn FnMut(&mut Typing))) {
    match edit {
        Edit::Copy | Edit::Cut => {
            let mut chosen = None;
            with(&mut |typing| chosen = typing.chosen());
            let Some(chosen) = chosen else { return };
            let copied = crate::clipboard::put(hwnd, &[(crate::clipboard::TEXT, crate::clipboard::utf16_z(&chosen))]);
            if copied && edit == Edit::Cut {
                with(&mut |typing| typing.put(&[]));
            }
        }
        Edit::Paste => {
            let Some(copied) = crate::clipboard::text(hwnd) else { return };
            let units: Vec<u16> = pasted(&copied, lines).encode_utf16().collect();
            with(&mut |typing| typing.put(&units));
        }
        edit => with(&mut |typing| typing.take(edit, held.shift)),
    }
}

/// What a box takes of `copied` pasted in it: as much as `lines` has it, its tabs as spaces, nothing else in it that is
/// not written (as none is taken from the keys).
fn pasted(copied: &str, lines: Lines) -> String {
    let taken = match lines {
        Lines::One => copied.lines().next().unwrap_or_default(),
        Lines::Many => copied,
    };
    taken.chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|c| *c == '\n' || !c.is_control()).collect()
}

/// `key` done in the one-line box whose words `with` lends (see `edit`), where it is one that does something there:
/// whether it is.
pub fn key(hwnd: HWND, key: VIRTUAL_KEY, held: Held, with: &mut dyn FnMut(&mut dyn FnMut(&mut Typing))) -> bool {
    let Some(asked) = Edit::of(key, held) else { return false };
    edit(hwnd, asked, held, Lines::One, with);
    true
}

/// The words of `text`, each from where to where: those Windows' word breaker finds in it, as a text in Japanese where
/// kana is written in it, else as one in Chinese (which finds an alphabet's words between their spaces as well).
/// (Its dictionary for a language is Windows' own, there with that language: without it, each character of Chinese or
/// Japanese is a word.) What it finds no word in is told apart by its kind: letters and digits together, signs together, spaces none.
fn words(text: &[u16]) -> Vec<Range<usize>> {
    let mut found = found_words(text);
    found.sort_by_key(|word| word.start);
    let mut words: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    for word in found {
        by_kind(text, at..word.start.max(at), &mut words);
        // (The spaces it counts as part of a word are none of it.)
        let space = |unit: &u16| char::from_u32(u32::from(*unit)).is_some_and(char::is_whitespace);
        let (start, mut end) = (word.start.max(at), word.end);
        while end > start && space(&text[end - 1]) {
            end -= 1;
        }
        if end > start {
            words.push(start..end);
        }
        at = at.max(word.end);
    }
    by_kind(text, at..text.len(), &mut words);
    words
}

/// `within` of `text` told apart by the kind of what is written, onto `words`.
fn by_kind(text: &[u16], within: Range<usize>, words: &mut Vec<Range<usize>>) {
    #[derive(PartialEq, Clone, Copy)]
    enum Kind {
        Space,
        Letter,
        Sign,
    }
    let mut at = within.start;
    // (Of the word before it in `words`, none: that is Windows' own.)
    let mut last = None;
    for character in char::decode_utf16(text.get(within.clone()).unwrap_or_default().iter().copied()) {
        let (kind, wide) = match character {
            Ok(c) if c.is_whitespace() => (Kind::Space, c.len_utf16()),
            Ok(c) if c.is_alphanumeric() || c == '_' => (Kind::Letter, c.len_utf16()),
            Ok(c) => (Kind::Sign, c.len_utf16()),
            Err(_) => (Kind::Sign, 1),
        };
        if kind != Kind::Space {
            match words.last_mut().filter(|_| last == Some(kind)) {
                Some(word) => word.end = at + wide,
                None => words.push(at..at + wide),
            }
        }
        last = Some(kind);
        at += wide;
    }
}

/// The words Windows' word breaker finds in `text` (see `words`).
fn found_words(text: &[u16]) -> Vec<Range<usize>> {
    use windows::core::HSTRING;
    use windows::Data::Text::WordsSegmenter;
    let kana = |unit: &u16| (0x3041..=0x30FF).contains(unit);
    let language = if text.iter().any(kana) { "ja" } else { "zh-Hans" };
    let read = || -> windows::core::Result<Vec<Range<usize>>> {
        let segments = WordsSegmenter::CreateWithLanguage(&HSTRING::from(language))?.GetTokens(&HSTRING::from_wide(text))?;
        segments
            .into_iter()
            .map(|segment| {
                let at = segment.SourceTextSegment()?;
                let start = (at.StartPosition as usize).min(text.len());
                Ok(start..(start + at.Length as usize).min(text.len()))
            })
            .collect()
    };
    read().unwrap_or_default()
}

/// The input method's words and choices put at a caret in `hwnd` (its client area, px: where it is, how tall), in the
/// face `face` `size` px tall, as the words written there.
pub fn place_ime(hwnd: windows::Win32::Foundation::HWND, at: windows::Win32::Foundation::POINT, tall: i32, face: &str, size: i32) {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::{DEFAULT_CHARSET, LOGFONTW};
    use windows::Win32::UI::Input::Ime::{ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionFontW, ImmSetCompositionWindow, CANDIDATEFORM, CFS_EXCLUDE, CFS_POINT, COMPOSITIONFORM};
    unsafe {
        let context = ImmGetContext(hwnd);
        if context.is_invalid() {
            return;
        }
        let _ = ImmSetCompositionWindow(context, &COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: at, ..Default::default() });
        let around = RECT { left: at.x, top: at.y, right: at.x + 1, bottom: at.y + tall };
        let _ = ImmSetCandidateWindow(context, &CANDIDATEFORM { dwIndex: 0, dwStyle: CFS_EXCLUDE, ptCurrentPos: POINT { x: around.left, y: around.bottom }, rcArea: around });
        let mut font = LOGFONTW { lfHeight: -size, lfWeight: 400, lfCharSet: DEFAULT_CHARSET, ..Default::default() };
        for (unit, to) in face.encode_utf16().zip(font.lfFaceName.iter_mut()) {
            *to = unit;
        }
        let _ = ImmSetCompositionFontW(context, &font);
        let _ = ImmReleaseContext(hwnd, context);
    }
}

/// Where in `layout` the point `(x, y)` is, as the position a caret put there would have.
pub fn at_point(layout: &IDWriteTextLayout, x: f32, y: f32) -> usize {
    let (mut trailing, mut inside, mut metrics) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
    let _ = unsafe { layout.HitTestPoint(x, y, &mut trailing, &mut inside, &mut metrics) };
    (metrics.textPosition + if trailing.as_bool() { metrics.length } else { 0 }) as usize
}

/// The same, with the character it is on (see `Place`).
pub fn place_at(layout: &IDWriteTextLayout, x: f32, y: f32) -> Place {
    let (mut trailing, mut inside, mut metrics) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
    let _ = unsafe { layout.HitTestPoint(x, y, &mut trailing, &mut inside, &mut metrics) };
    let on = metrics.textPosition as usize;
    Place { caret: on + if trailing.as_bool() { metrics.length as usize } else { 0 }, on }
}

impl Typing {
    /// Where a point `x` across it is, on one line, `to` telling how far across its `n`th unit begins.
    pub fn place_across(&self, x: f32, to: impl Fn(usize) -> f32) -> Place {
        let mut on = 0;
        while on < self.text.len() {
            let next = self.step(on, true);
            let (from, past) = (to(on), to(next));
            if x < past || next == self.text.len() {
                return Place { caret: if x < (from + past) / 2.0 { on } else { next }, on };
            }
            on = next;
        }
        Place::default()
    }
}

/// Where a caret at `at` is drawn in `layout`: its left, its top, and how tall.
pub fn caret_at(layout: &IDWriteTextLayout, at: usize) -> (f32, f32, f32) {
    let (mut x, mut y, mut metrics) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
    let _ = unsafe { layout.HitTestTextPosition(at as u32, false, &mut x, &mut y, &mut metrics) };
    (x, metrics.top, metrics.height)
}

/// The line of `layout` that `at` is on: where it starts and ends (before its line break).
pub fn line_of(layout: &IDWriteTextLayout, at: usize) -> (usize, usize) {
    let mut count = 0;
    let _ = unsafe { layout.GetLineMetrics(None, &mut count) };
    let mut lines = vec![DWRITE_LINE_METRICS::default(); count as usize];
    let _ = unsafe { layout.GetLineMetrics(Some(&mut lines), &mut count) };
    let mut start = 0;
    for (index, line) in lines.iter().enumerate() {
        let end = start + line.length as usize;
        if at < end || index + 1 == lines.len() {
            return (start, end - line.newlineLength as usize);
        }
        start = end;
    }
    (0, 0)
}

pub fn height_of(layout: &IDWriteTextLayout) -> f32 {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    let _ = unsafe { layout.GetMetrics(&mut metrics) };
    metrics.height
}


#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Typing {
        let mut typing = Typing::most(200);
        typing.put(&text.encode_utf16().collect::<Vec<_>>());
        typing
    }

    fn told(text: &str) -> Vec<String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        words(&units).into_iter().map(|word| String::from_utf16_lossy(&units[word])).collect()
    }

    fn at(on: usize, after: bool) -> Place {
        Place { caret: on + usize::from(after), on }
    }

    const CTRL: Held = Held { shift: false, ctrl: true };
    const SHIFT: Held = Held { shift: true, ctrl: false };
    const BOTH: Held = Held { shift: true, ctrl: true };
    const NONE: Held = Held { shift: false, ctrl: false };

    /// A key done in `typing` alone (no window: one the clipboard is not needed for).
    fn pressed(typing: &mut Typing, which: VIRTUAL_KEY, held: Held) {
        assert!(key(HWND::default(), which, held, &mut |change| change(typing)));
    }

    /// Words are told apart as they are written: an alphabet's by their spaces and signs, Chinese by what is a word there
    /// (Windows' own dictionary, there where Chinese is installed, as where this is run), signs together a word of their own, no spaces in any.
    #[test]
    fn words_are_told_apart_in_each_writing() {
        assert_eq!(told("weekly report v2"), ["weekly", "report", "v2"]);
        assert_eq!(told("  a, b  "), ["a", ",", "b"]);
        assert_eq!(told("明天下午开会"), ["明天", "下午", "开会"]);
        assert_eq!(told("发送 report 给小王"), ["发送", "report", "给", "小", "王"]);
        assert_eq!(told(""), Vec::<String>::new());
        assert_eq!(told("   "), Vec::<String>::new());
        assert_eq!(told("👍👍 ok"), ["👍", "👍", "ok"]);
        // (Every unit but the spaces' is in one, in order, none in two.)
        for text in ["会议纪要（终稿）_v3.docx", "a\u{301}b 日本語テスト、です。", "https://example.com/a?b=c", "3.14 元/斤"] {
            let units: Vec<u16> = text.encode_utf16().collect();
            let found = words(&units);
            assert!(found.windows(2).all(|two| two[0].end <= two[1].start), "{text}: {found:?}");
            let held: usize = found.iter().map(|word| word.len()).sum();
            assert_eq!(held, text.chars().filter(|c| !c.is_whitespace()).map(char::len_utf16).sum::<usize>(), "{text}");
        }
    }

    /// Ctrl with an arrow goes to where a word begins, with Shift choosing as it goes, with Backspace and Delete taking
    /// away as far. What is chosen is taken away alone.
    #[test]
    fn a_step_by_words() {
        let mut typing = typed("weekly report v2");
        pressed(&mut typing, VK_LEFT, CTRL);
        assert_eq!(typing.caret, 14);
        pressed(&mut typing, VK_LEFT, CTRL);
        assert_eq!(typing.caret, 7);
        pressed(&mut typing, VK_RIGHT, BOTH);
        assert_eq!(typing.chosen().as_deref(), Some("report "));
        pressed(&mut typing, VK_BACK, CTRL);
        assert_eq!(typing.string(), "weekly v2");
        pressed(&mut typing, VK_BACK, CTRL);
        assert_eq!((typing.string().as_str(), typing.caret), ("v2", 0));
        pressed(&mut typing, VK_BACK, CTRL);
        assert_eq!(typing.string(), "v2", "nothing before it");
        pressed(&mut typing, VK_DELETE, CTRL);
        assert_eq!(typing.string(), "");
        let mut typing = typed("明天下午开会");
        pressed(&mut typing, VK_LEFT, CTRL);
        assert_eq!(typing.caret, 4);
        pressed(&mut typing, VK_BACK, CTRL);
        assert_eq!(typing.string(), "明天开会");
    }

    /// The keys every box takes: a character at a time (a pair of surrogates one), a selection left by its end that way,
    /// its ends, all of it, and none of another key's.
    #[test]
    fn the_keys_of_a_box() {
        let mut typing = typed("a👍b");
        pressed(&mut typing, VK_LEFT, NONE);
        pressed(&mut typing, VK_LEFT, SHIFT);
        assert_eq!(typing.chosen().as_deref(), Some("👍"));
        pressed(&mut typing, VK_RIGHT, NONE);
        assert_eq!((typing.caret, typing.anchor), (3, 3));
        pressed(&mut typing, VK_HOME, SHIFT);
        assert_eq!(typing.chosen().as_deref(), Some("a👍"));
        pressed(&mut typing, VK_END, NONE);
        assert_eq!((typing.caret, typing.anchor), (4, 4));
        pressed(&mut typing, VK_A, CTRL);
        pressed(&mut typing, VK_DELETE, NONE);
        assert!(typing.text.is_empty());
        assert_eq!(Edit::of(VK_A, NONE), None, "a letter is written, not done");
        assert_eq!(Edit::of(VK_DELETE, SHIFT), Some(Edit::Cut));
        assert_eq!(Edit::of(VK_INSERT, SHIFT), Some(Edit::Paste));
        assert_eq!(Edit::of(VK_INSERT, CTRL), Some(Edit::Copy));
        assert_eq!(Edit::of(VK_INSERT, NONE), None);
    }

    /// A press puts the caret, held and moved it chooses, a double press chooses a word and then goes by words, either
    /// way. Between words, the spaces there.
    #[test]
    fn the_pointer_puts_the_caret_and_chooses() {
        let mut typing = typed("weekly report v2");
        typing.press(at(2, true), false, false);
        assert_eq!((typing.caret, typing.anchor), (3, 3));
        typing.drag(at(5, true));
        assert_eq!(typing.chosen().as_deref(), Some("kly"));
        typing.press(at(8, false), true, false);
        assert_eq!(typing.chosen().as_deref(), Some("kly r"), "with Shift, on from where it began");
        // (On the last letter's further half: the word it is on, not the one after.)
        typing.press(at(12, true), false, true);
        assert_eq!(typing.chosen().as_deref(), Some("report"));
        typing.drag(at(14, false));
        assert_eq!(typing.chosen().as_deref(), Some("report v2"));
        typing.drag(at(1, false));
        assert_eq!((typing.chosen().as_deref(), typing.caret), (Some("weekly report"), 0));
        typing.press(at(6, false), false, true);
        assert_eq!(typing.chosen().as_deref(), Some(" "));
        let mut empty = typed("");
        empty.press(Place::default(), false, true);
        assert_eq!(empty.chosen(), None);
    }

    /// What is pasted: a line of it, or all, with nothing in it that is not written.
    #[test]
    fn what_is_pasted() {
        assert_eq!(pasted("one\ttwo\u{7}\nthree", Lines::One), "one two");
        assert_eq!(pasted("one\ttwo\u{7}\nthree", Lines::Many), "one two\nthree");
        assert_eq!(pasted("", Lines::One), "");
    }

    /// What is written unseen is not copied, nor told apart in words: a step by words goes to its end.
    #[test]
    fn a_secret_is_not_read_out() {
        let mut typing = Typing::secret(40);
        typing.put(&"open sesame".encode_utf16().collect::<Vec<_>>());
        pressed(&mut typing, VK_LEFT, CTRL);
        assert_eq!(typing.caret, 0);
        typing.press(at(6, false), false, true);
        assert_eq!(typing.selection(), 0..11);
        assert_eq!(typing.chosen(), None);
        assert!(key(HWND::default(), VK_X, CTRL, &mut |change| change(&mut typing)));
        assert_eq!(typing.string(), "open sesame", "not cut either");
    }

    /// A point across a line is on the character drawn there, the caret before it on its nearer half, after it on the
    /// other.
    #[test]
    fn a_point_across_a_line() {
        let typing = typed("abc");
        let to = |n: usize| n as f32 * 10.0;
        assert_eq!(typing.place_across(-3.0, to), at(0, false));
        assert_eq!(typing.place_across(14.0, to), at(1, false));
        assert_eq!(typing.place_across(16.0, to), at(1, true));
        assert_eq!(typing.place_across(99.0, to), at(2, true));
        assert_eq!(typed("").place_across(5.0, to), Place::default());
    }
}
