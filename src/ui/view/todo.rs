//! The to-dos' lane (see `crate::todo`): its head (how many are left, and a plus to add one), the field to add one in,
//! and the items, those not done first, then a line for those done (folded or open) and them, the last done first.
//!
//! An item ticked is ticked where it is, its box filled and its tick drawn, its words struck through; a moment after,
//! it sinks to the top of those done. Each item moves from where it was drawn to where it now goes (a new one drops
//! from the field to the top), as what it says changes: they move at the frame they are drawn in, in the lane of every
//! window that shows them alike (see `PLACES`). An item taken out fades where it was as those after it close up (see
//! `LEAVING`).
//!
//! An item written in where it shows (see `ui::todo::edit`) is drawn as it was, its words those written, the caret in
//! them in the accent, what is chosen marked, its buttons put away (its time shown as it was).

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::*;
use crate::todo::{Day, Item};

/// An item's row, the field, the line of those done and the line saying how many more there are (DIPs).
const ROW: f32 = 32.0;
const FIELD: f32 = FIELD_TALL;
const FIELD_GAP: f32 = 6.0;
const DONE_HEAD: f32 = 30.0;
const MORE: f32 = 26.0;
/// A box to tick (DIPs, square), and the gap after it.
pub(super) const BOX: f32 = 18.0;
const BOX_GAP: f32 = 10.0;
/// What a press on an item's time, or its buttons as the pointer is on it, takes (DIPs).
const ACT: f32 = 24.0;
/// How much room the lane's list is laid out in, whole: room for six items.
pub(super) const TODO_TALL: f32 = 6.0 * ROW;

/// How long an item ticked stays where it was (its tick drawn) before it sinks among those done; how long its tick
/// takes to draw (as a mark chosen), its box's colour coming before (as colours change); how long an item takes to move
/// to its new place (as a list is reordered).
const SINK: Duration = Duration::from_millis(600);
const TICK: Duration = crate::ui::motion::STANDARD;
const FILL: Duration = crate::ui::motion::QUICK;
const MOVE: Duration = crate::ui::motion::STANDARD;

/// What a press on the lane lands on: an item (by its place among the note's and what it is: see `key_of`), its box,
/// its words (written in where they show, one not done), its time (or the button that sets one), the button that takes
/// it out; the field, the button that sets the time of the one being written, the head's plus; the line of those done
/// (folded or opened by it) and what clears them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TodoHit {
    Row(u32, u64),
    Words(u32, u64),
    Tick(u32, u64),
    Due(u32, u64),
    Remove(u32, u64),
    Field,
    FieldDue,
    Add,
    Done,
    Clear,
    /// The red dot in the head: what was changed is not saved (see `problem_card`).
    Problem,
}

impl TodoHit {
    /// The item it is on, where it is on one: its place among the note's, and what it is.
    pub fn item(self) -> Option<(usize, u64)> {
        match self {
            TodoHit::Row(n, key) | TodoHit::Words(n, key) | TodoHit::Tick(n, key) | TodoHit::Due(n, key) | TodoHit::Remove(n, key) => Some((n as usize, key)),
            _ => None,
        }
    }
}

/// What an item is known by while it moves: its words, and which of the items with those words it is.
pub fn key_of(items: &[&Item], n: usize) -> u64 {
    let text = &items[n].text;
    let nth = items[..n].iter().filter(|item| &item.text == text).count();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (text, nth).hash(&mut hasher);
    hasher.finish()
}

/// The field to add an item in, as it is being written in its window (see `ui::todo`): whether it is, its words
/// (UTF-16), the caret and where the selection began, whether the caret shows now, and the time set for it (its label);
/// and the item written in where it shows in its stead, where one is.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub struct Field {
    pub writing: bool,
    pub text: Vec<u16>,
    pub caret: usize,
    pub anchor: usize,
    pub caret_on: bool,
    pub due: Option<String>,
    pub edit: Option<Editing>,
    /// The calendar's form to add, where it is up (see `calendar::Form`).
    pub form: Option<super::calendar::Form>,
}

/// An item written in where it shows (see `ui::todo::edit`): the `n`th, keyed `key`, its words as written (UTF-16), the
/// caret and where the selection began, and whether the caret shows now.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Editing {
    pub n: u32,
    pub key: u64,
    pub text: Vec<u16>,
    pub caret: usize,
    pub anchor: usize,
    pub caret_on: bool,
}

/// An item as its row shows it.
#[derive(Clone, PartialEq, Debug)]
struct Row {
    n: u32,
    key: u64,
    text: String,
    done: bool,
    /// Its time's label, and whether it is due by today (said in the accent).
    label: Option<String>,
    soon: bool,
    /// How far its tick is drawn (0 not ticked, 1 ticked).
    tick: f32,
    /// How lit it is, opened from its notification (see `ui::todo::lit`).
    lit: f32,
}

impl Hash for Row {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.n, self.key, &self.text, self.done, &self.label, self.soon, self.tick.to_bits(), self.lit.to_bits()).hash(state);
    }
}

/// The lane's items as it shows them: those not done (and those just ticked, still where they were), in their order;
/// those done, the last done first; whether those are shown (opened) or folded into their line; the field (none in a
/// small lane), as its window has it; and, while anything moves, the time (for the lane to be drawn anew each frame).
/// The item written in where it shows, where one is (see `Editing`).
#[derive(Clone, PartialEq, Debug)]
pub struct TodoLane {
    undone: Vec<Row>,
    done: Vec<Row>,
    open: bool,
    field: Option<Field>,
    moving: u64,
    edit: Option<Editing>,
}

impl Hash for TodoLane {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (&self.undone, &self.done, self.open, &self.field, self.moving, &self.edit).hash(state);
    }
}

thread_local! {
    /// Items ticked here, each drawn where it was among those not done (its place there) till `SINK` after it was ticked.
    static TICKED: RefCell<Vec<(u64, usize, Instant)>> = const { RefCell::new(Vec::new()) };
    /// Items unticked here, each drawn unticking (its tick going back the way it came) till `TICK` after.
    static UNTICKED: RefCell<Vec<(u64, Instant)>> = const { RefCell::new(Vec::new()) };
    /// Where each item was last drawn going (its key's, in the lane or in a shape: see `Where`): from where, to where
    /// (DIPs down the list), since when.
    static PLACES: RefCell<HashMap<(Where, u64), Place>> = RefCell::new(HashMap::new());
    /// The rows last drawn (their keys', in the lane or in a shape), each where (DIPs down the list), for one taken out
    /// to fade where it was (see `removed`).
    static DRAWN: RefCell<HashMap<(Where, u64), (Row, f32)>> = RefCell::new(HashMap::new());
    /// Rows taken out, each fading where it was drawn last (in the lane or in a shape), since when.
    static LEAVING: RefCell<Vec<(Where, Row, f32, Instant)>> = const { RefCell::new(Vec::new()) };
    /// How far the line of those done has come, and how many it last counted: it comes as the first is done, once the
    /// items it takes the place of have moved off it, and goes as the last is taken out (none: not drawn yet). And where
    /// it is down the list, moving with the items over it.
    static DONE_LINE: RefCell<Option<(crate::ui::motion::Transition, usize, crate::ui::motion::Transition)>> = const { RefCell::new(None) };
    /// Whether each list was drawn before, by `Where`, and since when a row new in one after that fades in.
    static LISTED: RefCell<[bool; 2]> = const { RefCell::new([false; 2]) };
    static CAME: RefCell<HashMap<(Where, u64), Instant>> = RefCell::new(HashMap::new());
    /// An item added here just now (its key): it drops from the field, not from nowhere.
    static ADDED: RefCell<Option<u64>> = const { RefCell::new(None) };
    /// Whether the last drawing of the lane had anything moving, and of the to-dos in a shape.
    static MOVING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BENCH_MOVING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether those done are shown, not folded into their line.
    static OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// How open those done are drawn, going toward `OPEN` (the chevron turning, those done fading in as they open).
    static OPENING: RefCell<crate::ui::motion::Transition> = RefCell::new(crate::ui::motion::Transition::settled(1.0));
    /// Where the caret was drawn in the field (or the words of the item written in where it shows), from their corner
    /// (DIPs: across, down, how tall), and how large its words are, for the input method's words to be put there as
    /// they are.
    static CARET: std::cell::Cell<(f32, f32, f32, f32)> = const { std::cell::Cell::new((0.0, 0.0, 0.0, 0.0)) };
    /// How far the words of the item written in where it shows were last drawn scrolled (DIPs), for its caret to show.
    static EDIT_SHIFT: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

/// The item `key` ticked here, `slot`th among those not done: drawn there a moment (see `SINK`).
pub fn ticked(key: u64, slot: usize) {
    TICKED.with_borrow_mut(|ticked| {
        ticked.retain(|(each, ..)| *each != key);
        ticked.push((key, slot, Instant::now()));
    });
}

/// Where the items are drawn: the lane's list, or a shape's (see `paint_bench`), each its places.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Where {
    Lane,
    Bench,
}

