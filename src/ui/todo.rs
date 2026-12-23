//! What a press on the to-dos' lane does (see `view::todo`), in whichever window shows it (the panel's, a widget's); the
//! field an item is written in there, its window taking the keys meanwhile (see `ui::keys`); and the picker of an item's
//! day and time (see `pick`).
//!
//! What is written in the field stays as it was written while its window gives the keys back (another window came in
//! front, the picker opened from it): written in again, it goes on from there. Enter adds it as an item, its time the
//! one set for it, else one its words name (see `todo::words`), and the field is empty for the next.
//!
//! An item not done is written in where it shows, its words pressed (the caret put where they were pressed), in the
//! field's stead: its row as it was, with the caret. Enter, or a press anywhere else, keeps what is written there (a
//! time its words name its new time, the words naming it left out, else its time as it was), Esc leaves it as it was,
//! and so does nothing written: an item is taken out by its button. It keeps its place.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_END, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{WM_APP, WM_CHAR, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP};

use super::calendar::add::Adding;
use super::typing::Typing;
use super::view::calendar::{CalendarHit, Form};
use super::view::todo::{self as lane, key_of, Field, TodoHit};
use super::view::Hit;
use crate::todo::{Day, Due, Item, List};

/// Posted to the window an item's field was written in as the picker opened from it goes: it is written in again.
pub const RESUME: u32 = WM_APP + 41;

/// How long the caret shows, and is hidden, as it blinks.
const BLINK: Duration = Duration::from_millis(530);

/// The most an item's words hold (UTF-16 units).
const MOST: usize = 500;

/// The to-do a notification of it opened the to-dos for, by its words and its time as kept (see `remind::key`), and
/// since when: lit a moment where it shows (see `lit`).
static LIT: std::sync::Mutex<Option<(String, Instant)>> = std::sync::Mutex::new(None);


/// The to-do `key` (see `remind::key`) lit where it shows, from now (none: none).
pub fn light(key: Option<String>) {
    *LIT.lock().unwrap() = key.map(|key| (key, Instant::now()));
}

/// How lit `item` is drawn at `now` (0 not at all, 1 most), as the panel opens on it.
pub fn lit(item: &Item, now: Instant) -> f32 {
    let lit = LIT.lock().unwrap();
    let Some((key, since)) = lit.as_ref() else { return 0.0 };
    if crate::remind::key(item).as_ref() != Some(key) {
        return 0.0;
    }
    let since = now.saturating_duration_since(*since);
    if since >= super::motion::LIT_FOR {
        return 0.0;
    }
    super::motion::lit(since)
}

/// What a press on the lane asks of the window it is in, besides what it did itself.
pub enum Act {
    Nothing,
    /// The field written in: the window is to take the keys (see `write_in`).
    Write,
    /// The picker of a time opened, from where on the lane it was pressed (see `ui::pick::open_todo`).
    Pick(PickFor),
    /// The `n`th item, as it is, written in where it shows (see `edit`).
    Edit(usize, Item),
}

/// What the picker sets the time of: the item being written in the field, or the `n`th item, as it is.
#[derive(Clone, PartialEq, Debug)]
pub enum PickFor {
    Field,
    Item(usize, Item),
}

/// The `n`th item where it is still the one keyed `key` (see `key_of`).
fn item_at(list: &List, n: usize, key: u64) -> Option<Item> {
    let items = list.items();
    (n < items.len() && key_of(&items, n) == key).then(|| items[n].clone())
}

/// A press on the lane, on `hit`: done (ticked, unticked, taken out, cleared, those done folded or shown), or asked of
/// its window (see `Act`).
pub fn pressed(hit: TodoHit) -> Act {
    let list = crate::todo::list();
    match hit {
        TodoHit::Tick(n, key) => {
            let (n, key) = (n as usize, key);
            if let Some(item) = item_at(&list, n, key) {
                if item.done {
                    crate::todo::tick(n, &item, false);
                    lane::unticked(key);
                } else {
                    // Ticked where it is, among those not done: drawn there a moment before it sinks.
                    let slot = list.items()[..n].iter().filter(|each| !each.done).count();
                    crate::todo::tick(n, &item, true);
                    lane::ticked(key, slot);
                }
            }
            Act::Nothing
        }
        TodoHit::Remove(n, key) => {
            if let Some(item) = item_at(&list, n as usize, key) {
                lane::removed(&[key]);
                crate::todo::change_item(n as usize, &item, |list, n| list.remove(n));
            }
            Act::Nothing
        }
        TodoHit::Due(n, key) => item_at(&list, n as usize, key).map_or(Act::Nothing, |item| Act::Pick(PickFor::Item(n as usize, item))),
        TodoHit::Clear => {
            let items = list.items();
            lane::removed(&(0..items.len()).filter(|n| items[*n].done).map(|n| key_of(&items, n)).collect::<Vec<_>>());
            crate::todo::change(List::clear_done);
            Act::Nothing
        }
        TodoHit::Done => {
            lane::toggle_open();
            Act::Nothing
        }
        TodoHit::Field | TodoHit::Add => Act::Write,
        TodoHit::FieldDue => Act::Pick(PickFor::Field),
        TodoHit::Words(n, key) => item_at(&list, n as usize, key).filter(|item| !item.done).map_or(Act::Nothing, |item| Act::Edit(n as usize, item)),
        TodoHit::Row(..) => Act::Nothing,
    }
}

