//! The picker of a time: a to-do's day and time, an event's days and hours. A plate in the look of what it is opened
//! from, by the button or the row it is opened by. At its top what is chosen, said: the day (how far it is from today
//! under it, and its lunar day where the calendar tells those), the time, an event's length. Under that the days near at
//! hand, then the month's days (each with the colours of the events on it), then the time: a to-do's the whole day or
//! one of the times kept (one added from the ruler by "+"), an event's start or end being set, the whole day, its usual
//! lengths. At its foot a ruler of the day's hours: a to-do's time under its needle, an event's hours a band on it,
//! moved whole or by either end, the ruler panned on as far as it is taken (and on a little, flung). An event's days are
//! swept across the month's.
//!
//! What is chosen shows at once where it is for: a to-do's time set (as the hand lets go, while it is dragged), an
//! event's card saying it (set on the event as the picker is put away). Enter or a press away from it puts it away, Esc
//! puts back what it was first. Run by the loop of the thread that opened it, as a menu is (see `menu::Menu`): in
//! front, the mouse its own, left as anything else comes in front.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetCapture, VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, PostMessageW, SetForegroundWindow, MSG, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN};
use windows_numerics::Matrix3x2;

use crate::calendar::events::When;
use crate::calendar::{store, values, zone};
use crate::todo::{clock, Day, Due};
use crate::ui::calendar::Grid;
use crate::ui::canvas::{fitted, Align, Canvas, Color, Fill, Font, Point};
use crate::ui::gfx::{self, Frame};
use crate::ui::icons::Icon;
use crate::ui::menu::{self, Look};
use crate::ui::motion::{leaving, reduced, Easing, Pages, Roster, Transition, ENTER, LARGE, LEAVE, MOVE, QUICK, REDUCED, STANDARD};
use crate::ui::plate::{self, Area, Choice, Drawing, Leaving, Moves, Opened, Switch, TRACK_GAP, TRACK_PAD};
use crate::ui::text::Lang;
use crate::ui::theme::{Skin, Theme};
use crate::ui::todo::PickFor;
use crate::ui::window::{Window, CAPTURE_LOST};

/// Its measures (DIPs), as the agreed design has them: its width, the room round what is on it (its foot's less), the
/// summary, the rows of buttons (and the room round their buttons), the month's head and its weekdays, a day's cell, the
/// ruler, and how many DIPs a minute is on it.
const WIDTH: f32 = 344.0;
const PAD: f32 = 16.0;
const FOOT: f32 = 14.0;
const INNER: f32 = WIDTH - 2.0 * PAD;
const SEG: f32 = plate::LINE;
const ROW_GAP: f32 = 8.0;
const CELL: f32 = 40.0;
const COLUMN: f32 = INNER / 7.0;
const RULER: f32 = 54.0;
const PPM: f32 = 1.5;
/// Where its rows are, down from its top: the summary's two lines, the days near at hand, the month's head, the
/// weekdays, the month's days (the time and the ruler under them as far down as the month's weeks take).
const MAIN_Y: f32 = PAD;
const MAIN_H: f32 = 27.5;
const UNDER_Y: f32 = MAIN_Y + MAIN_H;
const UNDER_H: f32 = 17.0;
const QUICK_Y: f32 = UNDER_Y + UNDER_H + 12.0;
const HEAD_Y: f32 = QUICK_Y + SEG + 12.0;
const HEAD: f32 = 30.0;
const WEEK_Y: f32 = HEAD_Y + HEAD + 2.0;
const WEEK_H: f32 = 21.25;
const GRID_Y: f32 = WEEK_Y + WEEK_H;
const TIME_GAP: f32 = 10.0;
/// How far from the button it is opened by, and from what holds that where it is opened beside it.
const APART: f32 = 8.0;
const BESIDE: f32 = 12.0;
/// How near the ruler's ends a band held pans it, and how fast at most (minutes a millisecond).
const EDGE: f32 = 48.0;
const PAN_MOST: f32 = 0.12;
/// The times an event's usual lengths are (minutes).
const LENGTHS: [u32; 4] = [30, 60, 90, 120];
/// How often the month changes as the wheel turns over the days, at most.
const WHEEL_MONTHS: Duration = Duration::from_millis(280);

/// The curves its parts move along, and for how long (milliseconds), on Glance's three times and curves (see
/// `ui::motion`): the chosen day's disc and a choice's thumb moving to another (a mark chosen), a month sliding in, the
/// grid growing to its weeks, the ruler gliding (a page's move), a figure rolling in as it changes, a minute ticking
/// over, an event's days washed in, a mark coming or going, a time kept growing in, a lit time growing wider, the way
/// back to the chosen month coming.
const fn ms(lasts: Duration) -> u64 {
    lasts.as_millis() as u64
}
const DISC: (Duration, Easing) = (STANDARD, MOVE);
const GROW: (Duration, Easing) = (LARGE, MOVE);
const GLIDE: (u64, Easing) = (ms(LARGE), MOVE);
const ROLL: (u64, Easing) = (ms(STANDARD), MOVE);
const TICK: (u64, Easing) = (ms(QUICK), MOVE);
const RANGE_IN: (u64, Easing) = (ms(STANDARD), ENTER);
const FADE: (Duration, Easing) = (STANDARD, MOVE);
const LIT_WIDER: (Duration, Easing) = (QUICK, MOVE);
/// How far apart the months are as one slides after the other (DIPs from the one's left to the other's).
const PAGE: f32 = INNER + 12.0;
/// How long a to-do's needle stretches as an hour is reached (not with Windows' animation effects off).
const NUDGE: Duration = Duration::from_millis(240);
/// The rows coming in as it opens: each a little after the one above, rising as it shows (as a page opens; faded in
/// where they are with Windows' animation effects off).
const ROW_IN: Duration = Duration::from_millis(25);
const ROW_FADE: (u64, Easing) = (ms(LARGE), ENTER);
const ROW_RISE: (u64, Easing) = ROW_FADE;

/// What it picks the time of.
#[derive(Clone, PartialEq, Debug)]
pub enum For {
    /// A to-do's (see `todo::PickFor`).
    Todo(PickFor),
    /// An event's, on its card (see `calendar::edit`, whose window the picker is opened from): told by a wall clock of
    /// its own (`floating`) or this PC's.
    Event { floating: bool },
    /// What the calendar's form adds (see `calendar::add`): an event's, in this PC's time, or a to-do's.
    Form,
}

/// What a message to it came to.
pub enum Handled {
    /// None of its own.
    Not,
    /// Taken, nothing chosen.
    Taken,
    /// A day or a time chosen: set already, to be shown so where it was set.
    Chosen,
    /// Done with: put away (`asked`: by Enter or Esc, not left).
    Done { asked: bool },
}

/// What is chosen: a to-do's day (none: no day) and time (minutes into it, none: the whole day), or an event's first
/// and last day, the minutes into them it starts and ends at, whether it is whole days.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Value {
    day: Option<Day>,
    time: Option<u32>,
    eday: Day,
    start: u32,
    end: u32,
    all: bool,
}

impl Value {
    fn first(&self) -> Day {
        self.day.unwrap_or_else(Day::today)
    }

    /// How many days after its first its last is.
    fn days(&self) -> i64 {
        self.eday.number() - self.first().number()
    }

    fn multi(&self) -> bool {
        self.days() > 0
    }

    /// Its end, in minutes from its first day's beginning.
    fn end_abs(&self) -> i64 {
        self.days() * 1440 + i64::from(self.end)
    }

    /// The same, ending `abs` minutes from its first day's beginning.
    fn ending(self, abs: i64) -> Value {
        Value { eday: self.first().plus(abs.div_euclid(1440)), end: abs.rem_euclid(1440) as u32, ..self }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Todo,
    Event,
}

/// Which end of an event is being set.
#[derive(Clone, Copy, PartialEq, Debug)]
enum End {
    Start,
    End,
}

/// What a place on it does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    /// A day near at hand (none: no day).
    Quick(Option<Day>),
    Month(i32),
    /// Back to the month of the day chosen.
    Back,
    Day(Day),
    /// The whole day: a to-do's (no time), an event's (whole days, or hours again).
    AllDay,
    /// A time kept, and the mark on it that takes it out (minutes).
    Kept(u32),
    Remove(u32),
    Plus,
    Focus(End),
    Length(u32),
    Ruler,
}

/// What of the ruler is under the pointer: an end of the event's band, the band, the rest.
#[derive(Clone, Copy, PartialEq, Debug)]
enum OnRuler {
    Grip(End),
    Band,
    Bare,
}

/// What the hand holds.
enum Drag {
    /// A day pressed: the event's days swept from it as the pointer goes over others.
    Sweep { from: Day, last: Day, was: Value, swept: bool },
    /// The ruler pressed off the band, from `x0` (DIPs across) as it stood at `raw0`: panned as the pointer goes (a
    /// to-do's time with it), flung as it is let go, the pointer's last places kept for how fast it went.
    Pan { x0: f32, raw0: f32, trail: Vec<(Instant, f32)> },
    /// The event's band held: moved whole (as it began at `start0`, the ruler's minute under the press `at0`), or by
    /// one end.
    Whole { start0: u32, at0: f32 },
    Grip(End),
}

/// The ruler flung: going `speed` minutes a millisecond, slowing, as it went at `at`.
struct Fling {
    speed: f32,
    at: Instant,
    value: f32,
}

/// Words that rolled in as they changed: up from under (as a value changes), a little (as the ruler sets it), from the
/// side (a month after another, `1` from the right).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Roll {
    Up,
    Tick,
    Across(i32),
}

/// A piece of an event's days on a week it crosses: its first and last day, how round its corners are at its left and
/// at its right, since when it washes in (none: there at once), and since when it goes.
#[derive(Clone, Copy, Debug)]
struct Range {
    days: (i64, i64),
    round: (f32, f32),
    came: Option<Instant>,
    gone: Option<Instant>,
}

/// The picker up. (The plate how an event repeats is set on is opened, asked of and put away as it is, one of the two up
/// at a time: what comes to this module for it goes to it, see `repeat`.)
pub struct Picker {
    gfx: Rc<gfx::Gfx>,
    window: Window,
    /// What its window shows, as a menu's (see `menu::Drawn`), taken out while it is drawn on, the room round its plate
    /// for its shadows, what is on its plate as drawn (see `gfx::Layer`) and how often it was drawn.
    surface: Option<menu::Drawn>,
    room: f32,
    words: gfx::Layer,
    drawn: u64,
    theme: Theme,
    look: Look,
    lang: Lang,
    scale: f32,
    rect: RECT,
    work: RECT,
    /// Whether it is above the button it was opened by: its window as tall as it can be, its bottom by the button, its
    /// sheet at the bottom of it, growing and shrinking up (see `lifted`).
    above: bool,
    /// How far down its window its sheet was last drawn (DIPs): above its button, the room over it as the month shown
    /// is shorter than the longest (see `above`).
    lifted: std::cell::Cell<f32>,
    /// How tall its month's grid was last drawn (DIPs), as it grows or shrinks to the month shown: where the ruler and
    /// its foot are drawn and pressed (none, not drawn yet: as the month shown takes).
    grid_tall: std::cell::Cell<Option<f32>>,
    owner: isize,
    of: For,
    mode: Mode,
    /// How its month is laid out (lunar days, the weekday weeks start on), and the times kept for to-dos (minutes, in
    /// order).
    grid: Grid,
    kept: Vec<u32>,
    value: Value,
    /// What it was when opened (put back by Esc).
    first: Value,
    /// A to-do's time changed while the hand is on it, set as it lets go.
    unset: bool,
    /// What an event's card is to be told of (the time chosen, or none: put back), once the picker is let go of: the card,
    /// drawn as it is told, asks whether its picker is up (see `tell`).
    telling: Option<Option<When>>,
    focus: End,
    /// The month shown (year, month).
    month: (i32, u32),
    /// The minute under the ruler's middle, and the minute the ruler stands at with no time chosen.
    raw: f32,
    rest: f32,
    drag: Option<Drag>,
    fling: Option<Fling>,
    /// Where the pointer is (DIPs from the plate's corner).
    pointer: (f32, f32),
    wheeled: Option<Instant>,
    hover: Option<Hit>,
    ruler_hover: Option<OnRuler>,
    pressed: Option<Hit>,
    /// How lit what the pointer is over, or just left, is, and how large what it holds down is drawn; whether any is on
    /// its way still (drawn each frame till they are there: see `tick`).
    lights: crate::ui::motion::Lights<Hit>,
    lighting: bool,
    kept_moving: bool,
    hits: RefCell<Vec<(f32, f32, f32, f32, Hit)>>,
    before: HWND,
    /// How its parts move: each value moving to where it is drawn, the words that rolled in as they changed and how, the
    /// months as they slide, the ruler's middle as it glides, the pieces of an event's days, the times kept as they come
    /// and go, when the needle passed an hour last, since when a band held at the ruler's end pans it, how it opened.
    moves: Moves,
    rolls: RefCell<HashMap<&'static str, (String, Option<Instant>, Roll)>>,
    roll: Cell<Roll>,
    month_dir: i32,
    pages: Option<Pages<(i32, u32)>>,
    glide: RefCell<Transition>,
    ranges: RefCell<Vec<Range>>,
    kept_rows: Roster<u32>,
    still: Cell<bool>,
    jump_disc: Cell<bool>,
    nudged: Option<Instant>,
    panned: crate::ui::motion::Paced,
    opened: Opened,
    /// The colours of the events on each day of a month shown (from its first Monday), as they were when first shown.
    dots: RefCell<HashMap<(i32, u32), Vec<Vec<u32>>>>,
    _showing: crate::ui::life::Showing,
}