/// The item `key` unticked here: its tick drawn going back the way it came (see `UNTICKED`).
pub fn unticked(key: u64) {
    TICKED.with_borrow_mut(|ticked| ticked.retain(|(each, ..)| *each != key));
    UNTICKED.with_borrow_mut(|unticked| {
        unticked.retain(|(each, _)| *each != key);
        unticked.push((key, Instant::now()));
    });
}

/// Where an item is drawn going: from where, to where (DIPs down the list), since when.
type Place = (f32, f32, Instant);

/// How long a row taken out takes to fade (as a thing goes: see `motion::leaving`).
const LEAVE: Duration = crate::ui::motion::leaving(MOVE);

/// The items `keys` taken out here: each fades where it was drawn, as those after it close up.
pub fn removed(keys: &[u64]) {
    let now = Instant::now();
    let drawn: Vec<(Where, Row, f32)> = DRAWN.with_borrow(|drawn| drawn.iter().filter(|((_, key), _)| keys.contains(key)).map(|((at, _), (row, y))| (*at, row.clone(), *y)).collect());
    LEAVING.with_borrow_mut(|leaving| leaving.extend(drawn.into_iter().map(|(at, row, y)| (at, row, y, now))));
}

/// The rows `keys` taken from the list `at` only (folded away there): each fades where it was drawn.
fn removed_from(at: Where, keys: &[u64]) {
    let now = Instant::now();
    let drawn: Vec<(Where, Row, f32)> = DRAWN.with_borrow(|drawn| drawn.iter().filter(|((each, key), _)| *each == at && keys.contains(key)).map(|((at, _), (row, y))| (*at, row.clone(), *y)).collect());
    LEAVING.with_borrow_mut(|leaving| leaving.extend(drawn.into_iter().map(|(at, row, y)| (at, row, y, now))));
}

/// The rows taken out from the list `at` still fading at `now`, each drawn at its place from `top` down, as clear as it
/// still is: whether any is.
fn paint_leaving(frame: &dyn Canvas, scene: &Scene, (left, top, width): (f32, f32, f32), at: Where, now: Instant) -> bool {
    let long = if crate::ui::motion::reduced() { crate::ui::motion::REDUCED } else { LEAVE };
    LEAVING.with_borrow_mut(|leaving| {
        leaving.retain(|(_, _, _, since)| now.saturating_duration_since(*since) < long);
        let mut any = false;
        for (_, row, y, since) in leaving.iter().filter(|(each, ..)| *each == at) {
            let t = now.saturating_duration_since(*since).as_secs_f32() / long.as_secs_f32();
            frame.fade(1.0 - crate::ui::motion::LEAVE.at(t));
            paint_row(frame, scene, (left, top + y, width), row, 1.0, None, &mut Vec::new());
            frame.unfade();
            any = true;
        }
        any
    })
}

/// How clear the clearest of the rows taken out from the list `at` still is at `now` (0: none is).
fn still_shown(at: Where, now: Instant) -> f32 {
    let long = if crate::ui::motion::reduced() { crate::ui::motion::REDUCED } else { LEAVE };
    LEAVING.with_borrow(|leaving| leaving.iter().filter(|(each, ..)| *each == at).map(|(.., since)| 1.0 - crate::ui::motion::LEAVE.at(now.saturating_duration_since(*since).as_secs_f32() / long.as_secs_f32())).fold(0.0, f32::max))
}