/// The field being written: in which window, whether that window takes the keys for it now, what is written, the time
/// set for it, since when the caret blinks, and where the field was last drawn on the screen (physical px, and the
/// screen's scale: see `placed`).
struct Writing {
    owner: isize,
    taking: bool,
    typing: Typing,
    due: Option<Due>,
    blink_from: Instant,
    at: Option<(RECT, f32)>,
    /// The window in front before its window took the keys, given the front back as they are given back by Esc.
    before: isize,
    /// Whether the input method is putting words together for it (between its composition's start and end): words on
    /// their way into the field, not in its text yet.
    composing: bool,
    /// The item written in where it shows, in the field's stead (what is written in the field kept meanwhile).
    edit: Option<Edit>,
    /// The calendar's form to add an event or a to-do, where it is up (see `calendar::add`), and whether it is what is
    /// written in (else the field: each keeps what is written in it meanwhile).
    adding: Option<Adding>,
    on_form: bool,
}

/// An item written in where it shows: the `n`th, keyed `key` (see `key_of`), as it was, and what is written for it.
struct Edit {
    n: usize,
    key: u64,
    item: Item,
    typing: Typing,
}

impl Writing {
    fn new(owner: isize, taking: bool) -> Writing {
        Writing { owner, taking, typing: Typing::most(MOST), due: None, blink_from: Instant::now(), at: None, before: 0, composing: false, edit: None, adding: None, on_form: false }
    }

    /// What the keys write in: the item written in where it shows, else the calendar's form where it is written in,
    /// else the field.
    fn typing(&mut self) -> &mut Typing {
        match (&mut self.edit, &mut self.adding) {
            (Some(edit), _) => &mut edit.typing,
            (None, Some(adding)) if self.on_form => &mut adding.typing,
            _ => &mut self.typing,
        }
    }

    /// Whether the calendar's form is what is written in (no item written in where it shows).
    fn on_form(&self) -> bool {
        self.on_form && self.adding.is_some() && self.edit.is_none()
    }
}

/// Where what is written on a lane is written in as its window takes the keys (see `begin`): the to-dos' field, the
/// calendar's form, or where it was written in before (its keys given back meanwhile: the picker, a menu).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Into {
    Field,
    Form,
    Again,
}

thread_local! {
    static WRITING: RefCell<Option<Writing>> = const { RefCell::new(None) };
}

/// The field written in in the window `owner` (its keys taken for it: see `ui::keys`), what was written in it before
/// there kept (written in another window, carried there); what answers its keys.
pub fn write_in(owner: HWND) -> super::keys::Answer {
    let mut carried = false;
    WRITING.with_borrow_mut(|writing| {
        let now = Instant::now();
        match writing {
            Some(writing) => {
                // (Carried from another window: where it was drawn there is no longer where it is. Words the input
                // method was putting together, there or here before the keys were given back, are over: their end is
                // heard by the window they were put together for, if at all.)
                if writing.owner != owner.0 as isize {
                    writing.at = None;
                    carried = writing.edit.is_some();
                }
                (writing.owner, writing.taking, writing.blink_from, writing.composing) = (owner.0 as isize, true, now, false);
            }
            None => *writing = Some(Writing::new(owner.0 as isize, true)),
        }
    });
    // (An item written in where it shows in the window it left: kept, written in there no more.)
    if carried {
        keep_edit();
    }
    Rc::new(answer)
}

/// What is written on a lane written in in `window`, `into` the field, the calendar's form or where it was (see
/// `write_in`): it comes to the front with the keys, the caret shown at once. An item written in where it shows kept
/// first.
pub fn begin(window: &super::window::Window, into: Into) {
    keep_edit();
    take(window);
    aim(into);
}

/// What the keys write in aimed `into` the field, the calendar's form (where it is up) or where they wrote.
fn aim(into: Into) {
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut() {
            match into {
                Into::Field => writing.on_form = false,
                Into::Form => writing.on_form = writing.adding.is_some(),
                Into::Again => {}
            }
        }
    });
}

/// The calendar's form put up on `day`, at `now` (seconds since 1970), an event's calendar `home` (see
/// `calendar::add`), in place of any up before: to be written in (see `begin`).
pub fn open_form(day: Day, now: i64, home: Option<String>) {
    WRITING.with_borrow_mut(|writing| {
        let writing = writing.get_or_insert_with(|| Writing::new(0, false));
        writing.adding = Some(Adding::new(day, now, home));
    });
}

/// The calendar's form put away, what is written in it with it.
pub fn close_form() {
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut() {
            (writing.adding, writing.on_form) = (None, false);
        }
    });
}

/// Whether the calendar's form is up.
pub fn form_up() -> bool {
    WRITING.with_borrow(|writing| writing.as_ref().is_some_and(|writing| writing.adding.is_some()))
}

/// The calendar's form, where it is up, changed by `change`: what that gives back.
pub fn change_form<R>(change: impl FnOnce(&mut Adding) -> R) -> Option<R> {
    WRITING.with_borrow_mut(|writing| writing.as_mut().and_then(|writing| writing.adding.as_mut()).map(change))
}

/// The calendar's form as it is, where it is up.
pub fn form() -> Option<Adding> {
    WRITING.with_borrow(|writing| writing.as_ref().and_then(|writing| writing.adding.clone()))
}