thread_local! {
    static PICK: RefCell<Option<Picker>> = const { RefCell::new(None) };
}

/// The picker of a to-do's time opened, `of` it, from the window `owner`, by the button at `anchor` (on the screen),
/// in `look`, its days saying their lunar days where `lunar`: any up before put away first. Whether it is up.
pub fn open_todo(owner: HWND, of: PickFor, anchor: RECT, look: Look, lang: Lang, grid: Grid) -> bool {
    close(false);
    let due = match &of {
        PickFor::Field => crate::ui::todo::field_due(),
        PickFor::Item(_, item) => item.due,
    };
    let Some(picker) = Picker::new(owner, For::Todo(of), Mode::Todo, value_of_due(due), anchor, None, look, lang, grid) else { return false };
    PICK.with_borrow_mut(|pick| *pick = Some(picker));
    true
}

/// The picker of the time of what the calendar's form adds (see `calendar::add`), from the window `owner` (at `whole`
/// on the screen), by its chip at `anchor` (on the screen). Whether it is up.
pub fn open_form(owner: HWND, anchor: RECT, whole: RECT, look: Look, lang: Lang, grid: Grid) -> bool {
    close(false);
    let Some(adding) = crate::ui::todo::change_form(|adding| {
        adding.picking();
        adding.clone()
    }) else {
        return false;
    };
    let (mode, value) = if adding.event { (Mode::Event, value_of(adding.when).0) } else { (Mode::Todo, value_of_due(adding.due)) };
    let Some(picker) = Picker::new(owner, For::Form, mode, value, anchor, Some(whole), look, lang, grid) else { return false };
    PICK.with_borrow_mut(|pick| *pick = Some(picker));
    true
}

/// A to-do's time as the picker has it (its ruler resting at nine where it has no time).
fn value_of_due(due: Option<Due>) -> Value {
    let rest = 9 * 60;
    Value { day: due.map(|due| due.day), time: due.and_then(|due| due.time).map(|(h, m)| h * 60 + m), eday: due.map_or(Day::today(), |due| due.day), start: rest, end: rest + 60, all: false }
}

/// The picker of an event's time opened, `when` it is now, from its card (the window `owner`), by its row at `anchor`
/// beside the card at `card` (both on the screen). Whether it is up.
#[allow(clippy::too_many_arguments)]
pub fn open_event(owner: HWND, when: When, anchor: RECT, card: RECT, look: Look, lang: Lang, grid: Grid) -> bool {
    close(false);
    let (value, floating) = value_of(when);
    let Some(picker) = Picker::new(owner, For::Event { floating }, Mode::Event, value, anchor, Some(card), look, lang, grid) else { return false };
    PICK.with_borrow_mut(|pick| *pick = Some(picker));
    true
}

/// Whether it is up.
pub fn is_up() -> bool {
    PICK.with_borrow(Option::is_some) || super::repeat::is_up()
}

/// It up for an event at `when`, opened from the window `owner`, never shown (a test's).
#[cfg(test)]
pub fn pretend_event(gfx: Rc<gfx::Gfx>, owner: HWND, when: When, look: Look) -> HWND {
    let window = Window::activating().unwrap();
    let hwnd = window.hwnd;
    let surface = menu::Drawn::new(&gfx, hwnd, look).unwrap();
    let (value, floating) = value_of(when);
    let mut picker = Picker::made(gfx, window, surface, For::Event { floating }, Mode::Event, value, look, Lang::Zh, Grid::default());
    picker.owner = owner.0 as isize;
    picker.rect = RECT { left: 0, top: 0, right: 400, bottom: 800 };
    PICK.with_borrow_mut(|pick| *pick = Some(picker));
    hwnd
}

/// Whether it is up, opened from the window `owner`.
pub fn up_for(owner: HWND) -> bool {
    PICK.with_borrow(|pick| pick.as_ref().is_some_and(|picker| picker.owner == owner.0 as isize)) || super::repeat::up_for(owner)
}

/// Whether `hwnd` is its window.
pub fn owns(hwnd: HWND) -> bool {
    PICK.with_borrow(|pick| pick.as_ref().is_some_and(|picker| picker.window.hwnd == hwnd)) || super::repeat::owns(hwnd)
}

/// The window whose calendar's form it is up for, and whether it is how that repeats that is being set (none: it is up
/// for something else, or not).
pub fn form_of() -> Option<(HWND, bool)> {
    if let Some(owner) = super::repeat::form_of() {
        return Some((owner, true));
    }
    PICK.with_borrow(|pick| pick.as_ref().filter(|picker| matches!(picker.of, For::Form)).map(|picker| (HWND(picker.owner as *mut _), false)))
}

/// Whether it was left by something else coming in front.
pub fn left() -> bool {
    PICK.with_borrow(|pick| pick.as_ref().is_some_and(|picker| unsafe { GetForegroundWindow() } != picker.window.hwnd)) || super::repeat::left()
}

/// A message for its window.
pub fn handle(msg: &MSG) -> Handled {
    if super::repeat::owns(msg.hwnd) {
        return super::repeat::handle(msg);
    }
    let handled = PICK.with_borrow_mut(|pick| match pick.as_mut() {
        Some(picker) if picker.window.hwnd == msg.hwnd => picker.handle(msg),
        _ => Handled::Not,
    });
    tell();
    handled
}

/// An event's card told what was chosen on it, the picker not held meanwhile. (Told while it was, the card's drawing asked
/// of it and Glance ended there, whenever an event's time was changed on its card.)
fn tell() {
    if let Some(when) = PICK.with_borrow_mut(|pick| pick.as_mut().and_then(|picker| picker.telling.take())) {
        crate::ui::calendar::edit::picking(when);
    }
}

/// What it was first put back (Esc, as a shortcut has it).
pub fn revert() {
    if super::repeat::is_up() {
        super::repeat::revert();
    }
    PICK.with_borrow_mut(|pick| {
        if let Some(picker) = pick.as_mut() {
            picker.revert();
        }
    });
    tell();
}

/// Moved on to `now`: what moves drawn where it is (the ruler flung, panned by a band held at its end): when it is due
/// next (none where nothing moves), and whether a to-do's time was set meanwhile (what shows it to be drawn again).
pub fn tick(now: Instant) -> (Option<Duration>, bool) {
    // (One put away goes back to what it opened from, whatever is up after it.)
    let going = plate::going_on(now);
    let (due, set) = if super::repeat::is_up() {
        super::repeat::tick(now)
    } else {
        PICK.with_borrow_mut(|pick| {
            let Some(picker) = pick.as_mut() else { return (None, false) };
            let set = picker.step(now);
            let moving = picker.is_moving(now);
            if moving || set {
                picker.redraw();
            }
            (moving.then(crate::ui::motion::until_refresh), set)
        })
    };
    tell();
    (due.or_else(|| going.then(crate::ui::motion::until_refresh)), set)
}

/// Put away, if it is up, what is chosen kept: the front given back to what had it, where it still has it. A to-do's
/// field written in again, where it was put away by Enter or Esc (`asked`, see `RESUME`), an event's card told what
/// was chosen.
pub fn close(asked: bool) {
    super::repeat::close(asked);
    let Some(mut picker) = PICK.with_borrow_mut(Option::take) else { return };
    picker.settle();
    let held = unsafe { GetForegroundWindow() } == picker.window.hwnd;
    crate::ui::window::let_go_of_capture(picker.window.hwnd);
    let (owner, of, before) = (picker.owner, picker.of.clone(), picker.before);
    let chosen = (picker.value != picker.first).then(|| picker.when());
    picker.go();
    let owner = HWND(owner as *mut _);
    let resumes = matches!(of, For::Todo(PickFor::Field) | For::Form);
    if held && !before.is_invalid() && !(asked && resumes) {
        let _ = unsafe { SetForegroundWindow(before) };
        plate::keep_over();
    }
    match of {
        For::Todo(PickFor::Field) | For::Form if asked => {
            let _ = unsafe { PostMessageW(Some(owner), crate::ui::todo::RESUME, WPARAM(0), LPARAM(0)) };
        }
        For::Event { .. } => crate::ui::calendar::edit::picked(chosen.flatten()),
        _ => {}
    }
}

/// An event's time as the picker has it, and whether it is told by a wall clock of its own: its days and the minutes
/// into them as this PC's clock tells them (whole days, from nine to ten where it is made hours).
fn value_of(when: When) -> (Value, bool) {
    let here = zone::windows_zones::this_pc();
    let of_wall = |start: i64, end: i64| {
        let (first, last) = (values::day_of(start), values::day_of(end));
        Value { day: Some(first), time: None, eday: last, start: (values::seconds_of(start) / 60) as u32, end: (values::seconds_of(end) / 60) as u32, all: false }
    };
    match when {
        When::Days { first, end } => (Value { day: Some(first), time: None, eday: end.plus(-1).max(first), start: 9 * 60, end: 10 * 60, all: true }, false),
        When::Timed { start, end } => (of_wall(zone::wall_of(here.as_ref(), start), zone::wall_of(here.as_ref(), end)), false),
        When::Floating { start, end } => (of_wall(start, end), true),
    }
}

/// Where a picker `width` DIPs across opened by the button at `anchor` is placed on the screen whose work area is `work`
/// (pixels, `scale` of them a DIP, with `room` DIPs round it for its shadow), as tall as its month can make it (`most`, DIPs), and whether
/// it is above the button (its window that tall then too: see `Picker::above`). Below the button where it fits, else
/// beside what holds it (`beside`, where it is opened beside that), else above where it fits, else as low as the screen
/// lets it be (over the button).
pub(super) fn placed(width: f32, anchor: RECT, beside: Option<RECT>, work: RECT, scale: f32, room: f32, most: f32) -> (RECT, bool) {
    let px = |dips: f32| (dips * scale).round() as i32;
    let (w, h) = (px(width + 2.0 * room), px(most + 2.0 * room));
    let below = anchor.bottom + px(APART) - px(room);
    let across = (anchor.right - w + px(room)).clamp(work.left - px(room), (work.right - w + px(room)).max(work.left - px(room)));
    let beside = beside.and_then(|by| {
        let right = by.right + px(BESIDE) - px(room);
        let left = by.left - px(BESIDE) - w + px(room);
        if right + w - px(room) <= work.right {
            Some(right)
        } else {
            (left + px(room) >= work.left).then_some(left)
        }
    });
    let ((left, top), above) = if below + h - px(room) <= work.bottom {
        ((across, below), false)
    } else if let Some(left) = beside {
        ((left, (anchor.top - px(90.0) - px(room)).clamp(work.top - px(room), (work.bottom - h + px(room)).max(work.top - px(room)))), false)
    } else if anchor.top - px(APART) - px(most) >= work.top {
        ((across, anchor.top - px(APART) + px(room) - h), true)
    } else {
        ((across, (work.bottom - h + px(room)).max(work.top - px(room))), false)
    };
    (RECT { left, top, right: left + w, bottom: top + h }, above)
}

/// Where the sheet is on the screen of a window at `rect`, with `room` DIPs round it (`scale` px to a DIP).
pub(super) fn sheet_of(rect: RECT, room: f32, scale: f32) -> RECT {
    let room = (room * scale).round() as i32;
    RECT { left: rect.left + room, top: rect.top + room, right: rect.right - room, bottom: rect.bottom - room }
}

impl Picker {
    #[allow(clippy::too_many_arguments)]
    fn new(owner: HWND, of: For, mode: Mode, value: Value, anchor: RECT, beside: Option<RECT>, look: Look, lang: Lang, grid: Grid) -> Option<Picker> {
        let contact = crate::mouse::monitor_at(POINT { x: anchor.left, y: anchor.top })?;
        // (On the device for its screen: see `gfx::on_screen`.)
        let gfx = gfx::for_area(contact.monitor).ok()?;
        let window = Window::activating().ok()?;
        let look = look.over_what_opened_it();
        let surface = match menu::Drawn::new(&gfx, window.hwnd, look) {
            Ok(surface) => surface,
            Err(error) => {
                window.destroy();
                gfx::failed("time picker", &gfx, Some(&error));
                return None;
            }
        };
        let mut picker = Picker::made(gfx, window, surface, of, mode, value, look, lang, grid);
        picker.owner = owner.0 as isize;
        picker.kept = kept_times();
        picker.scale = look.px(contact.scale);
        picker.work = contact.work;
        let (rect, above) = placed(WIDTH, anchor, beside, contact.work, picker.scale, picker.room, picker.height_of(6));
        picker.rect = rect;
        picker.above = above;
        picker.opened = Opened::from(anchor, sheet_of(rect, picker.room, picker.scale), picker.scale);
        if !picker.draw() {
            picker.window.destroy();
            return None;
        }
        picker.window.place(picker.rect);
        picker.window.show();
        crate::widget::own_window_changed(picker.rect);
        // In front, with the keyboard and the mouse, as a menu is.
        picker.before = unsafe { GetForegroundWindow() };
        if !unsafe { SetForegroundWindow(picker.window.hwnd) }.as_bool() {
            crate::journal::note("time picker: not let to the front, not shown");
            picker.window.destroy();
            return None;
        }
        unsafe { SetCapture(picker.window.hwnd) };
        Some(picker)
    }