/// Each of `targets` (a row and where it goes down the list `at`) where it is drawn at `now`, moved from where it was
/// drawn going (`added`, the one just added, dropping from over the list, fading in as it comes), and how clear (one new
/// in the list, added elsewhere or put back, fading in where it is): and whether any is still on its way. Each kept as
/// drawn (see `DRAWN`).
fn placed<'a>(at: Where, targets: &[(&'a Row, f32)], added: Option<u64>, now: Instant) -> (Vec<(&'a Row, f32, f32)>, bool) {
    let mut moving = false;
    // (With motion reduced, each where it goes at once.)
    let reduced = crate::ui::motion::reduced();
    // (A list first drawn is there at once.)
    let known = LISTED.with_borrow_mut(|listed| std::mem::replace(&mut listed[at as usize], true));
    let drawn: Vec<(&Row, f32, f32)> = PLACES.with_borrow_mut(|places| {
        targets
            .iter()
            .map(|(row, to)| {
                let place = places.entry((at, row.key)).or_insert_with(|| if added == Some(row.key) { (-(FIELD + FIELD_GAP), *to, now) } else {
                    if known {
                        CAME.with_borrow_mut(|came| came.insert((at, row.key), now));
                    }
                    (*to, *to, now)
                });
                let along = |place: &(f32, f32, Instant)| {
                    let t = if reduced { 1.0 } else { now.duration_since(place.2).as_secs_f32() / MOVE.as_secs_f32() };
                    place.0 + (place.1 - place.0) * crate::ui::motion::MOVE.at(t)
                };
                if place.1 != *to {
                    *place = (along(place), *to, now);
                }
                let y = along(place);
                let came = CAME.with_borrow(|came| came.get(&(at, row.key)).map(|since| now.saturating_duration_since(*since)));
                let long = if reduced { crate::ui::motion::REDUCED } else { MOVE };
                let fade = match came {
                    Some(since) if since < long => {
                        moving = true;
                        crate::ui::motion::ENTER.at(since.as_secs_f32() / long.as_secs_f32())
                    }
                    _ if place.0 < 0.0 => ((y - place.0) / (place.1 - place.0).max(1.0)).clamp(0.0, 1.0),
                    _ => 1.0,
                };
                moving |= (y - to).abs() > 0.01;
                (*row, y, fade)
            })
            .collect()
    });
    DRAWN.with_borrow_mut(|kept| {
        kept.retain(|(each, _), _| *each != at);
        kept.extend(drawn.iter().map(|(row, y, _)| ((at, row.key), ((*row).clone(), *y))));
    });
    (drawn, moving)
}

/// The item `key` added here: it drops from the field.
pub fn added(key: u64) {
    ADDED.with_borrow_mut(|added| *added = Some(key));
}

/// Those done shown, or folded into their line.
pub fn toggle_open() {
    let open = !OPEN.with(std::cell::Cell::get);
    OPEN.with(|kept| kept.set(open));
    let now = Instant::now();
    let reduced = crate::ui::motion::reduced();
    OPENING.with_borrow_mut(|opening| {
        let (long, curve) = if reduced { (crate::ui::motion::REDUCED, crate::ui::motion::LINEAR) } else if open { (MOVE, crate::ui::motion::ENTER) } else { (LEAVE, crate::ui::motion::LEAVE) };
        opening.toward(if open { 1.0 } else { 0.0 }, now, (long, curve), (long, curve));
    });
    // Folded: those done drawn fade where they were, as the list closes up. Opened: those still fading so are not.
    if open {
        LEAVING.with_borrow_mut(|leaving| leaving.retain(|(at, row, ..)| !(*at == Where::Lane && row.done)));
    } else {
        let keys: Vec<u64> = DRAWN.with_borrow(|drawn| drawn.iter().filter(|((at, _), (row, _))| *at == Where::Lane && row.done).map(|((_, key), _)| *key).collect());
        removed_from(Where::Lane, &keys);
    }
}

/// How clear the line of those done is at `now` with `done` of them, going `down` the list, whether it is on its way, how
/// many it says, and how far down it is (see `DONE_LINE`).
fn done_line(done: usize, down: f32, now: Instant) -> (f32, bool, usize, f32) {
    use crate::ui::motion::{leaving, Transition, LEAVE, LINEAR, REDUCED};
    let to = if done > 0 { 1.0 } else { 0.0 };
    DONE_LINE.with_borrow_mut(|line| {
        let (way, counted, place) = line.get_or_insert_with(|| (Transition::settled(to), done, Transition::settled(down)));
        let reduced = crate::ui::motion::reduced();
        if done > 0 && (reduced || way.value(now) <= 0.0) {
            place.jump(down);
        } else if done > 0 {
            place.toward(down, now, (MOVE, crate::ui::motion::MOVE), (MOVE, crate::ui::motion::MOVE));
        }
        if done > 0 {
            *counted = done;
        }
        let ways = if reduced { ((REDUCED, LINEAR), (REDUCED, LINEAR)) } else { ((MOVE, LINEAR), (leaving(MOVE), LEAVE)) };
        let moving = way.toward(to, now, ways.0, ways.1);
        // (Coming, in the second half of the time the items take to move off its place.)
        let at = way.value(now);
        let seen = if done > 0 { (2.0 * at - 1.0).clamp(0.0, 1.0) } else { at };
        (seen, moving || !place.done(now), *counted, place.value(now))
    })
}

/// How open those done are drawn at `now` (see `OPENING`), and whether it is still on its way.
fn opening(now: Instant) -> (f32, bool) {
    OPENING.with_borrow(|opening| (opening.value(now), !opening.done(now)))
}

thread_local! {
    /// Where the words written on a lane were last drawn as they are written in (DIPs from the left of where a press on
    /// them is told from, see `HitBox`): before it where they are moved along for the caret to show. Each of the to-dos'
    /// field, the item written in where it shows and the calendar's form its own: all may be drawn in one frame.
    static WORDS_AT: std::cell::Cell<[f32; 3]> = const { std::cell::Cell::new([0.0; 3]) };
}

/// Which of `WORDS_AT` is that of the words where `hit` is.
fn words_of(hit: Hit) -> usize {
    match hit {
        Hit::Calendar(_) => 0,
        Hit::Todo(TodoHit::Words(..)) => 1,
        _ => 2,
    }
}

/// Where the words written where `hit` is were last drawn (see `WORDS_AT`).
pub fn words_at(hit: Hit) -> f32 {
    WORDS_AT.get()[words_of(hit)]
}

/// The words written where `hit` is drawn at `at` (see `WORDS_AT`).
pub(super) fn words_drawn(hit: Hit, at: f32) {
    let mut words = WORDS_AT.get();
    words[words_of(hit)] = at;
    WORDS_AT.set(words);
}

/// Where the caret was last drawn in the field (see `CARET`).
pub fn caret() -> (f32, f32, f32, f32) {
    CARET.with(std::cell::Cell::get)
}

/// The caret drawn at `at` in what else is written in as the field is (the calendar's form: see `CARET`).
pub(super) fn caret_drawn(at: (f32, f32, f32, f32)) {
    CARET.with(|caret| caret.set(at));
}

/// How far the words of the item written in where it shows were last drawn scrolled (see `EDIT_SHIFT`).
pub fn edit_shift() -> f32 {
    EDIT_SHIFT.with(std::cell::Cell::get)
}

/// The colours a box ticked is filled with and its tick drawn in (and a choice marked, in the time's picker): glass's
/// white on dark glass, a clear blue on light; chart paper's its signal; Windows 11's its accent.
pub fn mark(theme: &Theme) -> (Color, Color) {
    match theme.skin {
        Skin::Glass if theme.dark => (Color::hex(0xFFFFFF, 1.0), Color::hex(0x1B1B22, 1.0)),
        Skin::Glass => (super::super::theme::glass_blue(false), Color::hex(0xFFFFFF, 1.0)),
        Skin::Paper => (theme.signal, if theme.dark { Color::hex(0x14231F, 1.0) } else { Color::hex(0xFFFFFF, 1.0) }),
        Skin::Fluent => (super::super::theme::accent(theme.dark), if theme.dark { Color::hex(0x000000, 1.0) } else { Color::hex(0xFFFFFF, 1.0) }),
    }
}

/// The colour a time due by today is said in: chart paper's signal; else the system's accent.
pub fn soon(theme: &Theme) -> Color {
    match theme.skin {
        Skin::Paper => theme.signal,
        // (Glass's own blue, the day chosen's box's: the system's, a deeper one, showed beside it as another.)
        Skin::Glass => super::super::theme::glass_blue(theme.dark),
        _ => super::super::theme::accent(theme.dark),
    }
}

/// The to-dos' lane: whole (`full`), the head, the field and the items; small, the head and the item due soonest.
pub(super) fn todo_lane(full: bool, lang: Lang) -> Vec<Block> {
    let list = crate::todo::list();
    let items = list.items();
    let today = Day::today();
    let zh = lang == Lang::Zh;
    let now = Instant::now();
    let row = |n: usize, tick: f32| {
        let item = items[n];
        Row {
            n: n as u32,
            key: key_of(&items, n),
            text: item.text.clone(),
            done: item.done,
            label: item.due.map(|due| due.label(today, zh)),
            soon: item.due.is_some_and(|due| due.by(today)) && !item.done,
            tick,
            lit: crate::ui::todo::lit(item, now),
        }
    };
    // Those just ticked here stay where they were (and those unticked since are no longer).
    let keys: Vec<u64> = (0..items.len()).map(|n| key_of(&items, n)).collect();
    // (Where those gone were drawn forgotten.)
    PLACES.with_borrow_mut(|places| places.retain(|(_, key), _| keys.contains(key)));
    let ticked: Vec<(usize, usize, f32)> = TICKED.with_borrow_mut(|ticked| {
        ticked.retain(|(key, _, since)| now.duration_since(*since) < SINK && keys.iter().position(|each| each == key).is_some_and(|n| items[n].done));
        // (With motion reduced, drawn at once.)
        let reduced = crate::ui::motion::reduced();
        ticked.iter().map(|(key, slot, since)| (keys.iter().position(|each| each == key).unwrap(), *slot, if reduced { 1.0 } else { (now.duration_since(*since).as_secs_f32() / TICK.as_secs_f32()).min(1.0) })).collect()
    });
    // Those just unticked here, unticking (with motion reduced, at once).
    let unticked: Vec<(u64, f32)> = UNTICKED.with_borrow_mut(|unticked| {
        unticked.retain(|(key, since)| now.duration_since(*since) < TICK && keys.iter().position(|each| each == key).is_some_and(|n| !items[n].done));
        let reduced = crate::ui::motion::reduced();
        unticked.iter().map(|(key, since)| (*key, if reduced { 0.0 } else { 1.0 - (now.duration_since(*since).as_secs_f32() / TICK.as_secs_f32()).min(1.0) })).collect()
    });
    let untick = |n: usize| unticked.iter().find(|(key, _)| *key == keys[n]).map_or(0.0, |(_, tick)| *tick);
    let mut undone: Vec<Row> = (0..items.len()).filter(|n| !items[*n].done).map(|n| row(n, untick(n))).collect();
    let mut placed: Vec<(usize, usize, f32)> = ticked.clone();
    placed.sort_by_key(|(_, slot, _)| *slot);
    for (n, slot, tick) in placed {
        undone.insert(slot.min(undone.len()), row(n, tick));
    }
    let done: Vec<Row> = (0..items.len()).filter(|n| items[*n].done && !ticked.iter().any(|(t, ..)| t == n)).map(|n| row(n, 1.0)).collect();
    let lit = undone.iter().any(|row| row.lit > 0.0);
    let moving = if MOVING.with(std::cell::Cell::get) || !ticked.is_empty() || !unticked.is_empty() || lit { crate::station::now_ms() } else { 0 };
    let count = match undone.iter().filter(|row| !row.done).count() {
        0 => String::new(),
        n => n.to_string(),
    };
    let head = head(lang.pick("待办", "To-do"), count, "", crate::todo::unsaved());
    if full {
        return vec![head, Block::Todo { lane: TodoLane { undone, done, open: OPEN.with(std::cell::Cell::get), field: Some(Field::default()), moving, edit: None }, tall: TODO_TALL }];
    }
    // Small: the one shown first, alone.
    let lits: Vec<f32> = items.iter().map(|item| crate::ui::todo::lit(item, now)).collect();
    let shown = shown_first(&items, &lits).map(|n| row(n, 0.0));
    vec![head, Block::Todo { lane: TodoLane { undone: shown.into_iter().collect(), done: Vec::new(), open: false, field: None, moving, edit: None }, tall: ROW }]
}

/// Of `items`, the one not done that is due soonest (else the first not done).
fn soonest(items: &[&Item]) -> Option<usize> {
    let undone = || (0..items.len()).filter(|n| !items[*n].done);
    undone().filter(|n| items[*n].due.is_some()).min_by_key(|n| items[*n].due).or_else(|| undone().next())
}

/// Of `items` (each as lit as `lits` has it), the one a small lane shows, or shows first: the one lit, opened from its
/// notification, else the one due soonest (else the first not done).
fn shown_first(items: &[&Item], lits: &[f32]) -> Option<usize> {
    (0..items.len()).find(|&n| !items[n].done && lits[n] > 0.0).or_else(|| soonest(items))
}

/// The field of `lanes`' to-do lane shown as it is being written (see `Field`), and the item written in where it shows
/// as it is, in the lane whole, small or in a shape. The calendar's form to add on its lane, whole, where it is up.
pub fn write_in(lanes: &mut [Lane], field: &Field) {
    for lane in lanes.iter_mut().filter(|lane| lane.id == "todo" || lane.id == "calendar") {
        for block in &mut lane.blocks {
            match block {
                Block::Todo { lane, .. } => {
                    if lane.field.is_some() {
                        lane.field = Some(field.clone());
                    }
                    lane.edit = field.edit.clone();
                }
                Block::Bench(Bench::Todo(_, edit, _)) => *edit = field.edit.clone(),
                Block::Calendar(lane) if lane.full => lane.form = field.form.clone(),
                Block::Bench(Bench::Calendar(shaped)) => *shaped.form_mut() = field.form.clone(),
                _ => {}
            }
        }
    }
}

/// How tall the to-do block is: the field (in a whole lane) and the list's room.
pub(super) fn height(lane: &TodoLane, tall: f32) -> f32 {
    SHELF_GAP + if lane.field.is_some() { FIELD + FIELD_GAP } else { 0.0 } + tall
}

/// What the card of the red dot in the head says: what was changed is not saved, and what is to be done.
pub fn problem_card(scene: &Scene) -> Option<Lane> {
    let says = scene.lang.pick("请检查便签文件夹，稍后将再次尝试", "Check the notes folder. Glance will try again").to_string();
    crate::todo::unsaved().then(|| super::calendar::told_card("todo", scene.lang.pick("待办未能保存", "To-dos not saved").to_string(), vec![(Icon::Info, None, says)], scene.theme.ink("todo")))
}

/// The to-dos' head: its title, how many are left, and the plus that adds one (the field taken to write in). What was
/// changed not saved (`unsaved`), a red dot before it, told of by its card.
pub(super) fn paint_head(frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32), (title, count, unsaved): (&str, &str, bool), hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let title_width = frame.measure(title, theme.title);
    let row = y + (HEAD - theme.title.size) / 2.0 - 1.0;
    frame.text(title, theme.title, theme.text, left, row, width, Align::Start);
    frame.text(count, theme.small, theme.text3, left + title_width + 8.0, row + 1.0, width, Align::Start);
    let button = y + (HEAD - MEDIA_ROW) / 2.0;
    pressed(frame, scene, hits, Hit::Todo(TodoHit::Add), Icon::Add, left + width - MEDIA_ROW, button, false);
    if unsaved {
        let x = left + width - 2.0 * MEDIA_ROW;
        frame.icon(Icon::SquareCheck, Point { x: x + MEDIA_ROW / 2.0, y: button + MEDIA_ROW / 2.0 }, 15.0, theme.text2);
        frame.fill_circle(theme.signal, Point { x: x + MEDIA_ROW / 2.0 + 6.0, y: button + MEDIA_ROW / 2.0 - 6.0 }, 3.5);
        hits.push((x, button, MEDIA_ROW, MEDIA_ROW, Hit::Todo(TodoHit::Problem)));
    }
}