/// `window` taking the keys for what is written on its lane (unless it does), the caret shown at once.
fn take(window: &super::window::Window) {
    let owner = window.hwnd;
    if writing(owner) {
        WRITING.with_borrow_mut(|writing| {
            if let Some(writing) = writing.as_mut() {
                writing.blink_from = Instant::now();
            }
        });
        return;
    }
    let before = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    super::keys::take(owner, write_in(owner));
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut() {
            writing.before = if before == owner { 0 } else { before.0 as isize };
        }
    });
    window.take_keys(true);
}

/// The `n`th item, as `item`, written in where it shows in `window`, its caret `caret` into its words: what is written
/// in another item, or in this one in another window, kept first; what is written in this one there kept, its caret
/// moved.
pub fn edit(window: &super::window::Window, n: usize, item: Item, caret: usize) {
    let owner = window.hwnd.0 as isize;
    let same = WRITING.with_borrow(|writing| writing.as_ref().is_some_and(|writing| writing.owner == owner && writing.edit.as_ref().is_some_and(|edit| edit.n == n && edit.item == item)));
    if !same {
        keep_edit();
    }
    take(window);
    let key = key_of(&crate::todo::list().items(), n);
    WRITING.with_borrow_mut(|writing| {
        let Some(writing) = writing.as_mut() else { return };
        let edit = writing.edit.get_or_insert_with(|| {
            let mut typing = Typing::most(MOST);
            typing.put(&item.text.encode_utf16().collect::<Vec<_>>());
            Edit { n, key, item, typing }
        });
        edit.typing.go(caret, false);
        writing.blink_from = Instant::now();
    });
}

/// The item written in where it shows, where one is: what is written there kept (see `edited`), and written in no more.
fn keep_edit() {
    let Some(edit) = WRITING.with_borrow_mut(|writing| writing.as_mut().and_then(|writing| writing.edit.take())) else { return };
    if let Some(item) = edited(&edit.item, &edit.typing.string(), Day::today()) {
        crate::todo::change_item(edit.n, &edit.item, |list, n| {
            list.set_text(n, item.text);
            list.set_due(n, item.due);
        });
    }
}

/// `item` as it is kept once `written` is written for it on `today`: its words those written, a time they name its time
/// (the words naming it left out: see `todo::words`), else its time as it was. Nothing to change where nothing is
/// written (it is taken out by its button, not by its words cleared), or the same as it was.
fn edited(item: &Item, written: &str, today: Day) -> Option<Item> {
    let written = written.trim();
    if written.is_empty() {
        return None;
    }
    let (words, named) = crate::todo::words(written, today);
    let kept = Item { text: words, due: named.or(item.due), ..item.clone() };
    (kept != *item).then_some(kept)
}

/// Whether a press on `hit` keeps what is written on a lane being written in: the field, its time's button and the
/// head's plus, where the field is written in. The words of the item written in where it shows, where one is. The
/// calendar's form's words, its segments and its chips, where it is written in. (A press anywhere else gives the keys
/// back: see `end`.)
pub fn keeps(hit: Hit) -> bool {
    WRITING.with_borrow(|writing| match writing.as_ref() {
        Some(Writing { edit: Some(edit), .. }) => hit == Hit::Todo(TodoHit::Words(edit.n as u32, edit.key)),
        Some(writing) if writing.on_form() => matches!(hit, Hit::Calendar(CalendarHit::Field | CalendarHit::Kind(_) | CalendarHit::When | CalendarHit::Calendars | CalendarHit::Repeat)),
        _ => matches!(hit, Hit::Todo(TodoHit::Field | TodoHit::Add | TodoHit::FieldDue)),
    })
}

/// Where on the lanes of the window `owner` the caret is drawn: in the words of the item written in where it shows, in
/// the calendar's form where it is written in, else in the field (the input method's words put there: see `placed`).
pub fn caret_in(owner: HWND) -> Hit {
    WRITING.with_borrow(|writing| match writing.as_ref().filter(|writing| writing.owner == owner.0 as isize) {
        Some(Writing { edit: Some(edit), .. }) => Hit::Todo(TodoHit::Words(edit.n as u32, edit.key)),
        Some(writing) if writing.on_form() => Hit::Calendar(CalendarHit::Field),
        _ => Hit::Todo(TodoHit::Field),
    })
}

/// Where in the words of the `n`th item, as `item`, a press `into` DIPs across them puts the caret, laid out by `gfx` in
/// `font` as its row draws them: from where they are scrolled to, in the one written in where it shows.
pub fn caret_at(gfx: &super::gfx::Gfx, font: super::canvas::Font, n: usize, item: &Item, into: f32) -> usize {
    let (text, shift) = WRITING.with_borrow(|writing| match writing.as_ref().and_then(|writing| writing.edit.as_ref()).filter(|edit| edit.n == n && edit.item == *item) {
        Some(edit) => (edit.typing.string(), lane::edit_shift()),
        None => (item.text.clone(), 0.0),
    });
    super::typing::at_point(&gfx.layout(&text, font, 10_000.0, super::canvas::Align::Start), (into + shift).max(0.0), font.size / 2.0)
}