    /// One made, not yet placed.
    #[allow(clippy::too_many_arguments)]
    fn made(gfx: Rc<gfx::Gfx>, window: Window, surface: menu::Drawn, of: For, mode: Mode, value: Value, look: Look, lang: Lang, grid: Grid) -> Picker {
        let today = Day::today();
        let shown = value.day.unwrap_or(today);
        let theme = Theme::new(look.skin.unwrap_or(Skin::Fluent), look.dark);
        let showing = crate::ui::life::Showing::of(&gfx);
        // The ruler, for a to-do with no time, at the half hour after now (today) or at nine.
        let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let minutes = f32::from(now.wHour) * 60.0 + f32::from(now.wMinute);
        let rest = if value.day.is_none_or(|day| day == today) { ((minutes / 30.0).ceil() * 30.0).min(1435.0) } else { 540.0 };
        let mut picker = Picker {
            gfx,
            window,
            room: surface.room(look),
            surface: Some(surface),
            words: gfx::Layer::default(),
            drawn: 0,
            theme,
            look,
            lang,
            scale: 1.0,
            rect: RECT::default(),
            work: RECT::default(),
            above: false,
            lifted: std::cell::Cell::new(0.0),
            grid_tall: std::cell::Cell::new(None),
            owner: 0,
            of,
            mode,
            grid,
            kept: Vec::new(),
            value,
            first: value,
            unset: false,
            telling: None,
            focus: End::Start,
            month: (shown.year, shown.month),
            raw: 0.0,
            rest,
            drag: None,
            fling: None,
            pointer: (-1.0, -1.0),
            wheeled: None,
            hover: None,
            ruler_hover: None,
            lights: Default::default(),
            lighting: false,
            kept_moving: false,
            pressed: None,
            hits: RefCell::new(Vec::new()),
            before: HWND::default(),
            moves: Moves::default(),
            rolls: RefCell::new(HashMap::new()),
            roll: Cell::new(Roll::Up),
            month_dir: 1,
            pages: None,
            glide: RefCell::new(Transition::settled(0.0)),
            ranges: RefCell::new(Vec::new()),
            kept_rows: Roster::new(),
            still: Cell::new(true),
            jump_disc: Cell::new(true),
            nudged: None,
            panned: Default::default(),
            opened: Opened::long_ago(Instant::now()),
            dots: RefCell::new(HashMap::new()),
            _showing: showing,
        };
        match mode {
            Mode::Todo => picker.ruler_to(false, picker.target()),
            Mode::Event => {
                let (a, b) = picker.band_span();
                picker.in_view(false, Some((a + b) as f32 / 2.0));
            }
        }
        picker
    }

    fn zh(&self) -> bool {
        self.lang == Lang::Zh
    }

    fn pick<'a>(&self, chinese: &'a str, english: &'a str) -> &'a str {
        self.lang.pick(chinese, english)
    }

    fn font(&self) -> Font {
        Font { size: 13.0, weight: 400.0, ..self.theme.body }
    }

    /// How many weeks the month `month` takes, from the first day of the week its first is in.
    fn weeks(&self, (year, month): (i32, u32)) -> u32 {
        Day::weeks_of(year, month, self.grid.week_start)
    }

    /// The first day shown of `month`: the first day of the week its first is in.
    fn first_shown(&self, (year, month): (i32, u32)) -> Day {
        Day { year, month, day: 1 }.week_from(self.grid.week_start)
    }

    /// Where its time's row is, its month `weeks` long, and its ruler, and how tall it is so.
    fn time_y(grid: f32) -> f32 {
        GRID_Y + grid + TIME_GAP
    }

    fn ruler_y(&self, grid: f32) -> f32 {
        Self::time_y(grid) + if self.mode == Mode::Todo { SEG } else { 2.0 * SEG + ROW_GAP }
    }

    fn height_of(&self, weeks: u32) -> f32 {
        self.ruler_y(weeks as f32 * CELL) + RULER + FOOT
    }

    /// How tall the month's grid is drawn (DIPs): as last drawn, growing or shrinking to the month shown.
    fn grid_drawn(&self) -> f32 {
        self.grid_tall.get().unwrap_or(self.weeks(self.month) as f32 * CELL)
    }

    /// Where the ruler is (DIPs), as the month's grid is drawn.
    fn ruler_area(&self) -> Area {
        (PAD, self.ruler_y(self.grid_drawn()), INNER, RULER)
    }

    // What is chosen, and how it changes (as the agreed design's picker has it).

    /// The minute the ruler is to stand at: a to-do's time (else where it rests), the end of an event being set.
    fn target(&self) -> f32 {
        match self.mode {
            Mode::Todo => self.value.time.map_or(self.rest, |time| time as f32),
            Mode::Event if self.focus == End::Start => self.value.start as f32,
            Mode::Event => self.value.end as f32,
        }
    }

    /// The event's band on the ruler's day: the day of the end being set (an end on another day running it to the
    /// ruler's edge).
    fn band_span(&self) -> (u32, u32) {
        let (multi, on_end) = (self.value.multi(), self.focus == End::End);
        (if multi && on_end { 0 } else { self.value.start }, if multi && !on_end { 1440 } else { self.value.end })
    }

    /// The ruler brought to stand with `raw` under its middle, gliding there (`glide`) or at once.
    fn ruler_to(&mut self, glide: bool, raw: f32) {
        self.raw = raw;
        let now = Instant::now();
        let mut shown = self.glide.borrow_mut();
        if glide && !reduced() {
            shown.retarget(raw, Duration::from_millis(GLIDE.0), GLIDE.1, now);
        } else {
            shown.jump(raw);
        }
    }

    /// The event's band brought into view: the ruler moved only as far as that takes (or to `centre`).
    fn in_view(&mut self, glide: bool, centre: Option<f32>) {
        let half = INNER / 2.0 / PPM;
        let pad = 36.0 / PPM;
        let (a, b) = self.band_span();
        let (a, b) = (a as f32, b as f32);
        let c = centre.unwrap_or_else(|| {
            let mut c = self.raw;
            if b - a > 2.0 * (half - pad) {
                c = a + half - pad;
            } else {
                if a < c - half + pad {
                    c = a + half - pad;
                }
                if b > c + half - pad {
                    c = b - half + pad;
                }
            }
            c
        });
        self.ruler_to(glide, c.clamp(0.0, 1440.0));
    }

    fn follow(&mut self, glide: bool) {
        match self.mode {
            Mode::Todo => self.ruler_to(glide, self.target()),
            Mode::Event => self.in_view(glide, None),
        }
    }

    /// `value` chosen: the month of the day being set shown (sliding in), the ruler following (unless the ruler set it,
    /// `by_ruler`), what it is for told. Whether a to-do's time was set.
    fn set(&mut self, value: Value, by_ruler: bool) -> bool {
        self.value = value;
        let acting = if self.mode == Mode::Event && self.focus == End::End { Some(value.eday) } else { value.day };
        if let Some(day) = acting.filter(|day| (day.year, day.month) != self.month) {
            let dir = if (day.year, day.month) > self.month { 1 } else { -1 };
            self.show_month((day.year, day.month), dir);
        }
        self.roll.set(if by_ruler { Roll::Tick } else { Roll::Up });
        if !by_ruler {
            self.follow(true);
        }
        self.told()
    }

    /// What is chosen told where it is for: a to-do's time set (unless the hand is still on it: then as it lets go), an
    /// event's card saying it. Whether a to-do's time was set.
    fn told(&mut self) -> bool {
        match (&self.of, self.mode) {
            (For::Todo(_), _) | (For::Form, Mode::Todo) if self.drag.is_some() || self.fling.is_some() => {
                self.unset = true;
                false
            }
            (For::Todo(_), _) | (For::Form, Mode::Todo) => self.apply(),
            (For::Event { .. }, _) => {
                self.telling = Some(self.when());
                false
            }
            (For::Form, Mode::Event) => self.when().and_then(|when| crate::ui::todo::change_form(|adding| adding.set_when(when))).is_some(),
        }
    }

    /// A to-do's time set as it is chosen: whether it changed.
    fn apply(&mut self) -> bool {
        self.unset = false;
        let due = self.value.day.map(|day| Due { day, time: self.value.time.map(|time| (time / 60, time % 60)) });
        match &mut self.of {
            For::Todo(PickFor::Field) => {
                let changed = crate::ui::todo::field_due() != due;
                crate::ui::todo::set_field_due(due);
                changed
            }
            For::Todo(PickFor::Item(n, item)) => {
                if item.due == due {
                    return false;
                }
                crate::todo::change_item(*n, item, |list, n| list.set_due(n, due));
                item.due = due;
                true
            }
            For::Form => crate::ui::todo::change_form(|adding| {
                let changed = adding.due != due;
                adding.set_due(due);
                changed
            })
            .unwrap_or(false),
            For::Event { .. } => false,
        }
    }

    /// What was chosen first put back.
    fn revert(&mut self) {
        self.drag = None;
        self.fling = None;
        self.value = self.first;
        match self.of {
            For::Todo(_) => {
                self.apply();
            }
            For::Event { .. } => self.telling = Some(None),
            For::Form => {
                self.told();
            }
        }
    }

    /// What the hand left set (a to-do's time dragged, flung).
    fn settle(&mut self) {
        self.drag = None;
        self.fling = None;
        if self.unset {
            self.apply();
        }
    }

    /// The event's time as chosen (none for a to-do).
    fn when(&self) -> Option<When> {
        let floating = match self.of {
            For::Event { floating } => floating,
            For::Form if self.mode == Mode::Event => false,
            _ => return None,
        };
        let v = self.value;
        let first = v.first();
        if v.all {
            return Some(When::Days { first, end: v.eday.plus(1) });
        }
        let (start, end) = (values::wall(first, i64::from(v.start) * 60), values::wall(v.eday, i64::from(v.end) * 60));
        if floating {
            return Some(When::Floating { start, end });
        }
        let here = zone::windows_zones::this_pc();
        Some(When::Timed { start: zone::instant(here.as_ref(), start), end: zone::instant(here.as_ref(), end) })
    }

    fn show_month(&mut self, month: (i32, u32), dir: i32) {
        if month == self.month {
            return;
        }
        self.pages = Some(Pages::after(self.pages.as_ref(), self.month, month, dir > 0, Instant::now(), LARGE, |a, b| a == b));
        self.month = month;
        self.month_dir = dir;
        self.jump_disc.set(true);
    }

    fn shift_month(&mut self, by: i32) {
        let months = self.month.0 * 12 + self.month.1 as i32 - 1 + by;
        self.show_month((months.div_euclid(12), months.rem_euclid(12) as u32 + 1), by.signum());
    }

    /// The month of the day chosen (or this one), where another is shown.
    fn home(&self) -> (i32, u32) {
        let day = self.value.day.unwrap_or_else(Day::today);
        (day.year, day.month)
    }

    /// A day pressed (or come to by the arrow keys, `keep`ing the event's days and hours): a to-do's day, an event's
    /// one day (its end's, where its end is being set, or the whole event moved to it, kept).
    fn pick_day(&mut self, day: Day, keep: bool) -> bool {
        let v = self.value;
        if self.mode == Mode::Todo {
            return self.set(Value { day: Some(day), ..v }, false);
        }
        if self.focus == End::End && day >= v.first() {
            let abs = (day.number() - v.first().number()) * 1440 + i64::from(v.end);
            return self.set(v.ending(abs.max(i64::from(v.start) + 15)), false);
        }
        self.focus = End::Start;
        if keep {
            let by = day.number() - v.first().number();
            return self.set(Value { day: Some(day), eday: v.eday.plus(by), ..v }, false);
        }
        let end = if v.multi() && v.end <= v.start { (v.start + 60).min(1439) } else { v.end };
        self.set(Value { day: Some(day), eday: day, end, ..v }, false)
    }

    /// The event's start moved to `minute` (to five minutes), its length kept.
    fn move_start(&mut self, minute: f32) -> bool {
        let v = self.value;
        let length = v.end_abs() - i64::from(v.start);
        let start = ((minute / 5.0).round() * 5.0).clamp(0.0, 1435.0) as u32;
        let set = self.set(Value { start, all: false, ..v }.ending(i64::from(start) + length), true);
        self.ruler_to(false, self.raw);
        set
    }

    /// An end of the band taken to `minute` on the ruler's day: that end alone changes.
    fn edge_to(&mut self, which: End, minute: f32) -> bool {
        let v = self.value;
        let off = if self.focus == End::End { v.days() * 1440 } else { 0 };
        let m = ((minute + off as f32) / 5.0).round() as i64 * 5;
        let set = match which {
            End::End => self.set(Value { all: false, ..v }.ending(m.max(i64::from(v.start) + 15)), true),
            End::Start => self.set(Value { start: m.min(v.end_abs() - 15).clamp(0, 1435) as u32, all: false, ..v }, true),
        };
        self.ruler_to(false, self.raw);
        set
    }