/// The field and the items, from (`left`, `y`), `width` across (`pad` in from the lane's edges), in a list room `tall`
/// high.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint(frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32), pad: f32, lane: &TodoLane, tall: f32, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let mut top = y + SHELF_GAP;
    if let Some(field) = &lane.field {
        // (Concentric with the lane's corners: see `field_fit`.)
        let (out, round) = field_fit(theme, theme.radius, pad);
        paint_field(frame, scene, (left - out, top, width + 2.0 * out), round, field, hits);
        top += FIELD + FIELD_GAP;
    }
    let lang = scene.lang;
    let undone = lane.undone.len();
    let done = lane.done.len();
    // Where each goes, as the room takes them: those not done as many as fit (the last place saying how many more,
    // where not all do), the line of those done under them and, opened, as many of those as fit after.
    let head_room = if done > 0 { DONE_HEAD } else { 0.0 };
    let fit_undone = if undone as f32 * ROW + head_room <= tall { undone } else { ((tall - head_room - MORE) / ROW).floor().max(0.0) as usize };
    let more = undone - fit_undone.min(undone);
    // (One lit, opened from its notification, past those that fit: in the last place of them while it is.)
    let mut shown: Vec<&Row> = lane.undone.iter().take(fit_undone).collect();
    if let (Some(lit), Some(last)) = (lane.undone.iter().skip(fit_undone).find(|row| row.lit > 0.0), shown.last_mut()) {
        *last = lit;
    }
    let mut targets: Vec<(&Row, f32)> = shown.into_iter().enumerate().map(|(at, row)| (row, at as f32 * ROW)).collect();
    let after_undone = fit_undone as f32 * ROW + if more > 0 { MORE } else { 0.0 };
    let done_head = after_undone;
    let mut done_more = 0;
    if lane.open && done > 0 {
        let room = tall - done_head - DONE_HEAD;
        let fit = if done as f32 * ROW <= room { done } else { ((room - MORE) / ROW).floor().max(0.0) as usize };
        done_more = done - fit.min(done);
        targets.extend(lane.done.iter().take(fit).enumerate().map(|(at, row)| (row, done_head + DONE_HEAD + at as f32 * ROW)));
    }
    // Each moved from where it was drawn going, those taken out fading where they were.
    let now = Instant::now();
    let added = ADDED.with_borrow_mut(Option::take);
    let (drawn, mut moving) = placed(Where::Lane, &targets, added, now);
    moving |= lane.undone.iter().any(|row| row.tick > 0.0);
    // (Those done fading in as they open.)
    let (opened, opening) = opening(now);
    moving |= opening;
    let (line, line_moving, counted, line_at) = done_line(done, done_head, now);
    moving |= line_moving;
    frame.clip(left - 4.0, top, width + 8.0, tall);
    moving |= paint_leaving(frame, scene, (left, top, width), Where::Lane, now);
    MOVING.with(|was| was.set(moving));
    if moving {
        GLIDING.with(|gliding| gliding.set(true));
    }
    for (row, at, fade) in drawn {
        let fade = if row.done && lane.done.iter().any(|done| done.key == row.key) { fade * opened } else { fade };
        paint_row(frame, scene, (left, top + at, width), row, fade, lane.edit.as_ref(), hits);
    }
    let small = theme.small;
    let said_more = |frame: &dyn Canvas, n: usize, y: f32| {
        let says = if lang == Lang::Zh { format!("还有 {n} 项") } else { format!("{n} more") };
        frame.text(&says, small, theme.text3, left + BOX + BOX_GAP, frame.line_in(small, y, MORE), width, Align::Start);
    };
    if more > 0 {
        said_more(frame, more, top + fit_undone as f32 * ROW);
    }
    if line > 0.0 {
        let mut pressed = Vec::new();
        frame.fade(line);
        paint_done_head(frame, scene, (left, top + line_at, width), counted, opened, &mut pressed);
        frame.unfade();
        if done > 0 {
            hits.extend(pressed);
        }
        if done_more > 0 {
            said_more(frame, done_more, top + tall - MORE);
        }
    }
    frame.unclip();
    // Nothing to do: said where the items would be, as the last of them goes, and the line of those done.
    if undone == 0 && done == 0 {
        let says = lang.pick("没有待办事项", "No to-dos");
        frame.fade(1.0 - still_shown(Where::Lane, now).max(line));
        frame.text(says, small, theme.text3, left, frame.line_in(small, top, ROW), width, Align::Start);
        frame.unfade();
    }
}