/// The field written in in `window` given back its keys (Esc, another window in front, a press away from it, its
/// window going): what was written stays; the front given back to the window that had it where `escaped`. What is
/// written in an item where it shows is kept (see `keep_edit`), Esc leaving it as it was.
pub fn end(window: &super::window::Window, escaped: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};
    let owner = window.hwnd;
    if !writing(owner) {
        return;
    }
    if escaped {
        escape();
    }
    super::keys::give_back(owner);
    stop(owner);
    window.take_keys(false);
    let before = WRITING.with_borrow(|writing| writing.as_ref().map_or(0, |writing| writing.before));
    let before = HWND(before as *mut _);
    if escaped && !before.is_invalid() && unsafe { IsWindow(Some(before)) }.as_bool() {
        let _ = unsafe { SetForegroundWindow(before) };
    }
}

/// Esc pressed where what is written takes the keys: an item written in where it shows left as it was, else the
/// calendar's form written in put away.
fn escape() {
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut() {
            if writing.edit.take().is_none() && writing.on_form() {
                (writing.adding, writing.on_form) = (None, false);
            }
        }
    });
}

/// The window `owner` gives back the keys its field took: what was written stays, what was written in an item where it
/// shows kept (see `keep_edit`).
pub fn stop(owner: HWND) {
    let stopped = WRITING.with_borrow_mut(|writing| {
        let Some(writing) = writing.as_mut().filter(|writing| writing.owner == owner.0 as isize) else { return false };
        writing.taking = false;
        true
    });
    if stopped {
        keep_edit();
    }
}

/// The window `owner` gone: its field written in no more (what was written stays), the picker opened from it put away.
/// The calendar's form written in there put away where nothing is written in it.
pub fn went(owner: HWND) {
    stop(owner);
    if super::pick::up_for(owner) {
        super::pick::close(false);
    }
    put_away_empty_form(owner);
}

/// The calendar's form written in in the window `owner` put away where nothing is written in it (the window gone, or
/// hidden: shown again, it does not open on a form left empty).
pub fn put_away_empty_form(owner: HWND) {
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut().filter(|writing| writing.owner == owner.0 as isize) {
            if writing.adding.as_ref().is_some_and(|adding| adding.typing.text.is_empty()) {
                (writing.adding, writing.on_form) = (None, false);
            }
        }
    });
}

/// Whether the window `owner` takes the keys for its field now.
pub fn writing(owner: HWND) -> bool {
    WRITING.with_borrow(|writing| writing.as_ref().is_some_and(|writing| writing.taking && writing.owner == owner.0 as isize))
}

/// Whether the window `owner` is to stay as it is for the to-dos: its field written in and holding what is not kept yet
/// (words, a time set, or words the input method is putting together), the calendar's form up in it (an event or a
/// to-do being added, written in yet or not, taking the keys or not: put away by Esc, the plus, another day, or added),
/// or the picker opened from it up. A field taking
/// the keys with nothing in it holds nothing: once Enter has added what was written, the panel goes as the pointer
/// leaves it, as it would have before the field was pressed (going, it gives the keys back: see `went`).
pub fn holds(owner: HWND) -> bool {
    super::pick::up_for(owner) || WRITING.with_borrow(|writing| writing.as_ref().is_some_and(|writing| writing.owner == owner.0 as isize && unkept(writing)))
}

/// Whether what is written in holds what would be lost if it went now: the calendar's form up, or the field taking the
/// keys with something in it (an item written in where it shows among that).
fn unkept(writing: &Writing) -> bool {
    writing.adding.is_some() || (writing.taking && (!writing.typing.text.is_empty() || writing.due.is_some() || writing.composing || writing.edit.is_some()))
}

/// The input method begins (`true`) or ends putting words together for the field.
fn composing(now: bool) {
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut() {
            writing.composing = now;
        }
    });
}

/// What the window `owner` shows of what is written on its lanes, each switched on and off its way (see
/// `thumb::Dots::switch_by`): its to-do field and the calendar's form ringed as they are written in (see
/// `view::paint_ground`), the form up (the room for it made, the plus held), the line that puts back an event just taken
/// away.
pub fn switched(owner: HWND) -> [(super::view::Hit, bool, crate::ui::motion::Ways); 4] {
    use super::view::calendar::CalendarHit;
    use super::view::Hit;
    let (field, form, up) = WRITING.with_borrow(|writing| {
        writing.as_ref().filter(|writing| writing.owner == owner.0 as isize).map_or((false, false, false), |writing| {
            let on_form = writing.on_form();
            (writing.taking && writing.edit.is_none() && !on_form, writing.taking && on_form, writing.adding.is_some())
        })
    });
    let hovering = crate::ui::motion::HOVERING;
    [
        (Hit::Todo(super::view::TodoHit::Field), field, hovering),
        (Hit::Calendar(CalendarHit::Field), form, hovering),
        (Hit::Calendar(CalendarHit::Add), up, crate::ui::motion::opening()),
        (Hit::Calendar(CalendarHit::Undo), super::view::calendar::undo_shown(), hovering),
    ]
}