    /// A to-do's ruler at `raw`: its time the nearest five minutes to it (the needle nudged as an hour is reached),
    /// the ruler at `raw`, or at the time (`exact`), gliding there (`glide`).
    fn set_ruler(&mut self, raw: f32, glide: bool, exact: bool) -> bool {
        let raw = raw.clamp(0.0, 1435.0);
        let minute = ((raw / 5.0).round() * 5.0) as u32;
        let before = self.target();
        self.rest = minute as f32;
        let day = self.value.day.or(Some(Day::today()));
        let set = self.set(Value { time: Some(minute), day, ..self.value }, true);
        if self.target() != before && self.target() as u32 % 60 == 0 {
            self.nudged = Some(Instant::now());
        }
        self.ruler_to(glide, if exact { self.target() } else { raw });
        set
    }

    /// The minute on the ruler under `x` (DIPs across).
    fn minute_at(&self, x: f32) -> f32 {
        let (rx, _, rw, _) = self.ruler_area();
        self.raw + (x - (rx + rw / 2.0)) / PPM
    }

    /// The part of the ruler under (`x`, `y`), where it is on it.
    /// The pointer's shape over `hover` (`ruler`: where on the ruler), or holding what it holds: an end of the event's
    /// band resized across, the band moved, what is pressed pressed (the ruler's bare part, panned, as it is).
    fn shape(&self, hover: Option<Hit>, ruler: Option<OnRuler>) -> windows::core::PCWSTR {
        use windows::Win32::UI::WindowsAndMessaging::{IDC_ARROW, IDC_HAND, IDC_SIZEALL, IDC_SIZEWE};
        match (&self.drag, ruler) {
            (Some(Drag::Grip(_)), _) | (None, Some(OnRuler::Grip(_))) => IDC_SIZEWE,
            (Some(Drag::Whole { .. }), _) | (None, Some(OnRuler::Band)) => IDC_SIZEALL,
            (Some(_), _) => IDC_ARROW,
            (None, _) if hover.is_some_and(|hit| hit != Hit::Ruler) => IDC_HAND,
            (None, _) => IDC_ARROW,
        }
    }

    fn on_ruler(&self, (x, y): (f32, f32)) -> Option<OnRuler> {
        let (rx, ry, rw, rh) = self.ruler_area();
        if !(x >= rx && x < rx + rw && y >= ry && y < ry + rh) {
            return None;
        }
        if self.mode == Mode::Todo || self.value.all {
            return Some(OnRuler::Bare);
        }
        let (a, b) = self.band_span();
        let centre = rx + rw / 2.0;
        let (from, to) = (centre + (a as f32 - self.raw) * PPM, centre + (b as f32 - self.raw) * PPM);
        let (multi, on_end) = (self.value.multi(), self.focus == End::End);
        if !(multi && !on_end) && (x - to).abs() <= 8.0 {
            return Some(OnRuler::Grip(End::End));
        }
        if !(multi && on_end) && (x - from).abs() <= 8.0 {
            return Some(OnRuler::Grip(End::Start));
        }
        if x >= from && x <= to && y >= ry + 5.0 && y <= ry + rh - 5.0 {
            return Some(OnRuler::Band)
        }
        Some(OnRuler::Bare)
    }

    // Messages.

    /// Where the point (`px`, `py`) of its window is on its sheet, as it is drawn as it comes in (DIPs).
    fn on_sheet(&self, px: i32, py: i32) -> (f32, f32) {
        self.opened.appear(Instant::now(), (WIDTH, self.sheet_tall())).back((px as f32 / self.scale - self.room, py as f32 / self.scale - self.room - self.lifted.get()))
    }

    /// How tall its sheet is, as last drawn.
    fn sheet_tall(&self) -> f32 {
        self.ruler_y(self.grid_drawn()) + RULER + FOOT
    }