/// The field at (`left`, `y`), `width` across: a plus, the words written (or what to write), the time set for them, and
/// the button that sets it; while it is written in, ringed in the mark's colour (Windows 11's a bar of its accent under
/// it), its caret and selection shown.
fn paint_field(frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32), round: f32, field: &Field, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let (mark, _) = mark(theme);
    let ring = scene.on(Hit::Todo(TodoHit::Field), field.writing);
    let lit = scene.lit(Hit::Todo(TodoHit::Field)) * (1.0 - ring);
    paint_field_ground(frame, theme, (left, y, width), round, lit, ring);
    let middle = y + FIELD / 2.0;
    frame.icon(Icon::Add, Point { x: left + FIELD_ICON_AT, y: middle }, FIELD_ICON, theme.text3);
    // The time's button, and the time set before it.
    let button = left + width - ACT - (FIELD - ACT) / 2.0;
    lit_button(frame, scene, Hit::Todo(TodoHit::FieldDue), (button, y + (FIELD - ACT) / 2.0, ACT, ACT), theme.control_radius.min(ACT / 2.0), theme.hover, &mut |lit| {
        frame.icon(Icon::Calendar, Point { x: button + ACT / 2.0, y: y + FIELD / 2.0 }, 15.0, theme.text2.mix(theme.text, lit));
    });
    hits.push((button, y + (FIELD - ACT) / 2.0, ACT, ACT, Hit::Todo(TodoHit::FieldDue)));
    let mut words_right = button - 4.0;
    let small = theme.small;
    if let Some(due) = &field.due {
        let chip = frame.measure(due, small) + 14.0;
        let x = words_right - chip;
        frame.fill_rounded(theme.track, x, y + (FIELD - 22.0) / 2.0, chip, 22.0, (round - (FIELD - 22.0) / 2.0).max(4.0));
        frame.text(due, small, theme.text, x + 7.0, frame.line_in(small, y, FIELD), chip, Align::Start);
        words_right = x - 6.0;
    }
    let words_left = left + FIELD_WORDS;
    let room = (words_right - words_left).max(0.0);
    let font = theme.body;
    let line_y = frame.line_in(font, y, FIELD);
    // (The caret, and what is chosen, as tall as a line of it, across the middle.)
    let (caret_top, caret_tall) = (middle - font.size * 0.65, font.size * 1.3);
    if field.text.is_empty() {
        let says = scene.lang.pick("添加待办，回车保存", "Add a to-do, Enter to save");
        frame.text(&fitted(frame, says, font, room), font, theme.text3, words_left, line_y, room + 1.0, Align::Start);
    }
    // Scrolled so that the caret shows.
    let text = String::from_utf16_lossy(&field.text);
    let before = |at: usize| frame.measure(&String::from_utf16_lossy(&field.text[..at.min(field.text.len())]), font);
    let caret_x = before(field.caret);
    let shift = (caret_x - room + 2.0).max(0.0);
    frame.clip(words_left, y, room, FIELD);
    if field.caret != field.anchor {
        let (from, to) = (before(field.caret.min(field.anchor)), before(field.caret.max(field.anchor)));
        frame.fill(mark.alpha(0.3), words_left + from - shift, caret_top, to - from, caret_tall);
    }
    frame.text(&text, font, theme.text, words_left - shift, line_y, room + shift + 200.0, Align::Start);
    if field.writing && field.caret_on {
        frame.fill(theme.text, words_left + caret_x - shift, caret_top, 1.2, caret_tall);
    }
    frame.unclip();
    if field.writing {
        CARET.with(|caret| caret.set((words_left + caret_x - shift - left, caret_top - y, caret_tall, font.size)));
    }
    // (Only the window its words are written in shows any: see `ui::todo::field`.)
    if !field.text.is_empty() {
        words_drawn(Hit::Todo(TodoHit::Field), words_left - shift - left);
    }
    hits.push((left, y, width, FIELD, Hit::Todo(TodoHit::Field)));
}

/// A to-do's box at (`bx`, `by`), ruled round, `lit` under the pointer, `pressed` as large as it is, as clear as `fade`:
/// ticked (`tick`, 0 to 1), filled and its tick drawn left to right as it is ticked.
pub(super) fn paint_box(frame: &dyn Canvas, theme: &Theme, (bx, by): (f32, f32), tick: f32, lit: f32, pressed: f32, fade: f32) {
    let (mark, on_mark) = mark(theme);
    let radius = match theme.skin {
        Skin::Glass => BOX / 2.0,
        Skin::Paper => 5.0,
        Skin::Fluent => 4.0,
    };
    let filled = crate::ui::motion::ENTER.at(tick * TICK.as_secs_f32() / FILL.as_secs_f32());
    frame.zoomed(bx + BOX / 2.0, by + BOX / 2.0, pressed, &mut || {
        if filled < 1.0 {
            let edge = theme.text3.mix(mark, lit);
            frame.stroke_rounded(Fill::Solid(edge.alpha(fade)), bx + 0.8, by + 0.8, BOX - 1.6, BOX - 1.6, radius, 1.6);
        }
        if tick > 0.0 {
            frame.fill_rounded(mark.alpha(filled).alpha(fade), bx, by, BOX, BOX, radius);
            frame.clip_part(bx, by, BOX, BOX, crate::ui::motion::MOVE.at(tick), false);
            frame.icon(Icon::Check, Point { x: bx + BOX / 2.0, y: by + BOX / 2.0 }, BOX * 0.72, on_mark.alpha(fade));
            frame.unclip();
        }
    });
}

/// An item's row at (`left`, `y`), `width` across, `fade` faded in (dropping from the field): its box, its words (struck
/// through, done), its time; as the pointer is on it, the buttons that set its time (where it has none) and take it out.
/// Where it is the one written in where it shows (`edit`), the words written there, scrolled for its caret to show, the
/// caret in the accent and what is chosen marked, and no buttons.
#[allow(clippy::too_many_arguments)]
fn paint_row(frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32), row: &Row, fade: f32, edit: Option<&Editing>, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let (n, key) = (row.n, row.key);
    let edit = edit.filter(|edit| (edit.n, edit.key) == (n, key) && !row.done);
    let on = edit.is_none() && matches!(scene.hover, Some(Hit::Todo(hit)) if hit.item() == Some((n as usize, key)));
    // (How lit it is, coming and going: as the most lit of what is on it is, its buttons fading in and out with it.)
    let row_lit = if edit.is_none() { [TodoHit::Row(n, key), TodoHit::Words(n, key), TodoHit::Tick(n, key), TodoHit::Due(n, key), TodoHit::Remove(n, key)].into_iter().map(|hit| scene.lit(Hit::Todo(hit))).fold(0.0, f32::max) } else { 0.0 };
    let alpha = |color: Color| color.alpha(fade);
    // Lit, opened from its notification: a wash of the accent behind it all.
    if row.lit > 0.0 {
        frame.fill_rounded(soon(theme).alpha(0.24 * row.lit * fade), left - 6.0, y + 1.0, width + 12.0, ROW - 2.0, theme.control_radius.min((ROW - 2.0) / 2.0));
    }
    let bx = left;
    let tick = Hit::Todo(TodoHit::Tick(n, key));
    paint_box(frame, theme, (bx, y + (ROW - BOX) / 2.0), row.tick, scene.lit(tick), scene.pressed(tick), fade);
    hits.push((bx - 4.0, y, BOX + 8.0, ROW, Hit::Todo(TodoHit::Tick(n, key))));
    // Its time, at the end (a button where the pointer is on it), and its buttons before it as it is.
    let small = theme.small;
    let mut right = left + width;
    let remove = Hit::Todo(TodoHit::Remove(n, key));
    let due = Hit::Todo(TodoHit::Due(n, key));
    let act = |frame: &dyn Canvas, hits: &mut Vec<HitBox>, x: f32, hit: Hit, icon: Icon| {
        let fading = row_lit < 1.0;
        if fading {
            frame.fade(row_lit);
        }
        lit_button(frame, scene, hit, (x, y + (ROW - ACT) / 2.0, ACT, ACT), theme.control_radius.min(ACT / 2.0), theme.hover, &mut |lit| {
            frame.icon(icon, Point { x: x + ACT / 2.0, y: y + ROW / 2.0 }, 14.0, theme.text2.mix(theme.text, lit));
        });
        if fading {
            frame.unfade();
        }
        if on {
            hits.push((x, y + (ROW - ACT) / 2.0, ACT, ACT, hit));
        }
    };
    if row_lit > 0.0 {
        right -= ACT;
        act(frame, hits, right, remove, Icon::Close);
        right -= 2.0;
        if row.label.is_none() && !row.done {
            right -= ACT;
            act(frame, hits, right, due, Icon::Calendar);
        }
    }
    if let Some(label) = &row.label {
        let bold = Font { weight: 600.0, ..small };
        let font = if row.soon { bold } else { small };
        let color = if row.done { theme.text3 } else if row.soon { soon(theme) } else { theme.text2 };
        let wide = frame.measure(label, font) + 12.0;
        let x = right - wide;
        let lit = if row.done { 0.0 } else { scene.lit(due) };
        frame.zoomed(x + wide / 2.0, y + ROW / 2.0, scene.pressed(due), &mut || {
            if lit > 0.0 {
                frame.fill_rounded(theme.hover.alpha(lit), x, y + (ROW - ACT) / 2.0, wide, ACT, 6.0);
            }
            frame.text(label, font, alpha(color), x + 6.0, frame.line_in(font, y, ROW), wide, Align::Start);
        });
        if !row.done {
            hits.push((x, y + (ROW - ACT) / 2.0, wide, ACT, due));
        }
        right = x - 4.0;
    }
    // Its words, struck through as it is ticked; written in where they show, those written (and pressed there, the caret
    // put where they were pressed: see `ui::todo::caret_at`).
    let font = theme.body;
    let words_left = left + BOX + BOX_GAP;
    let room = (right - words_left).max(0.0);
    if !row.done && row.tick == 0.0 {
        hits.push((words_left, y, room, ROW, Hit::Todo(TodoHit::Words(n, key))));
    }
    if let Some(edit) = edit {
        paint_edit(frame, scene, (words_left, y, room), edit);
        hits.push((left, y, width, ROW, Hit::Todo(TodoHit::Row(n, key))));
        return;
    }
    let shown = fitted(frame, &row.text, font, room);
    let ink = theme.text.mix(theme.text3, if row.done { 1.0 } else { crate::ui::motion::MOVE.at(row.tick) });
    let text_y = frame.line_in(font, y, ROW);
    frame.text(&shown, font, alpha(ink), words_left, text_y, room + 1.0, Align::Start);
    let struck = if row.done { 1.0 } else { crate::ui::motion::MOVE.at(row.tick) };
    if struck > 0.0 {
        let wide = frame.measure(&shown, font).min(room);
        frame.fill(alpha(ink), words_left, y + ROW / 2.0 + 0.5, wide * struck, 1.2);
    }
    hits.push((left, y, width, ROW, Hit::Todo(TodoHit::Row(n, key))));
}