/// The field as the window `owner` shows it at `now`, and when it is next to be drawn for its caret: what is written
/// there, where it was written there (else as empty).
pub fn field(owner: HWND, now: Instant) -> (Field, Option<Instant>) {
    WRITING.with_borrow(|writing| {
        let Some(writing) = writing.as_ref().filter(|writing| writing.owner == owner.0 as isize) else { return (Field::default(), None) };
        let since = now.duration_since(writing.blink_from);
        let blinks = (since.as_millis() / BLINK.as_millis()) as u32;
        let next = writing.taking.then(|| writing.blink_from + BLINK * (blinks + 1));
        let today = Day::today();
        let caret_on = writing.taking && blinks.is_multiple_of(2);
        // (The language asked for only where something is said in it.)
        let lang = crate::update::language;
        let edit = writing.edit.as_ref().map(|edit| lane::Editing { n: edit.n as u32, key: edit.key, text: edit.typing.text.clone(), caret: edit.typing.caret, anchor: edit.typing.anchor, caret_on });
        let on_form = writing.on_form();
        let form = writing.adding.as_ref().map(|adding| Form::of(adding, writing.taking && on_form, caret_on && on_form, today, lang(), now));
        let field = Field {
            writing: writing.taking && edit.is_none() && !on_form,
            text: writing.typing.text.clone(),
            caret: writing.typing.caret,
            anchor: writing.typing.anchor,
            caret_on: caret_on && edit.is_none() && !on_form,
            due: writing.due.map(|due| due.label(today, lang() == super::text::Lang::Zh)),
            edit,
            form,
        };
        (field, next)
    })
}

/// Where the field written in the window `owner` was just drawn on the screen (physical px), at `scale`: the input
/// method's words put at its caret.
pub fn placed(owner: HWND, field: RECT, scale: f32) {
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut().filter(|writing| writing.owner == owner.0 as isize) {
            writing.at = Some((field, scale));
        }
    });
}

/// The time set for the item being written (from the picker).
pub fn set_field_due(due: Option<Due>) {
    WRITING.with_borrow_mut(|writing| {
        let writing = writing.get_or_insert_with(|| Writing::new(0, false));
        writing.due = due;
    });
}

/// The time set for the item being written.
pub fn field_due() -> Option<Due> {
    WRITING.with_borrow(|writing| writing.as_ref().and_then(|writing| writing.due))
}

/// A message for a window whose field takes its keys (see `ui::keys::Answer`): its keys and the characters they make,
/// the input method's words put at its caret. (Esc is not its: the keys are given back.)
fn answer(hwnd: HWND, message: u32, wparam: WPARAM, _lparam: LPARAM) -> Option<Option<LRESULT>> {
    match message {
        WM_KEYDOWN => {
            let key = VIRTUAL_KEY(wparam.0 as u16);
            if key == windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE {
                return None;
            }
            key_down(hwnd, key);
            Some(Some(LRESULT(0)))
        }
        WM_CHAR => {
            typed(wparam.0 as u16);
            Some(Some(LRESULT(0)))
        }
        WM_KEYUP => Some(Some(LRESULT(0))),
        WM_IME_STARTCOMPOSITION => {
            composing(true);
            place_ime(hwnd);
            Some(None)
        }
        WM_IME_ENDCOMPOSITION => {
            composing(false);
            Some(None)
        }
        _ => None,
    }
}

/// A key down in the field (or the item written in where it shows, or the calendar's form): the caret moved (with
/// Shift, the selection), words erased, all chosen, pasted. Enter adds what is written (keeps what is written for the
/// item, or adds what the form is for and puts it away, its window giving the keys back: see `keys::LEFT`).
fn key_down(hwnd: HWND, key: VIRTUAL_KEY) {
    let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(key.0)) } < 0;
    let (ctrl, shift) = (down(VK_CONTROL), down(VK_SHIFT));
    let pasted = (ctrl && key.0 == u16::from(b'V')).then(|| crate::clipboard::text(hwnd).unwrap_or_default());
    let give_back = || unsafe { windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(hwnd), super::keys::LEFT, WPARAM(0), LPARAM(0)) };
    if key == VK_RETURN && WRITING.with_borrow(|writing| writing.as_ref().is_some_and(|writing| writing.edit.is_some())) {
        keep_edit();
        let _ = give_back();
        return;
    }
    if key == VK_RETURN && WRITING.with_borrow(|writing| writing.as_ref().is_some_and(Writing::on_form)) {
        if submit_form() {
            let _ = give_back();
        }
        return;
    }
    WRITING.with_borrow_mut(|writing| {
        let Some(writing) = writing.as_mut() else { return };
        let typing = writing.typing();
        match key {
            VK_LEFT => typing.go(if typing.caret != typing.anchor && !shift { typing.selection().start } else { typing.step(typing.caret, false) }, shift),
            VK_RIGHT => typing.go(if typing.caret != typing.anchor && !shift { typing.selection().end } else { typing.step(typing.caret, true) }, shift),
            VK_HOME => typing.go(0, shift),
            VK_END => typing.go(typing.text.len(), shift),
            VK_BACK => typing.erase(false),
            VK_DELETE => typing.erase(true),
            VK_RETURN => add(writing),
            _ if ctrl && key.0 == u16::from(b'A') => {
                typing.go(0, false);
                typing.go(typing.text.len(), true);
            }
            // (One line of what was pasted: an item is a line.)
            _ if pasted.is_some() => {
                let line: Vec<u16> = pasted.as_deref().unwrap_or_default().lines().next().unwrap_or_default().encode_utf16().collect();
                typing.put(&line);
            }
            _ => return,
        }
        writing.blink_from = Instant::now();
    });
}

/// A character typed in the field (control characters are keys: see `key_down`).
fn typed(unit: u16) {
    if unit < 0x20 || unit == 0x7F {
        return;
    }
    WRITING.with_borrow_mut(|writing| {
        if let Some(writing) = writing.as_mut() {
            writing.typing().put(&[unit]);
            writing.blink_from = Instant::now();
        }
    });
}