    fn handle(&mut self, msg: &MSG) -> Handled {
        let (px, py) = ((msg.lParam.0 & 0xFFFF) as i16 as i32, ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as i32);
        let at = self.on_sheet(px, py);
        match msg.message {
            WM_MOUSEMOVE => {
                self.pointer = at;
                let set = self.dragged(at);
                let hover = self.hit_at(at);
                let ruler_hover = self.on_ruler(at);
                self.window.point(self.shape(hover, ruler_hover));
                if hover != self.hover || ruler_hover != self.ruler_hover || self.drag.is_some() {
                    self.hover = hover;
                    self.ruler_hover = ruler_hover;
                    self.redraw();
                }
                if set { Handled::Chosen } else { Handled::Taken }
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN if !self.inside(at) => Handled::Done { asked: false },
            WM_LBUTTONDOWN => {
                self.pointer = at;
                self.fling = None;
                self.pressed = self.hit_at(at);
                match self.pressed {
                    Some(Hit::Day(day)) if self.mode == Mode::Event => self.drag = Some(Drag::Sweep { from: day, last: day, was: self.value, swept: false }),
                    Some(Hit::Ruler) => self.press_ruler(at),
                    _ => {}
                }
                self.redraw();
                Handled::Taken
            }
            WM_LBUTTONUP => {
                self.pointer = at;
                let hit = self.hit_at(at);
                let pressed = self.pressed.take();
                let mut set = match self.drag.take() {
                    Some(drag) => self.let_go(drag, at),
                    None => false,
                };
                if let Some(hit) = pressed.filter(|pressed| hit == Some(*pressed) && *pressed != Hit::Ruler) {
                    set |= self.press(hit);
                }
                if self.drag.is_none() && self.fling.is_none() && self.unset {
                    set |= self.apply();
                }
                self.redraw();
                if set { Handled::Chosen } else { Handled::Taken }
            }
            WM_MOUSEWHEEL => {
                // (On the screen.)
                let at = self.on_sheet(px - self.rect.left, py - self.rect.top);
                let down = ((msg.wParam.0 >> 16) as u16 as i16) < 0;
                let set = self.wheel(at, down);
                self.redraw();
                if set { Handled::Chosen } else { Handled::Taken }
            }
            WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONUP => Handled::Taken,
            WM_KEYDOWN => {
                let key = VIRTUAL_KEY(msg.wParam.0 as u16);
                let by = match key {
                    VK_LEFT => Some(-1),
                    VK_RIGHT => Some(1),
                    VK_UP => Some(-7),
                    VK_DOWN => Some(7),
                    _ => None,
                };
                if let Some(by) = by {
                    let from = if self.mode == Mode::Event && self.focus == End::End { self.value.eday } else { self.value.day.unwrap_or_else(Day::today) };
                    let set = self.pick_day(from.plus(by), true);
                    self.redraw();
                    return if set { Handled::Chosen } else { Handled::Taken };
                }
                match key {
                    VK_PRIOR | VK_NEXT => {
                        self.shift_month(if key == VK_NEXT { 1 } else { -1 });
                        self.redraw();
                        Handled::Taken
                    }
                    VK_RETURN => Handled::Done { asked: true },
                    VK_ESCAPE => {
                        self.revert();
                        Handled::Done { asked: true }
                    }
                    _ => Handled::Taken,
                }
            }
            // Alt, as with a menu, or the mouse taken from it.
            WM_SYSKEYDOWN | CAPTURE_LOST => Handled::Done { asked: false },
            _ => Handled::Not,
        }
    }

    /// The ruler pressed at `at`: an end of the band taken, the band, or the ruler itself.
    fn press_ruler(&mut self, at: (f32, f32)) {
        match self.on_ruler(at) {
            Some(OnRuler::Grip(which)) => self.drag = Some(Drag::Grip(which)),
            Some(OnRuler::Band) => self.drag = Some(Drag::Whole { start0: self.value.start, at0: self.minute_at(at.0) }),
            _ => self.drag = Some(Drag::Pan { x0: at.0, raw0: self.raw, trail: vec![(Instant::now(), at.0)] }),
        }
    }

    /// The pointer gone to `at` with what the hand holds: whether a to-do's time was set.
    fn dragged(&mut self, at: (f32, f32)) -> bool {
        enum Then {
            Sweep(Day, Day, Value),
            Pan(f32),
            Whole(u32, f32),
            Grip(End),
            Nothing,
        }
        let (day, minute) = (self.day_at(at), self.minute_at(at.0));
        let then = match self.drag.as_mut() {
            None => return false,
            Some(Drag::Sweep { from, last, was, swept }) => match day {
                Some(day) if day != *last => {
                    *last = day;
                    *swept = true;
                    Then::Sweep(*from, day, *was)
                }
                _ => Then::Nothing,
            },
            Some(Drag::Pan { x0, raw0, trail }) => {
                trail.push((Instant::now(), at.0));
                if trail.len() > 6 {
                    trail.remove(0);
                }
                Then::Pan(*raw0 - (at.0 - *x0) / PPM)
            }
            Some(Drag::Whole { start0, at0 }) => Then::Whole(*start0, *at0),
            Some(Drag::Grip(which)) => Then::Grip(*which),
        };
        match then {
            Then::Sweep(from, day, was) => {
                self.still.set(true);
                let (d1, d2) = if from < day { (from, day) } else { (day, from) };
                let end = if d1 == d2 && was.end <= was.start { (was.start + 60).min(1439) } else { was.end };
                self.set(Value { day: Some(d1), eday: d2, end, all: was.all, ..self.value }, false)
            }
            Then::Pan(raw) if self.mode == Mode::Todo => self.set_ruler(raw, false, false),
            Then::Pan(raw) => {
                self.ruler_to(false, raw.clamp(0.0, 1440.0));
                false
            }
            Then::Whole(start0, at0) => self.move_start(start0 as f32 + minute - at0),
            Then::Grip(which) => self.edge_to(which, minute),
            Then::Nothing => false,
        }
    }

    /// The hand let go of what it held, at `at`: whether a to-do's time was set.
    fn let_go(&mut self, drag: Drag, at: (f32, f32)) -> bool {
        match drag {
            Drag::Sweep { swept, .. } => {
                if swept {
                    // (The press that began it no day pressed.)
                    self.pressed = None;
                    self.still.set(true);
                    self.jump_disc.set(true);
                }
                false
            }
            Drag::Pan { x0, raw0, trail } => {
                if (at.0 - x0).abs() < 3.0 {
                    let (rx, _, rw, _) = self.ruler_area();
                    let minute = raw0 + (at.0 - (rx + rw / 2.0)) / PPM;
                    return match self.mode {
                        Mode::Todo => self.set_ruler(minute, true, true),
                        Mode::Event => {
                            let set = self.move_start(minute - 30.0);
                            self.in_view(true, None);
                            set
                        }
                    };
                }
                let ((ta, xa), (tb, xb)) = (trail[0], trail[trail.len() - 1]);
                let span = tb.duration_since(ta).as_secs_f32() * 1000.0;
                let speed = if span > 0.0 && tb.elapsed() < Duration::from_millis(80) { -(xb - xa) / span / PPM } else { 0.0 };
                self.fling = Some(Fling { speed, at: Instant::now(), value: self.raw });
                false
            }
            Drag::Whole { .. } => {
                self.in_view(true, None);
                false
            }
            Drag::Grip(which) => {
                self.focus = which;
                self.in_view(true, None);
                false
            }
        }
    }

    /// The wheel turned at `at` (`down`, toward the hand): over the days, the month after or before (no faster than
    /// one each `WHEEL_MONTHS`), over the ruler, the time a quarter on or back (an event's start taking it along, its
    /// end alone changing). Whether a to-do's time was set.
    fn wheel(&mut self, at: (f32, f32), down: bool) -> bool {
        let step = if down { 15.0 } else { -15.0 };
        if self.on_ruler(at).is_some() {
            if self.mode == Mode::Todo {
                return self.set_ruler((self.target() / 15.0).round() * 15.0 + step, true, true);
            }
            let set = if self.focus == End::Start {
                self.move_start((self.value.start as f32 / 15.0).round() * 15.0 + step)
            } else {
                let v = self.value;
                self.set(v.ending((v.end_abs() + step as i64).max(i64::from(v.start) + 15)), true)
            };
            self.in_view(true, None);
            return set;
        }
        let grid = self.weeks(self.month) as f32 * CELL;
        if at.1 >= HEAD_Y && at.1 < GRID_Y + grid && self.wheeled.is_none_or(|was| was.elapsed() >= WHEEL_MONTHS) {
            self.wheeled = Some(Instant::now());
            self.shift_month(if down { 1 } else { -1 });
        }
        false
    }

    /// A press on `hit`, let go on it: whether a to-do's time was set.
    fn press(&mut self, hit: Hit) -> bool {
        let v = self.value;
        let today = Day::today();
        match hit {
            Hit::Quick(day) => match (self.mode, day) {
                (Mode::Event, Some(day)) => {
                    self.focus = End::Start;
                    self.pick_day(day, false)
                }
                (_, Some(day)) => self.set(Value { day: Some(day), ..v }, false),
                (_, None) => self.set(Value { day: None, time: None, ..v }, false),
            },
            Hit::Month(by) => {
                self.shift_month(by);
                false
            }
            Hit::Back => {
                let home = self.home();
                let dir = if home > self.month { 1 } else { -1 };
                self.show_month(home, dir);
                false
            }
            Hit::Day(day) => self.pick_day(day, false),
            Hit::AllDay if self.mode == Mode::Todo => self.set(Value { time: None, day: Some(v.day.unwrap_or(today)), ..v }, false),
            Hit::AllDay => self.set(Value { all: !v.all, ..v }, false),
            Hit::Kept(time) => self.set(Value { time: Some(time), day: Some(v.day.unwrap_or(today)), ..v }, false),
            Hit::Remove(time) => {
                let written = written_time(time);
                crate::app().change(|settings| settings.todo_times.retain(|kept| *kept != written));
                self.kept = kept_times();
                false
            }
            Hit::Plus => {
                let time = ((self.target() / 5.0).round() * 5.0) as u32;
                let written = written_time(time);
                crate::app().change(|settings| {
                    if !settings.todo_times.contains(&written) {
                        settings.todo_times.push(written);
                        settings.todo_times.sort_by_key(|kept| clock(kept));
                    }
                });
                self.kept = kept_times();
                self.set(Value { time: Some(time), day: Some(v.day.unwrap_or(today)), ..v }, false)
            }
            Hit::Focus(which) => {
                self.focus = which;
                self.value.all = false;
                self.jump_disc.set(false);
                self.in_view(true, None);
                self.told()
            }
            Hit::Length(minutes) => self.set(Value { all: false, ..v }.ending(i64::from(v.start) + i64::from(minutes)), false),
            Hit::Ruler => false,
        }
    }

    /// Moved on to `now`: the ruler flung going on, a band held at the ruler's end panning it. Whether a to-do's time
    /// was set as the fling came to rest.
    fn step(&mut self, now: Instant) -> bool {
        if let Some(fling) = self.fling.as_mut() {
            let dt = (now.saturating_duration_since(fling.at).as_secs_f32() * 1000.0).min(32.0);
            fling.at = now;
            fling.value += fling.speed * dt;
            fling.speed *= 0.9935f32.powf(dt);
            let most = if self.mode == Mode::Todo { 1435.0 } else { 1440.0 };
            if fling.value < 0.0 || fling.value > most {
                fling.speed = 0.0;
            }
            let (value, resting) = (fling.value.clamp(0.0, most), fling.speed.abs() <= 0.004);
            if resting {
                self.fling = None;
            }
            return match self.mode {
                Mode::Todo if resting => {
                    let set = self.set_ruler(value, true, true);
                    set | self.apply()
                }
                Mode::Todo => {
                    self.set_ruler(value, false, false);
                    false
                }
                Mode::Event => {
                    self.ruler_to(false, value);
                    false
                }
            };
        }
        if matches!(self.drag, Some(Drag::Whole { .. } | Drag::Grip(_))) {
            let (rx, _, rw, _) = self.ruler_area();
            let x = self.pointer.0;
            let depth = if x < rx + EDGE { x - (rx + EDGE) } else if x > rx + rw - EDGE { x - (rx + rw - EDGE) } else { 0.0 };
            if depth == 0.0 {
                self.panned = Default::default();
            } else {
                let dt = (self.panned.step(now) * 1000.0).min(32.0);
                self.panned.moved(true);
                let raw = (self.raw + depth.signum() * (depth.abs() / EDGE).min(1.5) * PAN_MOST * dt).clamp(0.0, 1440.0);
                if raw != self.raw {
                    self.ruler_to(false, raw);
                    self.dragged(self.pointer);
                }
            }
        } else {
            self.panned = Default::default();
        }
        false
    }

    /// Whether anything on it is moving at `now`.
    /// How lit `hit` is (0 to 1): its hover's ground coming up as the pointer is on it, going as it leaves.
    fn lit(&self, hit: Hit) -> f32 {
        self.lights.lit(&hit, self.hover == Some(hit))
    }

    fn is_moving(&self, now: Instant) -> bool {
        let edge = matches!(self.drag, Some(Drag::Whole { .. } | Drag::Grip(_))) && {
            let (rx, _, rw, _) = self.ruler_area();
            self.pointer.0 < rx + EDGE || self.pointer.0 > rx + rw - EDGE
        };
        let rolling = self.rolls.borrow().values().any(|(_, from, _)| from.is_some_and(|from| now.saturating_duration_since(from) < Duration::from_millis(ROLL.0)));
        let ranges = self.ranges.borrow().iter().any(|range| range.gone.is_some() || range.came.is_some_and(|came| now.saturating_duration_since(came) < Duration::from_millis(RANGE_IN.0)));
        self.fling.is_some()
            || self.lighting
            || edge
            || rolling
            || ranges
            || !self.glide.borrow().done(now)
            || self.moves.moving(now)
            || self.kept_moving
            || self.pages.as_ref().is_some_and(|pages| !pages.settled(now))
            || self.nudged.is_some_and(|from| now.saturating_duration_since(from) < NUDGE)
            || now.saturating_duration_since(self.opened.since) < ROW_IN * 5 + Duration::from_millis(ROW_RISE.0)
    }

    // Where it is.

    fn redraw(&mut self) {
        let _ = self.draw();
    }

    fn inside(&self, (x, y): (f32, f32)) -> bool {
        (0.0..=WIDTH).contains(&x) && (0.0..=self.sheet_tall()).contains(&y)
    }

    fn hit_at(&self, (x, y): (f32, f32)) -> Option<Hit> {
        self.hits.borrow().iter().rev().find(|(hx, hy, w, h, _)| x >= *hx && x < hx + w && y >= *hy && y < hy + h).map(|hit| hit.4)
    }

    /// The day of the month shown under `at`, where it is drawn.
    fn day_at(&self, at: (f32, f32)) -> Option<Day> {
        match self.hit_at(at) {
            Some(Hit::Day(day)) => Some(day),
            _ => None,
        }
    }

    fn draw(&mut self) -> bool {
        let now = Instant::now();
        // (A day pressed and swept from is let go of: the days swept are washed.)
        let swept = matches!(self.drag, Some(Drag::Sweep { swept: true, .. }));
        let held = self.pressed.filter(|&pressed| self.hover == Some(pressed) && !swept);
        self.lighting = self.lights.light(now, self.hover.as_ref(), held.as_ref());
        self.kept_moving = self.kept_rows.list(now, self.kept.iter().map(|time| (*time, false)));
        let weeks = self.weeks(self.month);
        let grid = self.moves.to("grid", weeks as f32 * CELL, GROW, now, reduced());
        self.grid_tall.set(Some(grid));
        let tall = self.ruler_y(grid) + RULER + FOOT;
        // (Above its button, its sheet at the bottom of its window: its top moving up as it grows, down as it shrinks,
        // its window where it is, both in one frame of the compositor's.)
        let lifted = if self.above { self.height_of(6) - tall } else { 0.0 };
        self.lifted.set(lifted);
        let mut appear = self.opened.appear(now, (WIDTH, tall));
        appear.by.1 += lifted;
        let size = ((self.rect.right - self.rect.left).max(1) as u32, (self.rect.bottom - self.rect.top).max(1) as u32);
        let Some(mut surface) = self.surface.take() else { return false };
        let mut words = std::mem::take(&mut self.words);
        self.drawn += 1;
        let mut hits = Vec::new();
        let drawn = surface.draw(&self.gfx.clone(), size, self.scale, self.look, self.room, (WIDTH, tall), menu::sheet_radius(self.look, true, tall), &mut words, self.drawn, appear, |_, _| {}, |frame, frosted| self.paint(frame, frosted, grid, now, &mut hits));
        (self.surface, self.words) = (Some(surface), words);
        *self.hits.borrow_mut() = hits;
        if let Err(error) = &drawn {
            gfx::failed("time picker", &self.gfx, Some(error));
        }
        drawn.is_ok()
    }

    /// Put away: going back to what it opened from, as it was last drawn.
    fn go(self) {
        let area = (WIDTH, self.sheet_tall());
        let Some(surface) = self.surface else {
            self.window.destroy();
            crate::widget::own_window_changed(self.rect);
            return;
        };
        Leaving {
            gfx: self.gfx,
            window: self.window,
            surface,
            room: self.room,
            words: self.words,
            drawn: self.drawn,
            look: self.look,
            scale: self.scale,
            rect: self.rect,
            area,
            lifted: self.lifted.get(),
            opened: self.opened,
            _showing: self._showing,
        }
        .go();
    }

    // How it is drawn.

    /// The ink its accent is written in, the colour a range of days and an event's band are washed in, and their edge.
    fn accent(&self) -> Color {
        crate::ui::view::calendar::accent(&self.theme)
    }

    fn wash(&self) -> (Color, Color) {
        let accent = self.accent();
        if self.theme.dark {
            (accent.alpha(0.22), accent.alpha(0.55))
        } else {
            (accent.alpha(0.14), accent.alpha(0.42))
        }
    }

    /// Row `row` of it (from its top, the summary 0, the ruler 5) drawn by `paint` as it comes in as it opens.
    fn coming(&self, frame: &Frame, row: u32, now: Instant, paint: impl FnOnce(&Frame)) {
        let since = now.saturating_duration_since(self.opened.since).saturating_sub(ROW_IN * row).as_secs_f32() * 1000.0;
        let still = reduced();
        let seen = ROW_FADE.1.at(since / if still { ms(REDUCED) } else { ROW_FADE.0 } as f32);
        let rise = if still { 0.0 } else { 8.0 * (1.0 - ROW_RISE.1.at(since / ROW_RISE.0 as f32)) };
        let _seen = frame.seen_through(seen.clamp(0.0, 1.0));
        frame.within(Matrix3x2::translation(0.0, rise), paint);
    }

    fn paint(&self, frame: &Frame, frosted: bool, grid: f32, now: Instant, hits: &mut Vec<(f32, f32, f32, f32, Hit)>) {
        let colours = menu::Colours::new(self.look, frosted);
        self.coming(frame, 0, now, |frame| self.paint_summary(frame, now));
        self.coming(frame, 1, now, |frame| self.paint_quick(frame, colours.highlight, now, hits));
        self.coming(frame, 2, now, |frame| self.paint_head(frame, colours.highlight, now, hits));
        self.coming(frame, 3, now, |frame| self.paint_month(frame, colours.highlight, grid, now, hits));
        self.coming(frame, 4, now, |frame| self.paint_time(frame, colours.highlight, grid, now, hits));
        self.coming(frame, 5, now, |frame| self.paint_ruler(frame, grid, now, hits));
    }

    /// `text` written in the box `(x, y, width, tall)` (at its end: `align`), rolled in `how` as it changed since it was
    /// drawn last (as it is, drawn first).
    #[allow(clippy::too_many_arguments)]
    fn rolled(&self, frame: &Frame, key: &'static str, text: &str, font: Font, ink: Color, (x, y, width, tall): Area, align: Align, how: Roll, now: Instant) {
        let (from, how) = {
            let mut rolls = self.rolls.borrow_mut();
            let rolled = rolls.entry(key).or_insert_with(|| (text.to_string(), None, how));
            if rolled.0 != text {
                *rolled = (text.to_string(), Some(now), how);
            }
            (rolled.1, rolled.2)
        };
        let since = from.map_or(f32::MAX, |from| now.saturating_duration_since(from).as_secs_f32() * 1000.0);
        // (Faded in where it is, with Windows' animation effects off.)
        let moves = if reduced() { 0.0 } else { 1.0 };
        let (seen, dx, dy) = match how {
            Roll::Up => {
                let t = ROLL.1.at(since / ROLL.0 as f32);
                (t, 0.0, moves * 0.45 * tall * (1.0 - t))
            }
            Roll::Tick => {
                let t = TICK.1.at(since / TICK.0 as f32);
                (0.4 + 0.6 * t, 0.0, moves * 0.2 * tall * (1.0 - t))
            }
            Roll::Across(dir) => {
                let t = ROLL.1.at(since / ROLL.0 as f32);
                (t, moves * dir as f32 * 0.3 * frame.measure(text, font) * (1.0 - t), 0.0)
            }
        };
        let _seen = frame.seen_through(seen.clamp(0.0, 1.0));
        let shown = fitted(frame, text, font, width);
        frame.within(Matrix3x2::translation(dx, dy), |frame| frame.text(&shown, font, ink, x, frame.line_in(font, y, tall), width + 1.0, align));
    }

    /// What is chosen, said: the day (how far it is, its lunar day), the time, an event's length.
    fn paint_summary(&self, frame: &Frame, now: Instant) {
        let theme = &self.theme;
        let v = self.value;
        let zh = self.zh();
        // (Bold: at a weight between, Chinese is drawn in its regular face.)
        let main_font = Font { size: 22.0, weight: 700.0, ..theme.body };
        let side_font = Font { size: 18.0, weight: 700.0, ..theme.body };
        let small = Font { size: 12.0, weight: 400.0, ..theme.body };
        let main = match v.day {
            None => self.pick("不设日期", "No date").to_string(),
            Some(day) if self.mode == Mode::Event && v.multi() => days_said(day, v.eday, zh),
            Some(day) => day_said(day, zh),
        };
        let under = v.day.map_or(String::new(), |day| {
            let far = far_said(day, zh);
            match crate::lunar::Lunar::of(day).filter(|_| self.grid.lunar) {
                Some(lunar) => format!("{far} · {}", lunar.told(self.lang)),
                None => far,
            }
        });
        let side = match self.mode {
            Mode::Todo => match (v.day, v.time) {
                (None, _) => String::new(),
                (Some(_), Some(time)) => written_time(time),
                (Some(_), None) => self.pick("全天", "All day").to_string(),
            },
            Mode::Event if v.all => self.pick("全天", "All day").to_string(),
            Mode::Event => format!("{} – {}", written_time(v.start), written_time(v.end)),
        };
        let length = match self.mode {
            Mode::Todo => String::new(),
            Mode::Event if v.all && v.multi() => length_said(v.days() * 1440 + 1440, zh, true),
            Mode::Event if v.all => String::new(),
            Mode::Event => length_said(v.end_abs() - i64::from(v.start), zh, false),
        };
        let side_w = frame.measure(&side, side_font).min(INNER * 0.55);
        let main_w = INNER - 8.0 - side_w - 10.0;
        // (Smaller where it is wider than its room, as a stay of days with its hours is.)
        let wide = frame.measure(&main, main_font);
        let main_font = if wide > main_w { Font { size: (main_font.size * main_w / wide).max(13.0), ..main_font } } else { main_font };
        self.rolled(frame, "main", &main, main_font, theme.text, (PAD + 4.0, MAIN_Y, main_w, MAIN_H), Align::Start, Roll::Up, now);
        self.rolled(frame, "under", &under, small, theme.text3, (PAD + 4.0, UNDER_Y, main_w, UNDER_H), Align::Start, Roll::Up, now);
        let side_y = UNDER_Y - 22.5;
        self.rolled(frame, "side", &side, side_font, self.accent(), (PAD + INNER - 4.0 - side_w, side_y, side_w, 22.5), Align::End, self.roll.get(), now);
        self.rolled(frame, "length", &length, small, theme.text3, (PAD + 4.0, UNDER_Y, INNER - 8.0, UNDER_H), Align::End, self.roll.get(), now);
    }

    /// A switch on its track `area` (see `plate::switch`), its choices where `spans` has them (none: each as wide as the
    /// others).
    #[allow(clippy::too_many_arguments)]
    fn segmented(&self, frame: &Frame, key: &str, area: Area, choices: &[Choice<Hit>], spans: Option<&[Area]>, chosen: Option<usize>, highlight: Color, now: Instant, hits: &mut Vec<(f32, f32, f32, f32, Hit)>) {
        let even;
        let spans = match spans {
            Some(spans) => spans,
            None => {
                even = plate::side_by_side(area, &vec![0.0; choices.len()]);
                &even
            }
        };
        let by = Drawing { theme: &self.theme, font: self.font(), highlight, moves: &self.moves, lights: &self.lights, hover: self.hover, now };
        plate::switch(frame, &by, &Switch { key, track: area, choices, spans, chosen, inset: None }, hits);
    }

    /// The days near at hand: today, tomorrow, next Monday (a to-do's, no day).
    fn paint_quick(&self, frame: &Frame, highlight: Color, now: Instant, hits: &mut Vec<(f32, f32, f32, f32, Hit)>) {
        let today = Day::today();
        let next_monday = today.plus(7 - i64::from(today.weekday()));
        let mut items = vec![
            Choice::new(Hit::Quick(Some(today)), self.pick("今天", "Today")),
            Choice::new(Hit::Quick(Some(today.plus(1))), self.pick("明天", "Tomorrow")),
            Choice::new(Hit::Quick(Some(next_monday)), self.pick("下周一", "Next Mon")),
        ];
        if self.mode == Mode::Todo {
            items.push(Choice::new(Hit::Quick(None), self.pick("不设日期", "No date")));
        }
        let chosen = items.iter().position(|item| item.hit == Hit::Quick(self.value.day));
        self.segmented(frame, "quick", (PAD, QUICK_Y, INNER, SEG), &items, None, chosen, highlight, now, hits);
    }

    /// The month's head: its name, the button back to the month of the day chosen (where another is shown), the months
    /// before and after.
    fn paint_head(&self, frame: &Frame, highlight: Color, now: Instant, hits: &mut Vec<(f32, f32, f32, f32, Hit)>) {
        let theme = &self.theme;
        let zh = self.zh();
        let bold = Font { size: 14.5, weight: 600.0, ..theme.body };
        let (year, month) = self.month;
        let title = if zh { format!("{year}年{month}月") } else { format!("{} {year}", MONTHS[month as usize - 1]) };
        self.rolled(frame, "month", &title, bold, theme.text, (PAD + 4.0, HEAD_Y, 200.0, HEAD), Align::Start, Roll::Across(self.month_dir), now);
        let mut x = PAD + INNER - 2.0 * HEAD - 2.0;
        for (by, icon) in [(-1, Icon::ChevronLeft), (1, Icon::ChevronRight)] {
            let hit = Hit::Month(by);
            if self.lit(hit) > 0.0 {
                frame.fill_rounded(highlight.alpha(self.lit(hit)), x, HEAD_Y, HEAD, HEAD, theme.plate_round(HEAD));
            }
            let shrink = self.lights.pressed(&hit);
            frame.within(scaled_about(shrink, x + HEAD / 2.0, HEAD_Y + HEAD / 2.0), |frame| frame.icon(icon, Point { x: x + HEAD / 2.0, y: HEAD_Y + HEAD / 2.0 }, 16.0, theme.text));
            hits.push((x, HEAD_Y, HEAD, HEAD, hit));
            x += HEAD + 2.0;
        }
        // Back to the month of the day chosen (this month, with none), growing in as another is shown.
        let home = self.home();
        let away = self.month != home;
        let seen = self.moves.each_way("back", if away { 1.0 } else { 0.0 }, (crate::ui::motion::ROW_IN, crate::ui::motion::ROW_OUT), now, false);
        if seen > 0.01 {
            let font = Font { size: 12.5, weight: 400.0, ..theme.body };
            let said = match (self.value.day, zh) {
                (Some(_), true) => format!("回到{}月", home.1),
                (Some(_), false) => format!("Back to {}", &MONTHS[home.1 as usize - 1][..3]),
                (None, true) => "回到本月".to_string(),
                (None, false) => "This month".to_string(),
            };
            let (bw, bh) = (frame.measure(&said, font) + 20.0, 26.0);
            let (bx, by) = (PAD + INNER - 2.0 * HEAD - 2.0 - 6.0 - bw, HEAD_Y + (HEAD - bh) / 2.0);
            let _seen = frame.seen_through(seen.clamp(0.0, 1.0));
            frame.within(scaled_about(if reduced() { 1.0 } else { 0.9 + 0.1 * seen }, bx + bw / 2.0, by + bh / 2.0), |frame| {
                frame.fill_rounded(theme.track.mix(highlight, self.lit(Hit::Back)), bx, by, bw, bh, theme.plate_round(bh));
                frame.text(&said, font, self.accent(), bx + 10.0, frame.line_in(font, by, bh), bw, Align::Start);
            });
            if away {
                hits.push((bx, by, bw, bh, Hit::Back));
            }
        }
        // The weekdays.
        let small = Font { size: 11.5, weight: 400.0, ..theme.body };
        let names = crate::ui::calendar::weekdays_from(if zh { ["一", "二", "三", "四", "五", "六", "日"] } else { ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] }, self.grid.week_start);
        for (n, name) in names.iter().enumerate() {
            let wide = frame.measure(name, small);
            frame.text(name, small, theme.text3, PAD + COLUMN * n as f32 + (COLUMN - wide) / 2.0, frame.line_in(small, WEEK_Y, WEEK_H), wide + 1.0, Align::Start);
        }
    }