/// The words of an item written in where it shows, in its row's room for them at (`left`, `y`), `room` across: as its
/// words are drawn at rest, scrolled for the caret to show, what is chosen marked, the caret in the accent while it
/// shows. Where the caret is (and how far they are scrolled) kept for the input method and for presses on them.
fn paint_edit(frame: &dyn Canvas, scene: &Scene, (left, y, room): (f32, f32, f32), edit: &Editing) {
    let theme = scene.theme;
    let font = theme.body;
    let middle = y + ROW / 2.0;
    let (caret_top, caret_tall) = (middle - font.size * 0.65, font.size * 1.3);
    let before = |at: usize| frame.measure(&String::from_utf16_lossy(&edit.text[..at.min(edit.text.len())]), font);
    let caret_x = before(edit.caret);
    let shift = (caret_x - room + 2.0).max(0.0);
    frame.clip(left, y, room, ROW);
    if edit.caret != edit.anchor {
        let (from, to) = (before(edit.caret.min(edit.anchor)), before(edit.caret.max(edit.anchor)));
        frame.fill(mark(theme).0.alpha(0.3), left + from - shift, caret_top, to - from, caret_tall);
    }
    frame.text(&String::from_utf16_lossy(&edit.text), font, theme.text, left - shift, frame.line_in(font, y, ROW), room + shift + 200.0, Align::Start);
    if edit.caret_on {
        frame.fill(soon(theme), left + caret_x - shift, caret_top, 1.2, caret_tall);
    }
    frame.unclip();
    CARET.with(|caret| caret.set((caret_x - shift, caret_top - y, caret_tall, font.size)));
    EDIT_SHIFT.with(|kept| kept.set(shift));
    words_drawn(Hit::Todo(TodoHit::Words(edit.n, edit.key)), -shift);
}

/// The line of those done at (`left`, `y`), `width` across: how many, folded or open (a press on it turns it), and what
/// clears them.
fn paint_done_head(frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32), done: usize, open: f32, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    frame.fill(theme.rule, left, y + 2.0, width, 1.0);
    let small = theme.small;
    let says = format!("{} {done}", scene.lang.pick("已完成", "Done"));
    let font = Font { weight: 600.0, ..small };
    let lit = scene.lit(Hit::Todo(TodoHit::Done));
    let text_y = frame.line_top(font, y + 2.0 + (DONE_HEAD - 2.0) / 2.0);
    frame.text(&says, font, theme.text2.mix(theme.text, lit), left, text_y, width, Align::Start);
    let wide = frame.measure(&says, font);
    // (Turned up as they open, down as they fold.)
    let chevron = Point { x: left + wide + 12.0, y: y + 2.0 + (DONE_HEAD - 2.0) / 2.0 };
    frame.turning(chevron.x, chevron.y, std::f32::consts::PI * open, &mut || frame.icon(Icon::ChevronDown, chevron, 12.0, theme.text2));
    let clear = scene.lang.pick("清除", "Clear");
    let clear_w = frame.measure(clear, small) + 16.0;
    let x = left + width - clear_w;
    lit_button(frame, scene, Hit::Todo(TodoHit::Clear), (x, y + 2.0 + (DONE_HEAD - 2.0 - ACT) / 2.0, clear_w, ACT), 6.0, theme.hover, &mut |lit| {
        frame.text(clear, small, theme.text3.mix(theme.text, lit), x + 8.0, frame.line_top(small, y + 2.0 + (DONE_HEAD - 2.0) / 2.0), clear_w, Align::Start);
    });
    hits.push((x, y + 2.0 + (DONE_HEAD - 2.0 - ACT) / 2.0, clear_w, ACT, Hit::Todo(TodoHit::Clear)));
    hits.push((left, y, width, DONE_HEAD, Hit::Todo(TodoHit::Done)));
}

/// The to-dos for a lane in a shape: those not done, the one shown first (see `shown_first`) first, each as its row
/// says it.
pub(super) fn bench(lang: Lang) -> Bench {
    let list = crate::todo::list();
    let items = list.items();
    let now = Instant::now();
    let lits: Vec<f32> = items.iter().map(|item| crate::ui::todo::lit(item, now)).collect();
    // (One no longer listed forgotten: put back, it comes in anew.)
    let keys: Vec<u64> = (0..items.len()).filter(|n| !items[*n].done).map(|n| key_of(&items, n)).collect();
    PLACES.with_borrow_mut(|places| places.retain(|(at, key), _| *at != Where::Bench || keys.contains(key)));
    CAME.with_borrow_mut(|came| came.retain(|_, since| now.saturating_duration_since(*since) < MOVE));
    let moving = if BENCH_MOVING.with(std::cell::Cell::get) || LEAVING.with_borrow(|leaving| leaving.iter().any(|(at, ..)| *at == Where::Bench)) { crate::station::now_ms() } else { 0 };
    Bench::Todo(bench_rows(&items, &lits, Day::today(), lang == Lang::Zh), None, moving)
}

/// The rows of `items` (each as lit as `lits` has it) in a shape on `today` (see `bench`).
fn bench_rows(items: &[&Item], lits: &[f32], today: Day, zh: bool) -> Vec<BenchRow> {
    let first = shown_first(items, lits);
    let order = first.into_iter().chain((0..items.len()).filter(|n| !items[*n].done && Some(*n) != first));
    order.map(|n| (items[n].text.clone(), items[n].due.map(|due| due.label(today, zh)), items[n].due.is_some_and(|due| due.by(today)), n as u32, key_of(items, n), lits[n].to_bits())).collect()
}

/// A to-do's row in a shape (see `Bench::Todo`).
pub type BenchRow = (String, Option<String>, bool, u32, u64, u32);

/// How many rows a shape's room `h` high from `y` holds, and where the first is: in its middle where it holds one.
fn bench_top(y: f32, h: f32) -> (usize, f32) {
    let fit = ((h / ROW).floor() as usize).max(1);
    let tall = fit as f32 * ROW;
    (fit, y + ((h - tall) / 2.0).max(0.0).min(if fit > 1 { 0.0 } else { h }))
}