/// What is written in the field added as an item, first among those not done (it drops there from the field), its time
/// the one set for it, else the one its words name; the field emptied.
fn add(writing: &mut Writing) {
    let Some(words) = crate::todo::add(&writing.typing.string(), writing.due) else { return };
    dropped(&words);
    (writing.typing, writing.due) = (Typing::most(MOST), None);
}

/// The item just added with `words` dropping into the to-dos' list from where it was written: the first of its words
/// among those not done, as it now is.
fn dropped(words: &str) {
    let list = crate::todo::list();
    let items = list.items();
    if let Some(n) = items.iter().position(|item| !item.done && item.text == words) {
        lane::added(key_of(&items, n));
    }
}

/// What the calendar's form is for added (see `Adding::submit`): its day chosen on the lane, the form put away.
/// Whether it was.
fn submit_form() -> bool {
    let Some(adding) = form() else { return false };
    let Some(day) = adding.submit() else { return false };
    if !adding.event {
        dropped(&crate::todo::words(adding.typing.string().trim(), Day::today()).0);
    }
    if let Some(day) = day {
        super::view::calendar::choose(day);
    }
    close_form();
    true
}

/// The input method's words and choices put at the field's caret in `hwnd`, where it was last drawn, as its words.
fn place_ime(hwnd: HWND) {
    let Some((field, scale)) = WRITING.with_borrow(|writing| writing.as_ref().and_then(|writing| writing.at)) else { return };
    let (x, y, tall, size) = lane::caret();
    let mut corner = POINT { x: field.left, y: field.top };
    let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut corner) };
    let px = |dips: f32| (dips * scale).round() as i32;
    super::typing::place_ime(hwnd, POINT { x: corner.x + px(x), y: corner.y + px(y) }, px(y + tall) - px(y), "Microsoft YaHei UI", px(size));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The field holds the panel only while it holds what is not kept: pressed and empty, or emptied by Enter, it holds
    /// nothing (the panel went only after a press elsewhere); words written, a time set, or words the input method is
    /// putting together, it holds; given back its keys, it holds nothing.
    #[test]
    fn the_field_holds_the_panel_only_while_it_holds_what_is_not_kept() {
        let owner = HWND(0x5151 as *mut _);
        WRITING.with_borrow_mut(|writing| *writing = None);
        let _ = write_in(owner);
        assert!(writing(owner));
        assert!(!holds(owner), "a field pressed with nothing in it");
        WRITING.with_borrow_mut(|writing| writing.as_mut().unwrap().typing.put(&"买猫粮".encode_utf16().collect::<Vec<_>>()));
        assert!(holds(owner), "words written");
        WRITING.with_borrow_mut(|writing| writing.as_mut().unwrap().typing = Typing::most(MOST));
        assert!(!holds(owner), "emptied, as Enter leaves it");
        composing(true);
        assert!(holds(owner), "words the input method is putting together");
        composing(false);
        assert!(!holds(owner));
        WRITING.with_borrow_mut(|writing| writing.as_mut().unwrap().typing.put(&"预约体检".encode_utf16().collect::<Vec<_>>()));
        stop(owner);
        assert!(!holds(owner), "its keys given back");
        assert!(!holds(HWND(0x5252 as *mut _)), "another window's");
        WRITING.with_borrow_mut(|writing| *writing = None);
    }

    /// What an item written in where it shows is kept as: the words written, a time they name its new time (the words
    /// naming it left out), else its time as it was. Words naming a time and nothing else are its words, its time as
    /// it was. Nothing written, or the same as it was, changes nothing (it is not taken out by its words cleared).
    #[test]
    fn an_item_written_in_where_it_shows_keeps_its_words_and_a_time_they_name() {
        let today = Day::of(2026, 11, 21).unwrap();
        let due = |day: Day, time: Option<(u32, u32)>| Some(Due { day, time });
        let was = Item { text: "回复客户的邮件".into(), done: false, due: due(today, Some((18, 0))) };
        let (words, named) = crate::todo::words("回复客户的邮件 明天 15:00", today);
        assert_eq!(edited(&was, "回复客户的邮件 明天 15:00", today), Some(Item { text: words, due: named, ..was.clone() }));
        assert_eq!(named.map(|due| due.time), Some(Some((15, 0))), "the time named");
        assert_eq!(edited(&was, "回复王总的邮件", today), Some(Item { text: "回复王总的邮件".into(), ..was.clone() }), "no time named: its own kept");
        assert_eq!(edited(&was, "  回复王总的邮件  ", today).map(|item| item.text), Some("回复王总的邮件".into()));
        assert_eq!(edited(&was, "明天", today), Some(Item { text: "明天".into(), ..was.clone() }), "a time alone: its words, its time kept");
        assert_eq!(edited(&was, "", today), None, "nothing written");
        assert_eq!(edited(&was, "   ", today), None);
        assert_eq!(edited(&was, "回复客户的邮件", today), None, "as it was");
    }

    /// A press on an item's words puts the caret where it was pressed: before its first character at its left, after
    /// a character pressed past its middle, after them all past their end. In the item written in where it shows, it is
    /// the words written there that are pressed (not those it had).
    #[test]
    fn a_press_on_an_item_s_words_puts_the_caret_where_it_was_pressed() {
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let font = crate::ui::theme::Theme::new(crate::ui::theme::Skin::Glass, true).body;
        let item = Item { text: "交房租".into(), done: false, due: None };
        let wide = |text: &str| gfx.measure(text, font);
        WRITING.with_borrow_mut(|writing| *writing = None);
        assert_eq!(caret_at(&gfx, font, 0, &item, 0.0), 0);
        assert_eq!(caret_at(&gfx, font, 0, &item, wide("交") * 0.3), 0);
        assert_eq!(caret_at(&gfx, font, 0, &item, wide("交") * 0.7), 1);
        assert_eq!(caret_at(&gfx, font, 0, &item, wide("交房") + wide("租") * 0.6), 3);
        assert_eq!(caret_at(&gfx, font, 0, &item, 400.0), 3);
        // Written in where it shows: its words as written.
        let _ = write_in(HWND(0x7373 as *mut _));
        WRITING.with_borrow_mut(|writing| {
            let mut typing = Typing::most(MOST);
            typing.put(&"交房租和水电费".encode_utf16().collect::<Vec<_>>());
            writing.as_mut().unwrap().edit = Some(Edit { n: 0, key: 1, item: item.clone(), typing });
        });
        assert_eq!(caret_at(&gfx, font, 0, &item, 400.0), 7);
        assert_eq!(caret_at(&gfx, font, 1, &Item { text: "别的".into(), ..item.clone() }, 400.0), 2, "another item: its own words");
        WRITING.with_borrow_mut(|writing| *writing = None);
    }

    /// An item written in where it shows takes what is typed in the field's stead (what is written in the field kept
    /// meanwhile), holds the panel, is drawn where it shows (the field not written in), and keeps the keys only for a
    /// press on its own words: one on the field, or anywhere else, gives them back (and keeps it). Given back, it is
    /// written in no more and the field's words are as they were.
    #[test]
    fn an_item_written_in_where_it_shows_takes_the_keys_from_the_field() {
        let owner = HWND(0x7171 as *mut _);
        WRITING.with_borrow_mut(|writing| *writing = None);
        let _ = write_in(owner);
        typed(u16::from(b'a'));
        assert!(keeps(Hit::Todo(TodoHit::Field)) && keeps(Hit::Todo(TodoHit::Add)) && keeps(Hit::Todo(TodoHit::FieldDue)));
        assert_eq!(caret_in(owner), Hit::Todo(TodoHit::Field));
        let item = Item { text: "交房租".into(), done: false, due: None };
        WRITING.with_borrow_mut(|writing| {
            let mut typing = Typing::most(MOST);
            typing.put(&item.text.encode_utf16().collect::<Vec<_>>());
            typing.go(1, false);
            writing.as_mut().unwrap().edit = Some(Edit { n: 2, key: 77, item: item.clone(), typing });
        });
        typed(u16::from(b'x'));
        let (shown, _) = field(owner, Instant::now());
        let edit = shown.edit.clone().expect("drawn where it shows");
        assert_eq!((edit.n, edit.key, String::from_utf16_lossy(&edit.text), edit.caret), (2, 77, "交x房租".to_string(), 2));
        assert_eq!(String::from_utf16_lossy(&shown.text), "a", "the field's words kept");
        assert!(!shown.writing && !shown.caret_on, "the field not written in meanwhile");
        assert!(holds(owner));
        assert_eq!(caret_in(owner), Hit::Todo(TodoHit::Words(2, 77)));
        assert_eq!(caret_in(HWND(0x7272 as *mut _)), Hit::Todo(TodoHit::Field), "another window's");
        assert!(keeps(Hit::Todo(TodoHit::Words(2, 77))));
        for away in [TodoHit::Field, TodoHit::Add, TodoHit::Words(3, 78), TodoHit::Row(2, 77), TodoHit::Tick(2, 77), TodoHit::Due(2, 77)] {
            assert!(!keeps(Hit::Todo(away)), "{away:?}");
        }
        stop(owner);
        WRITING.with_borrow(|writing| assert!(writing.as_ref().unwrap().edit.is_none(), "written in no more"));
        let (shown, _) = field(owner, Instant::now());
        assert_eq!(String::from_utf16_lossy(&shown.text), "a");
        assert!(shown.edit.is_none());
        WRITING.with_borrow_mut(|writing| *writing = None);
    }

    /// The calendar's form takes what is typed while it is written in, the field's words kept meanwhile and the field's
    /// own again as it is pressed (the form's kept then). Its own segments and chips keep the keys, the field's do not.
    /// Its caret is where the input method's words go. It holds the panel while it is up. Esc puts it away (but
    /// only an item written in where it shows, where one is). Its window going puts it away only where it is empty.
    #[test]
    fn a_window_hidden_puts_its_empty_form_away_and_keeps_one_written_in() {
        let owner = HWND(0x8282 as *mut _);
        let day = Day::of(2026, 12, 1).unwrap();
        WRITING.with_borrow_mut(|writing| *writing = None);
        let _ = write_in(owner);
        open_form(day, 0, Some("local".into()));
        aim(Into::Form);
        assert!(holds(owner), "up, nothing written in it yet: an event being added");
        stop(owner);
        assert!(holds(owner), "its keys given back (a press elsewhere on the panel): still being added");
        assert!(!holds(HWND(0x8383 as *mut _)), "another window's");
        put_away_empty_form(HWND(0x8383 as *mut _));
        assert!(form_up(), "another window's going leaves it");
        put_away_empty_form(owner);
        assert!(!form_up(), "nothing written in it: put away");
        let _ = write_in(owner);
        open_form(day, 0, Some("local".into()));
        aim(Into::Form);
        typed(u16::from(b'a'));
        put_away_empty_form(owner);
        assert_eq!(form().unwrap().typing.string(), "a", "words in it: kept");
        WRITING.with_borrow_mut(|writing| *writing = None);
    }

    #[test]
    fn the_calendar_s_form_takes_the_keys_in_the_field_s_stead() {
        let owner = HWND(0x8181 as *mut _);
        let day = Day::of(2026, 12, 1).unwrap();
        WRITING.with_borrow_mut(|writing| *writing = None);
        let _ = write_in(owner);
        typed(u16::from(b'a'));
        open_form(day, 0, Some("local".into()));
        aim(Into::Form);
        assert!(form_up());
        for unit in "组会".encode_utf16() {
            typed(unit);
        }
        assert_eq!(form().unwrap().typing.string(), "组会");
        WRITING.with_borrow(|writing| assert_eq!(writing.as_ref().unwrap().typing.string(), "a", "the field's words kept"));
        for hit in [CalendarHit::Field, CalendarHit::Kind(false), CalendarHit::When, CalendarHit::Calendars, CalendarHit::Repeat] {
            assert!(keeps(Hit::Calendar(hit)), "{hit:?}");
        }
        for hit in [Hit::Todo(TodoHit::Field), Hit::Todo(TodoHit::FieldDue), Hit::Calendar(CalendarHit::Day(0)), Hit::Calendar(CalendarHit::Add)] {
            assert!(!keeps(hit), "{hit:?}");
        }
        assert_eq!(caret_in(owner), Hit::Calendar(CalendarHit::Field));
        assert!(holds(owner), "words in it");
        // The field pressed: its own again, the form's words kept.
        aim(Into::Field);
        typed(u16::from(b'b'));
        WRITING.with_borrow(|writing| assert_eq!(writing.as_ref().unwrap().typing.string(), "ab"));
        assert_eq!(form().unwrap().typing.string(), "组会");
        assert_eq!(caret_in(owner), Hit::Todo(TodoHit::Field));
        assert!(keeps(Hit::Todo(TodoHit::Field)) && !keeps(Hit::Calendar(CalendarHit::Field)));
        // Written in again where it was: the field. The form: its own.
        aim(Into::Again);
        assert_eq!(caret_in(owner), Hit::Todo(TodoHit::Field));
        aim(Into::Form);
        aim(Into::Again);
        assert_eq!(caret_in(owner), Hit::Calendar(CalendarHit::Field));
        // Esc: an item written in where it shows left as it was, the form kept. Again, the form put away.
        WRITING.with_borrow_mut(|writing| {
            let item = Item { text: "交房租".into(), done: false, due: None };
            writing.as_mut().unwrap().edit = Some(Edit { n: 0, key: 1, typing: Typing::most(MOST), item });
        });
        escape();
        assert!(form_up(), "Esc left the item, not the form");
        escape();
        assert!(!form_up());
        assert_eq!(caret_in(owner), Hit::Todo(TodoHit::Field), "the field's again");
        // The window going: an empty form put away, one with words kept.
        open_form(day, 0, None);
        aim(Into::Form);
        went(owner);
        assert!(!form_up(), "empty");
        let _ = write_in(owner);
        open_form(day, 0, None);
        aim(Into::Form);
        typed(u16::from(b'x'));
        went(owner);
        assert!(form_up(), "words in it");
        WRITING.with_borrow_mut(|writing| *writing = None);
    }

    /// Carried to another window, the field keeps its words but not where it was drawn in the window it left (the
    /// input method's words are put at its caret where it is next drawn), nor words the input method was putting
    /// together there (that window hears their end, not this one). Taken up again in the same window after its keys
    /// were given back, no words are being put together either.
    #[test]
    fn the_field_carried_to_another_window_leaves_its_place_and_composition_behind() {
        let (a, b) = (HWND(0x6161 as *mut _), HWND(0x6262 as *mut _));
        WRITING.with_borrow_mut(|writing| *writing = None);
        let _ = write_in(a);
        placed(a, RECT { left: 10, top: 20, right: 300, bottom: 52 }, 1.5);
        WRITING.with_borrow_mut(|writing| writing.as_mut().unwrap().typing.put(&"交房租".encode_utf16().collect::<Vec<_>>()));
        composing(true);
        let _ = write_in(b);
        WRITING.with_borrow(|writing| {
            let writing = writing.as_ref().unwrap();
            assert_eq!(writing.typing.string(), "交房租", "its words carried");
            assert!(writing.at.is_none(), "where it was drawn in the window it left");
            assert!(!writing.composing, "words being put together in the window it left");
        });
        WRITING.with_borrow_mut(|writing| writing.as_mut().unwrap().typing = Typing::most(MOST));
        assert!(!holds(b), "empty in its new window, it holds nothing");
        composing(true);
        stop(b);
        let _ = write_in(b);
        assert!(!holds(b), "taken up again with no words being put together");
        WRITING.with_borrow_mut(|writing| *writing = None);
    }
}