    /// The colours of the events on each day `month` shows.
    fn dots_of(&self, month: (i32, u32)) -> Vec<Vec<u32>> {
        if let Some(dots) = self.dots.borrow().get(&month) {
            return dots.clone();
        }
        let start = self.first_shown(month);
        let days = self.weeks(month) as i64 * 7;
        let here = zone::windows_zones::this_pc();
        let projected = store::project(&store::snapshot(), start, start.plus(days), here.as_ref());
        let dots: Vec<Vec<u32>> = projected
            .days
            .iter()
            .map(|day| {
                let mut colours: Vec<u32> = Vec::new();
                for shown in day {
                    if !colours.contains(&shown.colour) && colours.len() < 3 {
                        colours.push(shown.colour);
                    }
                }
                colours
            })
            .collect();
        self.dots.borrow_mut().insert(month, dots.clone());
        dots
    }

    /// The month's days (`grid` tall as it grows to its weeks), the one before sliding out as it slides in.
    fn paint_month(&self, frame: &Frame, highlight: Color, grid: f32, now: Instant, hits: &mut Vec<(f32, f32, f32, f32, Hit)>) {
        frame.clip(PAD - 4.0, GRID_Y, INNER + 8.0, grid);
        match self.pages.as_ref().filter(|pages| !pages.settled(now)).map(|pages| pages.shown(now)) {
            // (Pressed where they are drawn as they slide, within the grid.)
            Some(shown) => {
                for page in shown {
                    let front = page.key == self.month;
                    let _seen = frame.seen_through(page.opacity);
                    let mut drawn = Vec::new();
                    frame.within(Matrix3x2::translation(page.off * PAGE, 0.0), |frame| self.paint_page(frame, page.key, highlight, now, front, &mut drawn));
                    hits.extend(drawn.into_iter().map(|(x, y, w, h, hit)| (x + page.off * PAGE, y, w, h, hit)).filter(|hit| hit.0 >= PAD - 1.0 && hit.0 + hit.2 <= PAD + INNER + 1.0));
                }
            }
            None => self.paint_page(frame, self.month, highlight, now, true, hits),
        }
        frame.unclip();
    }

    /// The days of `month`: the one chosen on a disc (that slides from the one chosen before, where this is the month
    /// in front, `current`), an event's days on a wash, a piece of it on each week it crosses.
    fn paint_page(&self, frame: &Frame, month: (i32, u32), highlight: Color, now: Instant, current: bool, hits: &mut Vec<(f32, f32, f32, f32, Hit)>) {
        let theme = &self.theme;
        let v = self.value;
        let today = Day::today();
        let start = self.first_shown(month);
        let count = self.weeks(month) as usize * 7;
        let dots = self.dots_of(month);
        let multi = self.mode == Mode::Event && v.multi();
        let first = v.first();
        let cell_at = |n: usize| (PAD + COLUMN * (n % 7) as f32, GRID_Y + CELL * (n / 7) as f32);
        // An event's days: a piece for each week they cross, the ends that go on to another week less round.
        let round = day_round(theme);
        let place = |days: (i64, i64)| {
            let (x0, y0) = cell_at((days.0 - start.number()) as usize);
            let (x1, _) = cell_at((days.1 - start.number()) as usize);
            (x0 + 3.0, y0 + (CELL - 36.0) / 2.0, x1 + COLUMN - x0 - 6.0, 36.0)
        };
        let mut pieces = Vec::new();
        for week in 0..if multi { count / 7 } else { 0 } {
            let (a, b) = (start.plus(week as i64 * 7), start.plus(week as i64 * 7 + 6));
            let (from, to) = (first.max(a), v.eday.min(b));
            if from <= to {
                let less = round.min(5.0);
                pieces.push(Range { days: (from.number(), to.number()), round: (if from != first { less } else { round }, if to != v.eday { less } else { round }), came: None, gone: None });
            }
        }
        if current {
            // (Only a piece new or changed washes in, and one no longer there goes, one the hand is still drawing
            // following it.)
            let still = self.still.replace(!multi && self.still.get());
            let mut ranges = self.ranges.borrow_mut();
            for range in ranges.iter_mut() {
                match pieces.iter().find(|piece| piece.days == range.days) {
                    Some(piece) => *range = Range { came: if range.gone.is_some() { Some(now) } else { range.came }, ..*piece },
                    None => range.gone = range.gone.or(Some(now)),
                }
            }
            for piece in &pieces {
                if !ranges.iter().any(|range| range.days == piece.days) {
                    ranges.push(Range { came: (!still).then_some(now), ..*piece });
                }
            }
            let grid = (start.number(), start.number() + count as i64);
            ranges.retain(|range| match range.gone {
                Some(gone) => !still && range.days.0 >= grid.0 && range.days.1 < grid.1 && now.saturating_duration_since(gone) < leaving(STANDARD),
                None => true,
            });
            pieces.clone_from(&ranges);
        }
        let (wash, edge) = self.wash();
        for piece in &pieces {
            let (x, y, w, h) = place(piece.days);
            let since = |from: Instant| now.saturating_duration_since(from).as_secs_f32();
            let came = piece.came.map_or(1.0, |came| RANGE_IN.1.at(since(came) * 1000.0 / RANGE_IN.0 as f32));
            let went = piece.gone.map_or(0.0, |gone| LEAVE.at(since(gone) / leaving(STANDARD).as_secs_f32()));
            let _seen = frame.seen_through((came * (1.0 - went)).clamp(0.0, 1.0));
            // (Growing across as it is washed in, not with Windows' animation effects off.)
            let across = if reduced() { 1.0 } else { 0.6 + 0.4 * came };
            let (left, right) = piece.round;
            frame.within(Matrix3x2 { M11: across, M12: 0.0, M21: 0.0, M22: 1.0, M31: x * (1.0 - across), M32: 0.0 }, |frame| {
                let points = rounded(x, y, w, h, [left, right, right, left]);
                frame.fill_shape(&points, Fill::Solid(wash));
                let inner = rounded(x + 0.5, y + 0.5, w - 1.0, h - 1.0, [left - 0.5, right - 0.5, right - 0.5, left - 0.5]);
                let mut ring = inner.clone();
                ring.push(inner[0]);
                frame.stroke(&ring, edge, 1.0);
            });
        }
        // The disc under the day chosen.
        if current {
            let chosen = v.day.filter(|_| !multi).map(|day| day.number() - start.number()).filter(|n| (0..count as i64).contains(n));
            let seen = self.moves.to("disc-o", if chosen.is_some() { 1.0 } else { 0.0 }, FADE, now, false);
            if let Some(n) = chosen {
                let (cx, cy) = cell_at(n as usize);
                let (tx, ty) = (cx + (COLUMN - 42.0) / 2.0, cy + (CELL - 36.0) / 2.0);
                let jump = self.jump_disc.replace(false) || seen < 0.05 || reduced();
                let x = self.moves.to("disc-x", tx, DISC, now, jump);
                let y = self.moves.to("disc-y", ty, DISC, now, jump);
                let _seen = frame.seen_through(seen.clamp(0.0, 1.0));
                thumb(frame, theme, (x, y, 42.0, 36.0), round, 0.0);
            }
        }
        let font = Font { size: 14.0, weight: 500.0, ..theme.body };
        for n in 0..count {
            let day = start.plus(n as i64);
            let (x, y) = cell_at(n);
            let hit = Hit::Day(day);
            let inside = day.month == month.1;
            let ranged = multi && day >= first && day <= v.eday;
            let chosen = !multi && v.day == Some(day);
            if current && self.lit(hit) > 0.0 && !chosen && !ranged {
                frame.fill_rounded(highlight.alpha(self.lit(hit)), x + 3.0, y + 2.0, COLUMN - 6.0, CELL - 4.0, round);
            }
            let ink = if day == today {
                self.accent()
            } else if !inside || day < today {
                theme.text3
            } else {
                theme.text
            };
            let weight = if day == today || (ranged && (day == first || day == v.eday)) {
                700.0
            } else if chosen {
                650.0
            } else {
                500.0
            };
            let face = Font { weight, ..font };
            let text = day.day.to_string();
            let wide = frame.measure(&text, face);
            let fade = if inside { 1.0 } else { 0.7 };
            let shrink = if current { self.lights.pressed(&hit) } else { 1.0 };
            frame.within(scaled_about(shrink, x + COLUMN / 2.0, y + CELL / 2.0), |frame| {
                frame.text(&text, face, ink.alpha(ink.a * fade), x + (COLUMN - wide) / 2.0, frame.line_in(face, y + 9.5, 14.0), wide + 1.0, Align::Start);
                let colours = dots.get(n).map_or(&[][..], |dots| &dots[..]);
                let across = colours.len() as f32 * 3.0 + (colours.len().max(1) - 1) as f32 * 2.0;
                for (i, colour) in colours.iter().enumerate() {
                    let centre = Point { x: x + (COLUMN - across) / 2.0 + i as f32 * 5.0 + 1.5, y: y + 9.5 + 14.0 + 4.0 + 1.5 };
                    frame.fill_circle(Color::hex(*colour, fade), centre, 1.5);
                }
            });
            if current {
                hits.push((x, y, COLUMN, CELL, hit));
            }
        }
    }