/// The to-dos in a shape (`x`, `y`, `w`, `h`: within its lane's padding): as many of those not done as fit, a row each,
/// the one due soonest first (the one written in where it shows, `edit`, as it is); nothing to do, said.
pub(super) fn paint_bench(frame: &dyn Canvas, scene: &Scene, (x, y, w, h): (f32, f32, f32, f32), rows: &[BenchRow], edit: Option<&Editing>, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    if rows.is_empty() {
        // (The last taken out still fading where it was.)
        frame.clip(x - 4.0, y, w + 8.0, h);
        let now = Instant::now();
        let fading = paint_leaving(frame, scene, (x, bench_top(y, h).1, w), Where::Bench, now);
        frame.unclip();
        BENCH_MOVING.with(|was| was.set(fading));
        if fading {
            GLIDING.with(|gliding| gliding.set(true));
        }
        let says = scene.lang.pick("没有待办事项", "No to-dos");
        let font = theme.small;
        frame.fade(1.0 - still_shown(Where::Bench, now));
        frame.text(&fitted(frame, says, font, w), font, theme.text3, x, frame.line_in(font, y, h), w + 1.0, Align::Start);
        frame.unfade();
        LISTED.with_borrow_mut(|listed| listed[Where::Bench as usize] = true);
        return;
    }
    let (fit, top) = bench_top(y, h);
    frame.clip(x - 4.0, y, w + 8.0, h);
    // (Each moved from where it was drawn going, those taken out fading where they were, as in the lane.)
    let rows: Vec<Row> = rows.iter().take(fit).map(|(text, label, soon, n, key, lit)| Row { n: *n, key: *key, text: text.clone(), done: false, label: label.clone(), soon: *soon, tick: 0.0, lit: f32::from_bits(*lit) }).collect();
    let targets: Vec<(&Row, f32)> = rows.iter().enumerate().map(|(at, row)| (row, at as f32 * ROW)).collect();
    let now = Instant::now();
    let (drawn, mut moving) = placed(Where::Bench, &targets, None, now);
    moving |= paint_leaving(frame, scene, (x, top, w), Where::Bench, now);
    BENCH_MOVING.with(|was| was.set(moving));
    if moving {
        GLIDING.with(|gliding| gliding.set(true));
    }
    for (row, at, fade) in drawn {
        paint_row(frame, scene, (x, top + at, w), row, fade, edit, hits);
    }
    frame.unclip();
}

#[cfg(test)]
mod done {
    use super::*;

    /// The line of those done comes once what it takes the place of has moved off it, and goes with the last of them,
    /// saying how many there were.
    #[test]
    fn the_line_of_those_done_comes_after_the_items_move() {
        let start = Instant::now();
        assert_eq!(done_line(0, 0.0, start), (0.0, false, 0, 0.0));
        let first = done_line(1, 64.0, start);
        assert!(first.0 == 0.0 && first.1 && first.2 == 1 && first.3 == 64.0, "where it goes at once: {first:?}");
        assert_eq!(done_line(1, 64.0, start + MOVE / 4).0, 0.0);
        let near = done_line(1, 64.0, start + MOVE * 3 / 4);
        assert!(near.0 > 0.3 && near.0 < 0.7, "{near:?}");
        // (Another done: it moves up with the items.)
        let up = done_line(2, 32.0, start + MOVE);
        assert!(up.0 == 1.0 && up.1 && up.2 == 2 && (up.3 - 64.0).abs() < 0.1, "{up:?}");
        let on = done_line(2, 32.0, start + MOVE * 3 / 2);
        assert!(on.3 < 60.0 && on.3 > 32.0, "{on:?}");
        assert_eq!(done_line(2, 32.0, start + MOVE * 2), (1.0, false, 2, 32.0));
        let going = done_line(0, 32.0, start + MOVE * 2);
        assert!(going.0 > 0.99 && going.1 && going.2 == 2);
        assert_eq!(done_line(0, 32.0, start + MOVE * 3).0, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of what is written in on the lanes keeps where its own words were drawn, whichever is drawn after it.
    #[test]
    fn each_field_keeps_where_its_words_are() {
        let (field, item, form) = (Hit::Todo(TodoHit::Field), Hit::Todo(TodoHit::Words(3, 77)), Hit::Calendar(crate::ui::view::calendar::CalendarHit::Field));
        words_drawn(field, 38.0);
        words_drawn(item, 0.0);
        words_drawn(form, -12.0);
        assert_eq!([field, item, form].map(words_at), [38.0, 0.0, -12.0]);
    }

    /// The search's lane and a to-do field in each skin, at rest and under the pointer, over a picture of a desktop:
    /// `GLANCE_BACKDROP=<png> GLANCE_OUT=<png> cargo test --features studio --lib -- --ignored fields_pictured` draws it.
    #[test]
    #[ignore = "writes a picture to look at"]
    #[cfg(feature = "studio")]
    fn fields_pictured() {
        use crate::ui::theme::Skin;
        use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad};
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let info = crate::reading::StaticInfo { cpu_name: String::new(), memory_modules: None, memory_speed: None, drives: Vec::new(), drive_ids: Vec::new(), network_adapter: None, board: String::new(), threads: 1, mem_total: 0, gpus: Vec::new(), found: Vec::new() };
        let prefs = crate::ui::prefs::Prefs::default();
        let seen = crate::ui::seen::Seen::default();
        let path = std::env::var("GLANCE_BACKDROP").expect("GLANCE_BACKDROP");
        let (w, h) = (900.0f32, 600.0f32);
        let scale = 2.0;
        let pixels = gfx
            .draw_offscreen(((w * scale) as u32, (h * scale) as u32), scale, |frame| unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
                let decoder = wic.CreateDecoderFromFilename(&windows::core::HSTRING::from(path.as_str()), None, windows::Win32::Foundation::GENERIC_READ, WICDecodeMetadataCacheOnLoad).unwrap();
                let converter = wic.CreateFormatConverter().unwrap();
                converter.Initialize(&decoder.GetFrame(0).unwrap(), &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).unwrap();
                let desktop = frame.dc.CreateBitmapFromWicBitmap(&converter, None).unwrap();
                frame.dc.DrawImage(&desktop, None, None, Default::default(), Default::default());
                for (row, (skin, dark)) in [(Skin::Glass, true), (Skin::Fluent, true), (Skin::Paper, false)].into_iter().enumerate() {
                    let theme = Theme::new(skin, dark);
                    let y0 = 20.0 + row as f32 * 195.0;
                    for (column, hover) in [None, Some(Hit::Search)].into_iter().enumerate() {
                        let scene = Scene { info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &[], seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover, hint: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, music_apart: false, sound_open: false, naming: None, pcs: None };
                        let lane = Rect { x: 20.0 + column as f32 * 300.0, y: y0, w: 280.0, h: 84.0 };
                        let todo = Rect { x: 20.0 + column as f32 * 300.0, y: y0 + 92.0, w: 280.0, h: 86.0 };
                        for piece in [lane, todo] {
                            let radius = theme.radius.min(piece.h / 2.0);
                            match skin {
                                Skin::Glass => crate::ui::skins::glass_sheet(frame, &theme, piece, radius, 1.0).unwrap(),
                                Skin::Fluent => frame.fill_rounded(Color::hex(0x202020, 0.92), piece.x, piece.y, piece.w, piece.h, radius),
                                Skin::Paper => {
                                    frame.fill_rounded(Color { a: 1.0, ..theme.paper }, piece.x, piece.y, piece.w, piece.h, radius);
                                    frame.stroke_rounded(Fill::Solid(theme.stroke), piece.x, piece.y, piece.w, piece.h, radius, 1.0);
                                }
                            }
                        }
                        let mut hits = Vec::new();
                        paint_search(frame, &scene, lane, "Ctrl+Alt+S", &mut hits);
                        let pad = theme.pad_x;
                        frame.text("待办", theme.title, theme.text, todo.x + pad, frame.line_top(theme.title, todo.y + 22.0), 100.0, Align::Start);
                        let (out, round) = field_fit(&theme, theme.radius, pad);
                        let field = Field { writing: column == 1, ..Field::default() };
                        let scene = Scene { hover: None, ..scene };
                        paint_field(frame, &scene, (todo.x + pad - out, todo.y + 40.0, todo.w - 2.0 * pad + 2.0 * out), round, &field, &mut hits);
                    }
                    frame.text(&format!("{skin:?}"), theme.title, Color::hex(0xFFFFFF, 1.0), 620.0, y0 + 30.0, 200.0, Align::Start);
                }
            })
            .expect("drawn");
        crate::studio::save_png(&std::path::PathBuf::from(std::env::var("GLANCE_OUT").expect("GLANCE_OUT")), (w * scale) as u32, (h * scale) as u32, &pixels).unwrap();
    }