    /// The time under the month: a to-do's whole day and the times kept ("+" adding the ruler's), an event's start and
    /// end, its whole day, its usual lengths.
    fn paint_time(&self, frame: &Frame, highlight: Color, grid: f32, now: Instant, hits: &mut Vec<(f32, f32, f32, f32, Hit)>) {
        let y = Self::time_y(grid);
        let v = self.value;
        let font = self.font();
        match self.mode {
            Mode::Todo => {
                let theme = &self.theme;
                let all = self.pick("全天", "All day");
                let mut choices = vec![Choice::new(Hit::AllDay, all)];
                let mut spans = vec![(PAD + TRACK_PAD, y + TRACK_PAD, frame.measure(all, font) + 22.0, SEG - 2.0 * TRACK_PAD)];
                // (Each as it comes and goes, those after it making room.)
                let rows: Vec<(u32, bool)> = self.kept_rows.rows().map(|(time, there)| (*time, there)).collect();
                let mut at = spans[0].0 + spans[0].2 + TRACK_GAP;
                for &(time, there) in &rows {
                    let said = written_time(time);
                    // (Wider under the pointer, by the mark that takes it out.)
                    let lit = there && (self.hover == Some(Hit::Kept(time)) || self.hover == Some(Hit::Remove(time)));
                    let grown = self.moves.to(&format!("kept-{time}"), if lit { 16.0 } else { 0.0 }, LIT_WIDER, now, reduced());
                    let room = self.kept_rows.room(&time);
                    let wide = (frame.measure(&said, font) + 22.0 + grown) * room;
                    spans.push((at, y + TRACK_PAD, wide, SEG - 2.0 * TRACK_PAD));
                    at += wide + TRACK_GAP * room;
                    choices.push(Choice { shows: self.kept_rows.shows(&time), live: there, ..Choice::new(Hit::Kept(time), said) });
                }
                let plus = (PAD + INNER - TRACK_PAD - 32.0, y + TRACK_PAD, 32.0, SEG - 2.0 * TRACK_PAD);
                spans.push(plus);
                choices.push(Choice::new(Hit::Plus, ""));
                let chosen = match (v.day, v.time) {
                    (Some(_), None) => Some(0),
                    (Some(_), Some(time)) => rows.iter().position(|(kept, there)| *there && *kept == time).map(|i| i + 1),
                    _ => None,
                };
                self.segmented(frame, "times", (PAD, y, INNER, SEG), &choices, Some(&spans), chosen, highlight, now, hits);
                let (px, py, pw, ph) = plus;
                frame.icon(Icon::Add, Point { x: px + pw / 2.0, y: py + ph / 2.0 }, 14.0, theme.text);
                for (i, (time, there)) in rows.iter().enumerate() {
                    let (bx, by, bw, bh) = spans[i + 1];
                    let grown = self.moves.value(&format!("kept-{time}"), now).unwrap_or(0.0);
                    if grown > 0.5 && *there {
                        let remove = Hit::Remove(*time);
                        let centre = Point { x: bx + bw - 11.0 - 8.0 + 8.0 * (grown / 16.0), y: by + bh / 2.0 };
                        let lit = self.lit(remove);
                        if lit > 0.0 {
                            frame.fill_circle(highlight.alpha(lit), centre, 8.0);
                        }
                        frame.icon(Icon::Close, centre, 11.0, theme.text.alpha((0.55 + 0.45 * lit) * grown / 16.0));
                        hits.push((centre.x - 8.0, by, 16.0, bh, remove));
                    }
                }
            }
            Mode::Event => {
                let end_said = if v.multi() { format!("{} {}", short_day(v.eday, self.zh()), written_time(v.end)) } else { written_time(v.end) };
                let items = [Choice { strong: written_time(v.start), ..Choice::new(Hit::Focus(End::Start), self.pick("开始", "Start")) }, Choice { strong: end_said, ..Choice::new(Hit::Focus(End::End), self.pick("结束", "End")) }];
                let chosen = (!v.all).then_some(if self.focus == End::Start { 0 } else { 1 });
                let all_w = frame.measure(self.pick("全天", "All day"), font) + 16.0 + 2.0 * TRACK_PAD;
                self.segmented(frame, "focus", (PAD, y, INNER - all_w - ROW_GAP, SEG), &items, None, chosen, highlight, now, hits);
                let all = [Choice::new(Hit::AllDay, self.pick("全天", "All day"))];
                self.segmented(frame, "all", (PAD + INNER - all_w, y, all_w, SEG), &all, None, v.all.then_some(0), highlight, now, hits);
                let lengths: Vec<Choice<Hit>> = LENGTHS.iter().map(|minutes| Choice::new(Hit::Length(*minutes), length_button(*minutes, self.zh()))).collect();
                let length = v.end_abs() - i64::from(v.start);
                let chosen = (!v.all).then(|| LENGTHS.iter().position(|minutes| i64::from(*minutes) == length)).flatten();
                self.segmented(frame, "lengths", (PAD, y + SEG + ROW_GAP, INNER, SEG), &lengths, None, chosen, highlight, now, hits);
            }
        }
    }

    /// The ruler of the day's hours, faded at its ends: a to-do's time under its needle, an event's hours a band on it
    /// held by either end.
    fn paint_ruler(&self, frame: &Frame, grid: f32, now: Instant, hits: &mut Vec<(f32, f32, f32, f32, Hit)>) {
        let theme = &self.theme;
        let (x, y, w, h) = (PAD, self.ruler_y(grid), INNER, RULER);
        let raw = self.glide.borrow().value(now);
        let centre = x + w / 2.0;
        let at = |minute: f32| centre + (minute - raw) * PPM;
        let idle = match self.mode {
            Mode::Todo => self.value.time.is_none(),
            Mode::Event => self.value.all,
        };
        let seen = self.moves.to("idle", if idle { 0.4 } else { 1.0 }, FADE, now, false);
        frame.clip_fading(x, y, w, h, (w * 0.16, w * 0.16));
        frame.fill_rounded(theme.track, x, y, w, h, day_round(theme));
        {
            let _seen = frame.seen_through(seen);
            // The event's band, and the grips at its ends (shown as the pointer is on it, held as it is held).
            if self.mode == Mode::Event {
                let band_seen = self.moves.to("band", if self.value.all { 0.0 } else { 1.0 }, FADE, now, false);
                let (a, b) = self.band_span();
                let (from, to) = (at(a as f32), at(b as f32));
                let (wash, edge) = self.wash();
                let band = day_round(theme).min(10.0);
                let _band = frame.seen_through(band_seen);
                frame.fill_rounded(wash, from, y + 5.0, to - from, h - 10.0, band);
                frame.stroke_rounded(Fill::Solid(edge), from, y + 5.0, to - from, h - 10.0, band, 1.0);
                let (multi, on_end) = (self.value.multi(), self.focus == End::End);
                let held = match self.drag {
                    Some(Drag::Grip(which)) => Some(which),
                    _ => None,
                };
                let on_band = matches!(self.ruler_hover, Some(OnRuler::Band | OnRuler::Grip(_))) || held.is_some();
                for (which, edge_x, shown) in [(End::Start, from, !(multi && on_end)), (End::End, to, !(multi && !on_end))] {
                    if !shown {
                        continue;
                    }
                    let strong = held == Some(which) || self.ruler_hover == Some(OnRuler::Grip(which));
                    let (name, held) = if which == End::Start { ("grip-start", "grip-start-held") } else { ("grip-end", "grip-end-held") };
                    let seen = self.moves.each_way(name, if strong { 1.0 } else if on_band { 0.55 } else { 0.0 }, crate::ui::motion::HOVERING, now, false);
                    if seen > 0.0 {
                        let tall = 10.0 + 3.0 * self.moves.each_way(held, if strong { 1.0 } else { 0.0 }, crate::ui::motion::HOVERING, now, reduced());
                        let lines = if which == End::Start { [edge_x - 3.5, edge_x + 3.0] } else { [edge_x - 4.5, edge_x + 2.0] };
                        for line in lines {
                            frame.fill_rounded(self.accent().alpha(seen), line, y + h / 2.0 - tall / 2.0, 1.5, tall, 1.0);
                        }
                    }
                }
            }
            // A quarter's mark, an hour's taller, and the hours.
            let small = Font { size: 11.5, weight: 400.0, ..theme.body };
            let label_y = if self.mode == Mode::Event { y + 6.0 } else { y + 9.0 };
            let first = (((raw - w / 2.0 / PPM) / 15.0).floor() * 15.0).max(0.0) as u32;
            let last = (((raw + w / 2.0 / PPM) / 15.0).ceil() * 15.0).min(1440.0) as u32;
            let mut minute = first;
            while minute <= last {
                let mx = at(minute as f32);
                let hour = minute % 60 == 0;
                let tall = if hour { 12.0 } else { 6.0 };
                frame.fill(theme.text.alpha(if hour { 0.5 } else { 0.25 }), mx, y + h - 9.0 - tall, 1.0, tall);
                if hour && minute < 1440 {
                    let said = format!("{:02}:00", minute / 60);
                    let wide = frame.measure(&said, small);
                    frame.text(&said, small, theme.text3, mx - wide / 2.0, frame.line_in(small, label_y, 17.25), wide + 1.0, Align::Start);
                }
                minute += 15;
            }
        }
        // A to-do's needle, nudged as an hour is reached.
        if self.mode == Mode::Todo {
            let accent = self.accent();
            let stretch = self.nudged.filter(|_| !reduced()).map_or(1.0, |from| {
                let t = now.saturating_duration_since(from).as_secs_f32() / NUDGE.as_secs_f32();
                if t >= 1.0 { 1.0 } else { 1.0 + 0.18 * (std::f32::consts::PI * t).sin() }
            });
            frame.within(Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: stretch, M31: 0.0, M32: (y + h / 2.0) * (1.0 - stretch) }, |frame| {
                frame.fill_rounded(accent, centre - 1.0, y + 5.0, 2.0, h - 10.0, 1.0);
                frame.fill_circle(accent, Point { x: centre, y: y + 8.0 }, 4.0);
            });
        }
        frame.unclip();
        hits.push((x, y, w, h, Hit::Ruler));
    }
}

/// How round the plate under a day, an event's days and the ruler are: within the sheet's own corners on glass, else the
/// skin's.
fn day_round(theme: &Theme) -> f32 {
    if theme.skin == Skin::Glass { 12.0 } else { theme.plate_round(36.0) }
}