    /// A to-do lit, opened from its notification, shows where the lane has no room for all: past those that fit, it
    /// takes the last place of them while it is lit (it was among those the lane only counted, lit where nothing showed).
    #[test]
    fn a_to_do_lit_past_those_that_fit_shows() {
        use crate::ui::theme::Skin;
        let theme = Theme::new(Skin::Glass, true);
        let info = crate::reading::StaticInfo { cpu_name: String::new(), memory_modules: None, memory_speed: None, drives: Vec::new(), drive_ids: Vec::new(), network_adapter: None, board: String::new(), threads: 1, mem_total: 0, gpus: Vec::new(), found: Vec::new() };
        let prefs = crate::ui::prefs::Prefs::default();
        let seen = crate::ui::seen::Seen::default();
        let scene = Scene { info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &[], seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, hint: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, music_apart: false, sound_open: false, naming: None, pcs: None };
        let row = |n: u32, lit: f32| Row { n, key: 1000 + u64::from(n), text: format!("{n}"), done: false, label: None, soon: false, tick: 0.0, lit };
        let ticks = |lit: Option<u32>| {
            let lane = TodoLane { undone: (0..8).map(|n| row(n, if Some(n) == lit { 1.0 } else { 0.0 })).collect(), done: Vec::new(), open: false, field: None, moving: 0, edit: None };
            let mut hits = Vec::new();
            paint(&crate::ui::view::tests::Nothing, &scene, (0.0, 0.0, 300.0), 16.0, &lane, 3.0 * ROW + MORE, &mut hits);
            let mut ticked: Vec<u32> = hits.iter().filter_map(|hit| match hit.4 { Hit::Todo(TodoHit::Tick(n, _)) => Some(n), _ => None }).collect();
            ticked.sort();
            ticked
        };
        assert_eq!(ticks(None), [0, 1, 2]);
        assert_eq!(ticks(Some(6)), [0, 1, 6]);
        assert_eq!(ticks(Some(1)), [0, 1, 2]);
    }

    /// The words of a to-do not done are pressed to write in it where it shows, not those of one done. Written in, its
    /// row keeps its time but shows no buttons, the pointer on it or not, in the lane and in a shape alike.
    #[test]
    fn a_to_do_written_in_where_it_shows_puts_its_buttons_away() {
        use crate::ui::theme::Skin;
        let theme = Theme::new(Skin::Glass, true);
        let info = crate::reading::StaticInfo { cpu_name: String::new(), memory_modules: None, memory_speed: None, drives: Vec::new(), drive_ids: Vec::new(), network_adapter: None, board: String::new(), threads: 1, mem_total: 0, gpus: Vec::new(), found: Vec::new() };
        let prefs = crate::ui::prefs::Prefs::default();
        let seen = crate::ui::seen::Seen::default();
        let scene_on = |hover: Option<Hit>| Scene { info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &[], seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover, hint: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, music_apart: false, sound_open: false, naming: None, pcs: None };
        let row = |n: u32, done: bool, label: Option<&str>| Row { n, key: 500 + u64::from(n), text: format!("item {n}"), done, label: label.map(Into::into), soon: false, tick: if done { 1.0 } else { 0.0 }, lit: 0.0 };
        let undone = vec![row(0, false, Some("18:00")), row(1, false, None)];
        let done = vec![row(2, true, None)];
        let editing = Editing { n: 0, key: 500, text: "item 0 written".encode_utf16().collect(), caret: 3, anchor: 3, caret_on: true };
        let hits_of = |edit: Option<Editing>, hover: Option<Hit>| {
            let lane = TodoLane { undone: undone.clone(), done: done.clone(), open: true, field: None, moving: 0, edit };
            let mut hits = Vec::new();
            paint(&crate::ui::view::tests::Nothing, &scene_on(hover), (0.0, 0.0, 300.0), 16.0, &lane, TODO_TALL, &mut hits);
            hits.into_iter().filter_map(|hit| match hit.4 { Hit::Todo(hit) => Some(hit), _ => None }).collect::<Vec<_>>()
        };
        let rest = hits_of(None, None);
        assert!(rest.contains(&TodoHit::Words(0, 500)) && rest.contains(&TodoHit::Words(1, 501)));
        assert!(!rest.contains(&TodoHit::Words(2, 502)), "one done is unticked first");
        let on = hits_of(None, Some(Hit::Todo(TodoHit::Row(0, 500))));
        assert!(on.contains(&TodoHit::Remove(0, 500)), "its button to take it out, the pointer on it");
        let written = hits_of(Some(editing.clone()), Some(Hit::Todo(TodoHit::Row(0, 500))));
        assert!(!written.contains(&TodoHit::Remove(0, 500)), "no buttons, written in");
        assert!(written.contains(&TodoHit::Due(0, 500)), "its time shown");
        assert!(written.contains(&TodoHit::Words(0, 500)), "its words pressed again move the caret");
        let other = hits_of(Some(editing.clone()), Some(Hit::Todo(TodoHit::Row(1, 501))));
        assert!(other.contains(&TodoHit::Remove(1, 501)), "another's buttons as they were");
        // In a shape.
        let scene = scene_on(Some(Hit::Todo(TodoHit::Row(0, 500))));
        let rows: Vec<BenchRow> = vec![("item 0".into(), Some("18:00".into()), false, 0, 500, 0f32.to_bits())];
        for (edit, buttons) in [(None, true), (Some(&editing), false)] {
            let mut hits = Vec::new();
            paint_bench(&crate::ui::view::tests::Nothing, &scene, (0.0, 0.0, 300.0, ROW), &rows, edit, &mut hits);
            assert_eq!(hits.iter().any(|hit| hit.4 == Hit::Todo(TodoHit::Remove(0, 500))), buttons, "in a shape, written in: {}", edit.is_some());
            assert!(hits.iter().any(|hit| hit.4 == Hit::Todo(TodoHit::Words(0, 500))));
        }
    }

    /// A to-do lit, opened from its notification, comes first in a shape too, and is drawn lit there.
    #[test]
    fn a_to_do_lit_comes_first_in_a_shape() {
        let today = Day::of(2026, 11, 21).unwrap();
        let item = |text: &str, hour: u32| Item { text: text.into(), done: false, due: Some(crate::todo::Due { day: today, time: Some((hour, 0)) }) };
        let items = [item("a", 18), item("b", 15), item("c", 20)];
        let items: Vec<&Item> = items.iter().collect();
        let order = |lits: &[f32]| bench_rows(&items, lits, today, true).into_iter().map(|row| (row.0, f32::from_bits(row.5))).collect::<Vec<_>>();
        assert_eq!(order(&[0.0, 0.0, 0.0]), [("b".to_string(), 0.0), ("a".to_string(), 0.0), ("c".to_string(), 0.0)]);
        assert_eq!(order(&[0.0, 0.0, 0.5]), [("c".to_string(), 0.5), ("a".to_string(), 0.0), ("b".to_string(), 0.0)]);
    }

    /// The field's words stand in its middle in every skin: their ink as far below its top as above its foot (they
    /// were placed by a line height guessed for each, up to two DIPs off in some skins, and off by as much in each).
    #[test]
    fn the_field_s_words_stand_in_its_middle() {
        use crate::ui::theme::Skin;
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let info = crate::reading::StaticInfo { cpu_name: String::new(), memory_modules: None, memory_speed: None, drives: Vec::new(), drive_ids: Vec::new(), network_adapter: None, board: String::new(), threads: 1, mem_total: 0, gpus: Vec::new(), found: Vec::new() };
        let prefs = crate::ui::prefs::Prefs::default();
        let seen = crate::ui::seen::Seen::default();
        let scale = 4.0;
        let (wide, tall) = (300.0f32, FIELD);
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            for dark in [false, true] {
                let theme = Theme::new(skin, dark);
                let scene = Scene { info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &[], seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, hint: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, music_apart: false, sound_open: false, naming: None, pcs: None };
                let (w, h) = ((wide * scale) as usize, (tall * scale) as usize);
                let paint = |words: bool| {
                    gfx.draw_offscreen((w as u32, h as u32), scale, |frame| {
                        let field = Field::default();
                        let mut hits = Vec::new();
                        if words {
                            paint_field(frame, &scene, (0.0, 0.0, wide), 8.0, &field, &mut hits);
                        } else {
                            paint_field_ground(frame, &theme, (0.0, 0.0, wide), 8.0, 0.0, 0.0);
                        }
                    })
                    .expect("drawn")
                };
                let (with, without) = (paint(true), paint(false));
                // The rows where its words are: where, across them, it differs from its ground alone.
                let from = ((FIELD_WORDS + 2.0) * scale) as usize;
                let to = ((FIELD_WORDS + 110.0) * scale) as usize;
                let inked: Vec<usize> = (0..h).filter(|row| (from..to).any(|column| (0..4).any(|c| with[(row * w + column) * 4 + c].abs_diff(without[(row * w + column) * 4 + c]) > 24))).collect();
                let (first, last) = (*inked.first().expect("words drawn") as f32, *inked.last().unwrap() as f32 + 1.0);
                let off = ((first + last) / 2.0 / scale) - tall / 2.0;
                assert!(off.abs() <= 0.5, "{skin:?} dark {dark}: words {off:+.2} DIPs off the middle");
            }
        }
    }
}