/// The times kept for to-dos (minutes, in order).
fn kept_times() -> Vec<u32> {
    crate::app().settings.lock().unwrap().todo_times.iter().filter_map(|kept| clock(kept)).map(|(h, m)| h * 60 + m).collect()
}

/// The plate a thing chosen sits on among others on a track (a day, a button of a row): glass's pill on glass, else
/// a raised plate as Windows' own rows of buttons have it, as `lit` (0 to 1) as it is under the pointer.
pub(crate) fn thumb(frame: &dyn Canvas, theme: &Theme, (x, y, w, h): Area, radius: f32, lit: f32) {
    match theme.skin {
        Skin::Glass => crate::ui::view::glass_pill(frame, theme, (x, y, w, h), radius, lit),
        _ if theme.dark => {
            frame.fill_rounded(Color::hex(0xFFFFFF, 0.12 + 0.04 * lit), x, y, w, h, radius);
            frame.stroke_rounded(Fill::Solid(Color::hex(0xFFFFFF, 0.14)), x, y, w, h, radius, 1.0);
        }
        _ => {
            frame.shadow(Color::hex(0, 0.1), x, y, w, h, radius, 2.0, 1.0);
            frame.fill_rounded(Color::hex(0xFFFFFF, 1.0), x, y, w, h, radius);
            frame.stroke_rounded(Fill::Solid(Color::hex(0, 0.06)), x, y, w, h, radius, 1.0);
            if lit > 0.0 {
                frame.fill_rounded(theme.hover.alpha(lit), x, y, w, h, radius);
            }
        }
    }
}

/// Drawn `scale` times as large about (`x`, `y`).
fn scaled_about(scale: f32, x: f32, y: f32) -> Matrix3x2 {
    Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: x * (1.0 - scale), M32: y * (1.0 - scale) }
}

/// The outline of the box (`x`, `y`, `w`, `h`), its corners round by `radii` (top left, top right, bottom right,
/// bottom left), as points along it.
fn rounded(x: f32, y: f32, w: f32, h: f32, radii: [f32; 4]) -> Vec<Point> {
    const STEPS: usize = 8;
    let corners = [(x + w - radii[1], y + radii[1], radii[1], -std::f32::consts::FRAC_PI_2), (x + w - radii[2], y + h - radii[2], radii[2], 0.0), (x + radii[3], y + h - radii[3], radii[3], std::f32::consts::FRAC_PI_2), (x + radii[0], y + radii[0], radii[0], std::f32::consts::PI)];
    corners
        .iter()
        .flat_map(|&(cx, cy, r, from)| (0..=STEPS).map(move |step| {
            let angle = from + std::f32::consts::FRAC_PI_2 * step as f32 / STEPS as f32;
            Point { x: cx + r * angle.cos(), y: cy + r * angle.sin() }
        }))
        .collect()
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const WEEKDAYS_ZH: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
const WEEKDAYS_EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// A time as it is kept and shown: `09:00`.
fn written_time(minutes: u32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// "12月1日", "Dec 1".
fn month_day(day: Day, zh: bool) -> String {
    if zh {
        format!("{}月{}日", day.month, day.day)
    } else {
        format!("{} {}", &MONTHS[day.month as usize - 1][..3], day.day)
    }
}

/// The days from `first` to `last`, the month said once where it is one: "12月1日 – 3日", "Dec 30 – Jan 2".
fn days_said(first: Day, last: Day, zh: bool) -> String {
    let same = (first.year, first.month) == (last.year, last.month);
    let last = if !same { month_day(last, zh) } else if zh { format!("{}日", last.day) } else { last.day.to_string() };
    format!("{} – {last}", month_day(first, zh))
}

/// "12月1日 周二", "Tue, Dec 1".
fn day_said(day: Day, zh: bool) -> String {
    let weekday = day.weekday() as usize;
    if zh {
        format!("{} {}", month_day(day, zh), WEEKDAYS_ZH[weekday])
    } else {
        format!("{}, {}", WEEKDAYS_EN[weekday], month_day(day, zh))
    }
}

/// How far `day` is from today: "今天", "3 天后", "已过 2 天".
fn far_said(day: Day, zh: bool) -> String {
    let n = day.number() - Day::today().number();
    match (n, zh) {
        (0, true) => "今天".to_string(),
        (1, true) => "明天".to_string(),
        (2, true) => "后天".to_string(),
        (n, true) if n > 0 => format!("{n} 天后"),
        (n, true) => format!("已过 {} 天", -n),
        (0, false) => "Today".to_string(),
        (1, false) => "Tomorrow".to_string(),
        (-1, false) => "Yesterday".to_string(),
        (n, false) if n > 0 => format!("In {n} days"),
        (n, false) => format!("{} days ago", -n),
    }
}

/// `day` said short: today, tomorrow (the day after, in Chinese), else its month and day.
fn short_day(day: Day, zh: bool) -> String {
    match (day.number() - Day::today().number(), zh) {
        (0, _) => if zh { "今天" } else { "Today" }.to_string(),
        (1, _) => if zh { "明天" } else { "Tomorrow" }.to_string(),
        (2, true) => "后天".to_string(),
        _ => month_day(day, zh),
    }
}

/// How long `minutes` is: "1 小时 30 分钟", "2 天 1 小时", "1 hr 30 min" (whole days, `days`: "3 天").
fn length_said(minutes: i64, zh: bool, days: bool) -> String {
    let (d, r) = (minutes / 1440, minutes % 1440);
    if days {
        return if zh { format!("{d} 天") } else if d == 1 { "1 day".to_string() } else { format!("{d} days") };
    }
    let (h, m) = (r / 60, r % 60);
    let time = match (h, m, zh) {
        (0, 0, _) => String::new(),
        (0, m, true) => format!("{m} 分钟"),
        (h, 0, true) => format!("{h} 小时"),
        (h, m, true) => format!("{h} 小时 {m} 分钟"),
        (0, m, false) => format!("{m} min"),
        (h, 0, false) => format!("{h} hr"),
        (h, m, false) => format!("{h} hr {m} min"),
    };
    let day = match (d, zh) {
        (0, _) => String::new(),
        (d, true) => format!("{d} 天"),
        (1, false) => "1 day".to_string(),
        (d, false) => format!("{d} days"),
    };
    [day, time].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A usual length's button: "30 分钟", "1.5 小时", "1 hr".
fn length_button(minutes: u32, zh: bool) -> String {
    let hours = minutes as f32 / 60.0;
    match (minutes < 60, zh) {
        (true, true) => format!("{minutes} 分钟"),
        (true, false) => format!("{minutes} min"),
        (false, true) => format!("{hours} 小时"),
        (false, false) => format!("{hours} hr"),
    }
}

#[cfg(all(test, feature = "studio"))]
mod tests {
    use super::*;
    use crate::calendar::{ics, store::Kind};

    /// The picker of a to-do's time (no day, then today at a time kept) and of an event's (an hour today, three days, a
    /// whole day, its band under the pointer), in each skin, light and dark, in Chinese and English (in
    /// `target/calendar`).
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_the_picker() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let out = std::path::PathBuf::from(format!("{}/target/calendar", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let today = Day::today();
        let name = zone::windows_zones::this_pc_name();
        let read = |events: String| ics::read(format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n").as_bytes()).unwrap().remove(0);
        let date = |day: Day| format!("{:04}{:02}{:02}", day.year, day.month, day.day);
        let mut events = String::new();
        for (n, (offset, colour)) in [(0, 6), (0, 0), (1, 9), (3, 2), (8, 6), (9, 9), (15, 0), (16, 2), (22, 9)].iter().enumerate() {
            let day = date(today.plus(*offset));
            events += &format!("BEGIN:VEVENT\r\nUID:e{n}\r\nSUMMARY:e{n}\r\nDTSTART;TZID={name}:{day}T100000\r\nDTEND;TZID={name}:{day}T110000\r\nX-GLANCE-COLOR:{colour}\r\nEND:VEVENT\r\n");
        }
        let own = read(events);
        store::pretend(vec![store::Calendar::of(store::LOCAL, "本机日历", store::ACCENT, Kind::Local, true, &own, store::State::Ready)]);
        let todo = |day: Option<Day>, time: Option<u32>| Value { day, time, eday: day.unwrap_or(today), start: 540, end: 600, all: false };
        let event = |eday: Day, start: u32, end: u32, all: bool| Value { day: Some(today), time: None, eday, start, end, all };
        let pictures = [
            ("todo-none", Mode::Todo, todo(None, None), None),
            ("todo-time", Mode::Todo, todo(Some(today), Some(18 * 60)), None),
            ("event-hour", Mode::Event, event(today, 15 * 60, 16 * 60, false), None),
            ("event-days", Mode::Event, event(today.plus(2), 15 * 60, 16 * 60, false), None),
            ("event-all", Mode::Event, event(today, 540, 600, true), None),
            ("event-held", Mode::Event, event(today, 15 * 60, 16 * 60 + 30, false), Some(OnRuler::Grip(End::End))),
            ("event-far", Mode::Event, event(today.plus(10), 15 * 60, 16 * 60 + 30, false), None),
        ];
        let at = RECT { left: 0, top: 0, right: 100, bottom: 100 };
        let gfx = gfx::held().unwrap();
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            for dark in [true, false] {
                for lang in [Lang::Zh, Lang::En] {
                    let look = Look { skin: Some(skin), dark, frost: 1.0, zoom: 1.0 };
                    for (picture, mode, value, pointed) in pictures {
                        let window = Window::activating().unwrap();
                        let own = gfx::for_area(at).unwrap();
                        let surface = menu::Drawn::new(&own, window.hwnd, look).unwrap();
                        let of = if mode == Mode::Todo { For::Todo(PickFor::Field) } else { For::Event { floating: false } };
                        let mut picker = Picker::made(own, window, surface, of, mode, value, look, lang, Grid { lunar: lang == Lang::Zh, week_start: 0 });
                        picker.ruler_hover = pointed;
                        picker.kept = vec![9 * 60, 18 * 60];
                        picker.kept_rows.list(Instant::now(), picker.kept.iter().map(|time| (*time, false)));
                        let grid = picker.weeks(picker.month) as f32 * CELL;
                        let tall = picker.ruler_y(grid) + RULER + FOOT;
                        let scale = 2.0;
                        let pixels = gfx
                            .draw_offscreen(((WIDTH * scale) as u32, (tall * scale) as u32), scale, |frame| {
                                let _ = menu::rounded_sheet(frame, look, (0.0, 0.0, WIDTH, tall), false, 22.0);
                                picker.paint(frame, false, grid, Instant::now(), &mut Vec::new());
                            })
                            .unwrap();
                        let file = format!("pick-{skin:?}-{}-{}-{picture}.png", if dark { "dark" } else { "light" }, if lang == Lang::Zh { "zh" } else { "en" });
                        crate::studio::save_png(&out.join(&file), (WIDTH * scale) as u32, (tall * scale) as u32, &pixels).unwrap();
                        picker.window.destroy();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod placing {
    use super::*;

    /// A stay of days says its month once where it is one.
    #[test]
    fn days_of_one_month_say_it_once() {
        let day = |m, d| Day::of(2026, m, d).unwrap();
        assert_eq!(days_said(day(12, 1), day(12, 3), true), "12月1日 – 3日");
        assert_eq!(days_said(day(12, 1), day(12, 3), false), "Dec 1 – 3");
        assert_eq!(days_said(day(11, 30), day(12, 2), true), "11月30日 – 12月2日");
    }

    const WORK: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
    const TALL: f32 = 560.0;

    fn on_screen(rect: RECT, room: i32) -> bool {
        rect.left + room >= WORK.left && rect.top + room >= WORK.top && rect.right - room <= WORK.right && rect.bottom - room <= WORK.bottom
    }

    #[test]
    fn a_picker_is_below_its_button_where_it_fits() {
        let anchor = RECT { left: 600, top: 100, right: 700, bottom: 126 };
        let (rect, above) = placed(WIDTH, anchor, None, WORK, 1.0, 16.0, TALL);
        assert!(!above);
        assert_eq!(rect.top, anchor.bottom + APART as i32 - 16);
    }

    #[test]
    fn a_picker_is_beside_what_holds_it_where_it_fits_there() {
        let anchor = RECT { left: 30, top: 560, right: 230, bottom: 586 };
        let panel = RECT { left: 0, top: 20, right: 487, bottom: 900 };
        let (rect, above) = placed(WIDTH, anchor, Some(panel), WORK, 1.0, 16.0, TALL);
        assert!(!above);
        assert_eq!(rect.left + 16, panel.right + BESIDE as i32);
        assert!(on_screen(rect, 16));
    }

    /// A button too low for the picker below it and too high for it above, nothing to open it beside: the picker is on
    /// the screen all the same, never past its top.
    #[test]
    fn a_picker_is_never_past_the_screen_s_top() {
        for top in (300..=520).step_by(20) {
            let anchor = RECT { left: 30, top, right: 230, bottom: top + 26 };
            let (rect, above) = placed(WIDTH, anchor, None, WORK, 1.0, 16.0, TALL);
            assert!(on_screen(rect, 16), "a button at {top}: {:?}, above {above}", (rect.left, rect.top, rect.right, rect.bottom));
        }
    }
}
