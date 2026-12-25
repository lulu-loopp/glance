//! The card of an event, shown as the pointer rests on its row in the calendar's lane, and changed on: a plate in the
//! look of what it is opened from (the panel's, a widget's), beside it, level with the row. Shown so it is looked at
//! alone (see `Card::held`): the keys and the front left where they were, gone as the pointer leaves the row and the
//! card (see `keeps`). A press on it, or on the row, holds it: in front, the mouse its own, as a menu (owner,
//! 2026-12-04: one card for looking and changing, a click on what is to be changed the click that changes). Its title and its place written in where
//! they show, when it is, its calendar, its colour, "删除日程" at its foot. Each change is made at once (see
//! `store::change`): a word written as the keys are given back (Enter, a press elsewhere, the card put away), the rest
//! as they are chosen. A repeating event's card asks first which of its times are changed: the one pressed, that one and
//! those after it, or all. How it repeats is set on a plate of its own (see `ui::repeat`), shown on the card and in the
//! calendar as it is chosen, and made of the event as the plate is put away. A rule is never one time's: opened for one
//! time, it is set for that and those after it.
//!
//! An event of a calendar that is not written here (a subscription) is shown as it is, and why it cannot be changed.
//! A meeting's card has its "加入会议".
//!
//! The calendars and the colours are chosen on a plate of their own under their rows (see `Sub`), drawn by this
//! module, the card keeps the mouse meanwhile. Held, run by the loop of the thread that opened it, as a menu is (see
//! `menu::Menu`): in front, the mouse its own, put away as anything else comes in front, or by a press away from it,
//! or Esc.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, PostMessageW, SetForegroundWindow, MSG, WM_APP, WM_CHAR, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN};

use crate::calendar::edit::{Change, Field, Scope};
use crate::calendar::events::{Slot, When};
use crate::calendar::repeat::Repeat;
use crate::calendar::store::{self, Kind, COLOURS};
use crate::ui::canvas::{fitted, Align, Canvas, Color, Fill, Font, Point};
use crate::ui::appear::{Appear, Toward};
use crate::ui::gfx;
use crate::ui::hover_card::Side;
use crate::ui::icons::Icon;
use crate::ui::menu::{self, Look};
use crate::ui::text::Lang;
use crate::ui::theme::{Skin, Theme};
use crate::ui::typing::{Hand, Held, Typing};
use crate::ui::window::{Window, CAPTURE_LOST};
use crate::todo::Day;

/// Posted to the card's window as Tab is pressed in the field written in: its other one is.
const OTHER_FIELD: u32 = WM_APP + 61;

/// Its measures (DIPs), as the agreed design has them.
/// (As wide as the card resting on the event's row shows, its title and rows as that card's: see
/// `view::calendar::CARD_WIDTH`.)
const WIDTH: f32 = crate::ui::view::calendar::CARD_WIDTH;
const PAD: f32 = 14.0;
const TITLE: f32 = crate::ui::view::calendar::CARD_TITLE;
const ROW: f32 = crate::ui::view::calendar::CARD_ROW;
/// How far each line of a row's words after its first is below the one before.
const LINE: f32 = 20.0;
/// How far apart the lines of a title read on more than one are.
const TITLE_LINE: f32 = 24.0;
const SCOPE: f32 = crate::ui::plate::LINE;
const FOOT: f32 = 40.0;
/// How far a row's words are in from its icon's edge, and its icon from the row's.
const INSET: f32 = 8.0;
const ICON: f32 = crate::ui::view::calendar::CARD_ICON;
const WORDS: f32 = INSET + ICON + 10.0;
/// How far from what it is opened beside, and how far above the row it is level with.
const APART: f32 = 14.0;
const ABOVE: f32 = 10.0;
/// The plate the calendars and colours are chosen on: its width (the colours' as wide as their grid), a calendar's row,
/// a colour's square and the gap between them, the line naming the colour under the pointer.
const SUB_W: f32 = 236.0;
const SUB_PAD: f32 = 6.0;
const SUB_ROW: f32 = 32.0;
/// The most calendars its list shows at once, the rest scrolled to.
const SUB_MOST: usize = crate::ui::menu::LIST_ROWS;
/// How wide the place of the event's colour is, at the end of its calendar's row.
const COLOUR: f32 = 34.0;
/// The most lines a title and a place that cannot be changed are read on.
const READ_LINES: usize = 3;
const SWATCH: f32 = 26.0;
const SWATCH_GAP: f32 = 6.0;
const SWATCH_NAME: f32 = 22.0;
/// How long the caret shows, and is hidden, as it blinks.
const BLINK: Duration = Duration::from_millis(530);
/// The most a title or a place holds (UTF-16 units).
const MOST: usize = 1024;

/// A box on a plate: across, down, wide, tall (DIPs from its corner).
type Area = (f32, f32, f32, f32);

/// What a message to it came to.
pub enum Handled {
    /// None of its own.
    Not,
    /// Taken, nothing changed.
    Taken,
    /// The event changed (or taken away): what shows it to be drawn again.
    Changed,
    /// Put away (`asked`: by Esc or its own buttons, not left).
    Done { asked: bool },
}

/// What a place on it, or on its plate under a row, does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum EditHit {
    Scope(Scope),
    /// A field written in: the title, the place.
    Title,
    Place,
    When,
    Repeat,
    Calendars,
    Colours,
    Delete,
    Join,
    /// On the plate under a row: a calendar (by its place in the snapshot's list), one it cannot go to and why said on
    /// hover, a colour (none: its calendar's).
    Calendar(usize),
    Closed(usize),
    Colour(Option<u8>),
}

/// Which field is written in.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Writes {
    Title,
    Place,
}

/// The event it is of: its calendar's key, its UID, the slot of the time it was opened on, when that time is.
#[derive(Clone, PartialEq, Debug)]
pub struct Of {
    pub calendar: String,
    pub uid: String,
    pub slot: Slot,
    pub when: When,
}

/// The plate under a row: the calendars', or the colours'.
#[derive(Clone, Copy, PartialEq, Debug)]
enum SubOf {
    Calendars,
    Colours,
}

struct Sub {
    of: SubOf,
    plate: Plate,
    /// When it was opened, and how it comes in from the row it opened from (see `appear`): which way that is, how far
    /// along its facing edge, how large it is (DIPs).
    came: Instant,
    toward: crate::ui::appear::Toward,
    along: f32,
    area: (f32, f32),
    /// How far down its list is scrolled (DIPs), as it goes there.
    scroll: crate::ui::motion::Transition,
}

impl Sub {
    /// How far in it is at `now`, coming in.
    fn appear(&self, now: Instant) -> crate::ui::appear::Appear {
        crate::ui::appear::Appear::at(Some(now.saturating_duration_since(self.came)), self.toward, self.area, self.along)
    }

    /// Closed: going back toward the row it opened from, from as far in as it came, drawn as it was last (see
    /// `SUBS_GOING`), taking nothing meanwhile.
    fn go(mut self, look: Look, scale: f32) {
        let now = Instant::now();
        let had = self.appear(now).opacity;
        self.plate.window.set_click_through(true);
        SUBS_GOING.with_borrow_mut(|going| going.push((self, look, scale, now, had)));
    }
}

thread_local! {
    /// Plates closed under a card (see `Sub::go`), each going back toward its row: how it was drawn (its look, its
    /// scale), since when, from as far in as it had come.
    static SUBS_GOING: RefCell<Vec<(Sub, Look, f32, Instant, f32)>> = const { RefCell::new(Vec::new()) };
}

/// The plates closed under a card, a frame on as they go: each gone once it has gone back as far as it came. Whether
/// any is going still.
fn subs_going(now: Instant) -> bool {
    let gone: Vec<Sub> = SUBS_GOING.with_borrow_mut(|going| {
        let (gone, left): (Vec<_>, Vec<_>) = std::mem::take(going).into_iter().partition(|(_, _, _, since, _)| now.saturating_duration_since(*since) >= crate::ui::appear::takes_out());
        *going = left;
        let mut failed = Vec::new();
        for (at, (sub, look, scale, since, had)) in going.iter_mut().enumerate() {
            let appear = crate::ui::appear::Appear::shown(crate::ui::appear::going(*had, now.saturating_duration_since(*since)), sub.toward, sub.area, sub.along);
            if !sub.plate.draw_as_it_was(*scale, *look, sub.area, appear) {
                failed.push(at);
            }
        }
        let failed: Vec<Sub> = failed.into_iter().rev().map(|at| going.remove(at).0).collect();
        gone.into_iter().map(|(sub, ..)| sub).chain(failed).collect()
    });
    for sub in gone {
        let rect = sub.plate.rect;
        sub.plate.window.destroy();
        crate::widget::own_window_changed(rect);
    }
    SUBS_GOING.with_borrow(|going| !going.is_empty())
}

/// A window drawn as a menu's sheet: its device, its window, what it shows (taken out while it is drawn on), the room
/// round it for its shadows, what is on it as drawn and how often it was, where it is (physical px).
struct Plate {
    gfx: Rc<gfx::Gfx>,
    window: Window,
    surface: Option<menu::Drawn>,
    room: f32,
    words: gfx::Layer,
    drawn: u64,
    rect: RECT,
    _showing: crate::ui::life::Showing,
}

impl Plate {
    fn new(at: RECT, look: Look, activating: bool) -> Option<Plate> {
        let gfx = gfx::for_area(at).ok()?;
        let showing = crate::ui::life::Showing::of(&gfx);
        let window = if activating { Window::activating() } else { Window::new() }.ok()?;
        match menu::Drawn::new(&gfx, window.hwnd, look) {
            Ok(surface) => Some(Plate { gfx, room: surface.room(look), surface: Some(surface), window, words: gfx::Layer::default(), drawn: 0, rect: RECT::default(), _showing: showing }),
            Err(error) => {
                window.destroy();
                gfx::failed("calendar card", &gfx, Some(&error));
                None
            }
        }
    }

    /// Drawn `plate` large (DIPs) at `scale` in `look`, by `paint`. Whether it was.
    fn draw(&mut self, scale: f32, look: Look, plate: (f32, f32), appear: crate::ui::appear::Appear, paint: impl FnOnce(&dyn Canvas, bool)) -> bool {
        self.drawn += 1;
        self.drawn_as(scale, look, plate, appear, paint)
    }

    /// Drawn again as it was drawn last, as far in as `appear` says (going: see `Sub::go`).
    fn draw_as_it_was(&mut self, scale: f32, look: Look, plate: (f32, f32), appear: crate::ui::appear::Appear) -> bool {
        self.drawn_as(scale, look, plate, appear, |_, _| {})
    }

    /// Drawn as `appear` says, what is on it as `paint` draws it where that was not drawn yet (else as it was drawn).
    fn drawn_as(&mut self, scale: f32, look: Look, plate: (f32, f32), appear: crate::ui::appear::Appear, paint: impl FnOnce(&dyn Canvas, bool)) -> bool {
        let size = ((self.rect.right - self.rect.left).max(1) as u32, (self.rect.bottom - self.rect.top).max(1) as u32);
        let Some(mut surface) = self.surface.take() else { return false };
        let mut words = std::mem::take(&mut self.words);
        let drawn = surface.draw(&self.gfx.clone(), size, scale, look, self.room, plate, menu::sheet_radius(look, true, plate.1), &mut words, self.drawn, appear, |_, _| {}, |frame, frosted| paint(frame, frosted));
        (self.surface, self.words) = (Some(surface), words);
        if let Err(error) = &drawn {
            gfx::failed("calendar card", &self.gfx, Some(error));
        }
        drawn.is_ok()
    }
}

/// The card up.
struct Card {
    plate: Plate,
    theme: Theme,
    look: Look,
    lang: Lang,
    scale: f32,
    work: RECT,
    /// The window it was opened from, and the event's row there (on the screen).
    owner: isize,
    row: RECT,
    /// Whether it is held (pressed, or its row pressed): in front, the mouse and the keys its own. Not, it is looked at
    /// alone, and goes as the pointer leaves it and its row (see `keeps`).
    held: bool,
    /// How far down its title is (DIPs), as last laid out: kept where it is on the screen as what is over it comes and
    /// goes (see `redraw`).
    title_y: f32,
    /// The pointer's way from its row to it, while it is only looked at (see `outputs::Way`).
    way: crate::ui::outputs::Way,
    of: Of,
    scope: Scope,
    /// The field written in, what is written there, since when its caret blinks.
    writing: Option<(Writes, Typing, Instant)>,
    /// How far the words of the field written in were last drawn moved along (DIPs), and the presses on the card, to
    /// tell a double one: whether the last was the second of one.
    along_field: std::cell::Cell<f32>,
    clicks: crate::ui::keys::Clicks,
    twice: bool,
    sub: Option<Sub>,
    /// The colour under the pointer on the colours' plate (none: its calendar's), for the line naming it.
    pointed: Option<Option<u8>>,
    hover: Option<EditHit>,
    pressed: Option<EditHit>,
    /// How lit what the pointer is over, or just left, is, and how large what it holds down is drawn (on it and on its
    /// plate alike); whether any is on its way still (drawn each frame of the screen till they are there: see `tick`).
    lights: crate::ui::motion::Lights<EditHit>,
    lighting: bool,
    /// The values moving on it (the thumb of which times are changed, the fields' rings).
    moves: crate::ui::plate::Moves,
    hits: Vec<(f32, f32, f32, f32, EditHit)>,
    sub_hits: Vec<(f32, f32, f32, f32, EditHit)>,
    /// How far down the list on the plate under a row is, as it is drawn (see `Sub::scroll`).
    sub_scroll: std::cell::Cell<f32>,
    /// When its caret is next drawn.
    due: Option<Instant>,
    before: HWND,
    /// How the picker of its time lays out its month, and the time being picked there (shown as it is chosen, set as
    /// the picker is put away: see `pick`).
    grid: crate::ui::calendar::Grid,
    picking: Option<When>,
    /// What it was of, and which times its changes were made to, as the plate how it repeats is set on was opened (none:
    /// that is not up): what is chosen there is made of that.
    repeating: Option<(Of, Scope)>,
    /// Since when it is up, the side of it what it opened from is on, and how far along that edge the middle of the
    /// event's row is (DIPs): it comes in from there as a page the pointer rests on does (see `appear`). Put away: since
    /// when it goes, from as far in as it was.
    came: Instant,
    toward: Toward,
    along: f32,
    going: Option<(Instant, f32)>,
    /// Where it glides (on the screen, its window): from where it was, to where it goes, since when, and what it shows
    /// staying where it is laid out there meanwhile (none: it grew or shrank where it is, its title kept in its place,
    /// see `redraw`) or coming in over it as it glides, since when (opened in place of the card of another row, looked
    /// at alone, see `become_of`). Its window is where it is drawn (see `put`).
    glide: Option<(RECT, RECT, Instant, Option<Instant>)>,
    /// Where its window is put: moved there once drawn for there (see `redraw`).
    put: RECT,
}

/// How long a card glides from the row it was of to the one the pointer moved on to (as a thing moves where it stays),
/// and what it shows of the new row comes in (as content chosen in place of other), and how long it grows or shrinks
/// to its height as what it shows changes.
const GLIDE: Duration = crate::ui::motion::STANDARD;

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
    /// Cards put away, going back toward what they opened from (see `close`).
    static GOING: RefCell<Vec<Card>> = const { RefCell::new(Vec::new()) };
}

/// The card of `of` opened from the window `owner`, beside `whole` (what it is drawn in, on the screen) on `side`, level
/// with `row` (the event's row, on the screen), in `look`, held or looked at alone (`held`, see `Card::held`): any other
/// up before put away first. Up already, looked at, it is held where it is to be. Whether it is up.
#[allow(clippy::too_many_arguments)]
pub fn open(owner: HWND, of: Of, whole: RECT, row: RECT, side: Side, look: Look, lang: Lang, grid: crate::ui::calendar::Grid, held: bool) -> bool {
    let key = crate::ui::view::calendar::event_key(&of);
    let up = CARD.with_borrow_mut(|card| match card.as_mut() {
        Some(card) if card.owner == owner.0 as isize && crate::ui::view::calendar::event_key(&card.of) == key => Some(!held || card.held || card.hold()),
        _ => None,
    });
    if let Some(up) = up {
        return up;
    }
    // Another row's card up from the same window, looked at alone: it becomes this one's, gliding from where it is (not
    // that one going and this one coming, as the pointer goes down the rows). The same window: never a frame with
    // neither, as a window shown and another taken away are not on the screen in the same frame.
    let became = CARD.with_borrow_mut(|card| {
        card.as_mut()
            .filter(|card| card.owner == owner.0 as isize && !card.held && card.going.is_none() && card.sub.is_none() && card.writing.is_none())
            .and_then(|card| card.become_of(&of, whole, row, side, look, lang, grid).then(|| !held || card.hold()))
    });
    if let Some(up) = became {
        return up;
    }
    close(false);
    let Some(card) = Card::new(owner, of, whole, row, side, look, lang, grid, held) else { return false };
    CARD.with_borrow_mut(|kept| *kept = Some(card));
    true
}

/// Whether it is up and held (see `Card::held`).
pub fn held() -> bool {
    CARD.with_borrow(|card| card.as_ref().is_some_and(|card| card.held))
}

/// Whether it is up, opened from the window `owner` and looked at alone (not held), and the pointer at `at` (on the
/// screen) keeps it: on it, on its event's row or on the way between them (see `outputs::on_way`). Off it, nothing on
/// it is lit.
pub fn keeps(owner: HWND, at: POINT) -> bool {
    keeps_over(owner, at, false)
}

/// As `keeps`, the pointer on another event's row (`other`) there, where it may have come under the pointer as the
/// list moved: kept only as the pointer heads on over it to the card (see `outputs::passing`), that row's own card
/// opened as it rests there.
pub fn keeps_over(owner: HWND, at: POINT, other: bool) -> bool {
    CARD.with_borrow_mut(|card| {
        let Some(card) = card.as_mut().filter(|card| card.owner == owner.0 as isize && !card.held) else { return false };
        if !card.inside(at) && card.hover.take().is_some() {
            card.redraw();
        }
        let sheet = card.sheet();
        if other {
            crate::ui::outputs::passing(at, sheet, card.row, &mut card.way)
        } else {
            crate::ui::outputs::on_way(at, sheet, card.row, &mut card.way)
        }
    })
}

/// Put away, where it is up opened from the window `owner` and looked at alone: the pointer left it and its row.
pub fn let_go(owner: HWND) {
    if CARD.with_borrow(|card| card.as_ref().is_some_and(|card| card.owner == owner.0 as isize && !card.held)) {
        close(false);
    }
}

/// Whether it is up.
pub fn is_up() -> bool {
    CARD.with_borrow(Option::is_some)
}

/// What the row of the event it is of is known by (see `view::calendar::event_key`), where it is up, opened from the
/// window `owner`: that row lit while the pointer is on nothing else there.
pub fn shown_for(owner: HWND) -> Option<u64> {
    CARD.with_borrow(|card| card.as_ref().filter(|card| card.owner == owner.0 as isize).map(|card| crate::ui::view::calendar::event_key(&card.of)))
}

/// The window it was opened from and what the row of its event is known by, where it is up.
pub fn shown() -> Option<(HWND, u64)> {
    // (Its event may go by another id since it was opened: see `store::known`.)
    let of = |card: &Card| Of { uid: store::known(&card.of.calendar, &card.of.uid), ..card.of.clone() };
    CARD.with_borrow(|card| card.as_ref().map(|card| (HWND(card.owner as *mut _), crate::ui::view::calendar::event_key(&of(card)))))
}

/// Whether it is up, opened from the window `owner`.
pub fn up_for(owner: HWND) -> bool {
    CARD.with_borrow(|card| card.as_ref().is_some_and(|card| card.owner == owner.0 as isize))
}

/// Whether `hwnd` is one of its windows (its plate, or the one under a row).
pub fn owns(hwnd: HWND) -> bool {
    CARD.with_borrow(|card| card.as_ref().is_some_and(|card| card.plate.window.hwnd == hwnd || card.sub.as_ref().is_some_and(|sub| sub.plate.window.hwnd == hwnd)))
}

/// Whether it was left by something else coming in front, held (the picker of its time not among those).
pub fn left() -> bool {
    CARD.with_borrow(|card| card.as_ref().is_some_and(|card| card.held && unsafe { GetForegroundWindow() } != card.plate.window.hwnd && !crate::ui::pick::up_for(card.plate.window.hwnd)))
}

/// The time being chosen on the picker of its time, shown on it (none: as it is).
pub fn picking(when: Option<When>) {
    CARD.with_borrow_mut(|card| {
        if let Some(card) = card.as_mut() {
            card.picking = when;
            card.redraw();
        }
    });
}

/// The picker of its time put away, `chosen` (none: nothing, or put back): that made the event's time, the mouse its
/// own again (what shows the event is drawn again as the picker goes).
pub fn picked(chosen: Option<When>) {
    CARD.with_borrow_mut(|card| {
        let Some(card) = card.as_mut() else { return };
        card.picking = None;
        if let Some(when) = chosen {
            card.set_when(when);
        }
        if unsafe { GetForegroundWindow() } == card.plate.window.hwnd {
            card.plate.window.hold_mouse();
            card.point_here();
        }
        card.redraw();
    });
}

/// How the event repeats as it is being chosen on its plate (none: as it was), shown on it and seen in the calendar.
pub fn repeating(chosen: Option<Option<Repeat>>) {
    CARD.with_borrow_mut(|card| {
        if let Some(card) = card.as_mut() {
            card.set_repeating(chosen);
            card.redraw();
        }
    });
}

/// The plate how it repeats is set on put away, `chosen` (none: nothing, or put back): that made of the event, the mouse
/// its own again.
pub fn repeated(chosen: Option<Option<Repeat>>) {
    CARD.with_borrow_mut(|card| {
        let Some(card) = card.as_mut() else {
            store::preview_none();
            return;
        };
        card.set_repeated(chosen);
        if unsafe { GetForegroundWindow() } == card.plate.window.hwnd {
            card.plate.window.hold_mouse();
            card.point_here();
        }
        card.redraw();
    });
}

/// What a press on the card is to the plate up beside it (see `rescoped`): on no choice of times, on one it is not to be
/// set for, or on one it is, with what it is for then.
pub enum Rescoped {
    Elsewhere,
    No,
    To(Box<crate::ui::repeat::Asked>),
}

/// The pointer pressed at `at` (on the screen) while that plate is up: on which times the card's changes are made to,
/// those chosen, and what the plate is to be set for then.
pub fn rescoped(at: POINT) -> Rescoped {
    CARD.with_borrow_mut(|card| {
        let Some(card) = card.as_mut().filter(|card| card.repeating.is_some()) else { return Rescoped::Elsewhere };
        let Some(EditHit::Scope(scope)) = card.hit_at(at) else { return Rescoped::Elsewhere };
        // (Never one time's: see `Card::ask_repeat`.)
        if scope == Scope::One || scope == card.scope {
            return Rescoped::No;
        }
        let was = card.scope;
        card.set_repeating(None);
        card.scope = scope;
        let asked = card.asked();
        if asked.is_none() {
            card.scope = was;
        }
        card.redraw();
        asked.map_or(Rescoped::No, |asked| Rescoped::To(Box::new(asked)))
    })
}

/// A message for its windows.
pub fn handle(msg: &MSG) -> Handled {
    let handled = CARD.with_borrow_mut(|card| match card.as_mut() {
        Some(card) if card.plate.window.hwnd == msg.hwnd => card.handle(msg),
        _ => Handled::Not,
    });
    if let Handled::Done { asked } = handled {
        close(asked);
    }
    handled
}

/// What its keys wrote in it (see `ui::keys::took`), drawn, where `hwnd` is its window.
pub fn written(hwnd: HWND) {
    CARD.with_borrow_mut(|card| {
        if let Some(card) = card.as_mut().filter(|card| card.plate.window.hwnd == hwnd) {
            card.redraw();
        }
    });
}

/// Its keys left (see `ui::keys::LEFT`, posted to its window with `wparam`): Esc (what is written left as it was), else
/// Enter or another window in front (kept). Whether the event changed.
pub fn keys_left(wparam: WPARAM) -> bool {
    CARD.with_borrow_mut(|card| card.as_mut().is_some_and(|card| card.stop_writing(wparam.0 != 1)))
}

/// Its caret blinked as it is due by `now`, and what the pointer is over or left lit on as it lights up or goes out:
/// when it is due next (the screen's next frame, while they light; none where it is not up, or nothing changes).
pub fn tick(now: Instant) -> Option<Duration> {
    // Those put away drawn going, each gone once it is.
    let going = GOING.with_borrow_mut(|going| {
        for mut card in std::mem::take(going) {
            let gone = card.going.is_some_and(|(since, _)| now.saturating_duration_since(since) >= crate::ui::appear::takes_out()) || !card.shown().is_some_and(|shown| card.draw(&shown));
            if gone {
                let rect = card.plate.rect;
                card.plate.window.destroy();
                crate::widget::own_window_changed(rect);
            } else {
                going.push(card);
            }
        }
        !going.is_empty()
    });
    let subs = subs_going(now);
    let up = CARD.with_borrow_mut(|card| {
        let card = card.as_mut()?;
        let coming = !card.appear(now).done() || card.moves.moving(now) || card.sub.as_ref().is_some_and(|sub| !sub.appear(now).done() || !sub.scroll.done(now));
        let gliding = card.glide(now);
        if card.lighting || coming || gliding || card.due.is_some_and(|due| due <= now) {
            card.redraw();
        }
        let blink = card.due.map(|due| due.saturating_duration_since(now));
        let frame = (card.lighting || coming || gliding).then(crate::ui::motion::until_refresh);
        match (blink, frame) {
            (Some(blink), Some(frame)) => Some(blink.min(frame)),
            (blink, frame) => blink.or(frame),
        }
    });
    match (up, (going || subs).then(crate::ui::motion::until_refresh)) {
        (Some(up), Some(frame)) => Some(up.min(frame)),
        (up, frame) => up.or(frame),
    }
}

/// Drawn again as the event is now (it changed: a calendar read again), or put away where it is no more.
pub fn refresh() {
    let gone = CARD.with_borrow_mut(|card| card.as_mut().is_some_and(|card| !card.redraw()));
    if gone {
        close(false);
    }
}

/// Put away, if it is up, what is written in it kept: the front given back to what had it, where it still has it.
pub fn close(_asked: bool) {
    // (What is being chosen on the picker of its time, or the plate how it repeats is set on, first: made of the event by
    // the card, and either would be left behind it.)
    if let Some(hwnd) = CARD.with_borrow(|card| card.as_ref().map(|card| card.plate.window.hwnd)) {
        if crate::ui::pick::up_for(hwnd) {
            crate::ui::pick::close(false);
        }
    }
    let Some(mut card) = CARD.with_borrow_mut(Option::take) else { return };
    card.stop_writing(true);
    let hwnd = card.plate.window.hwnd;
    let held = unsafe { GetForegroundWindow() } == hwnd;
    crate::ui::window::let_go_of_capture(hwnd);
    crate::ui::tip::hide();
    if let Some(sub) = card.sub.take() {
        sub.go(card.look, card.scale);
    }
    let before = card.before;
    // (Going back toward what it opened from, from as far in as it came: see `tick`.)
    let now = Instant::now();
    card.going = Some((now, card.appear(now).opacity));
    // (Going where it is, what it shows as it is: not still coming in.)
    card.glide = None;
    card.hover = None;
    card.pressed = None;
    GOING.with_borrow_mut(|going| going.push(card));
    if held && !before.is_invalid() {
        let _ = unsafe { SetForegroundWindow(before) };
    }
}

/// What it shows of the event, as it is now.
struct Shown {
    title: String,
    place: String,
    when: String,
    calendar: String,
    calendar_colour: u32,
    colour: Option<u8>,
    meeting: Option<crate::calendar::meeting::Meeting>,
    repeats: bool,
    /// Whether it may be changed from one of its times on (see `calendar::edit::splits`), and how it repeats, said, with
    /// when that ends.
    splits: bool,
    repeat: (String, Option<String>),
    /// Why it cannot be changed here, where it cannot.
    fixed: Option<&'static str>,
}

impl Card {
    #[allow(clippy::too_many_arguments)]
    fn new(owner: HWND, of: Of, whole: RECT, row: RECT, side: Side, look: Look, lang: Lang, grid: crate::ui::calendar::Grid, held: bool) -> Option<Card> {
        let contact = crate::mouse::monitor_at(POINT { x: (row.left + row.right) / 2, y: (row.top + row.bottom) / 2 })?;
        let look = look.over_what_opened_it();
        // (Never taking the front as it is shown or clicked: held, it is brought there, see `hold`.)
        let plate = Plate::new(row, look, false)?;
        let theme = Theme::new(look.skin.unwrap_or(Skin::Fluent), look.dark);
        let mut card = Card {
            plate,
            theme,
            look,
            lang,
            scale: look.px(contact.scale),
            work: contact.work,
            owner: owner.0 as isize,
            row,
            held: false,
            title_y: 0.0,
            way: Default::default(),
            of,
            scope: Scope::One,
            writing: None,
            along_field: Default::default(),
            twice: false,
            clicks: Default::default(),
            sub: None,
            pointed: None,
            hover: None,
            pressed: None,
            lights: Default::default(),
            lighting: false,
            hits: Vec::new(),
            sub_scroll: Default::default(),
            moves: Default::default(),
            sub_hits: Vec::new(),
            due: None,
            before: HWND::default(),
            grid,
            picking: None,
            repeating: None,
            came: Instant::now(),
            toward: Toward::Left,
            along: 0.0,
            going: None,
            glide: None,
            put: RECT::default(),
        };
        let shown = card.shown()?;
        card.plate.rect = card.placed(&shown, whole, row, side);
        card.came = Instant::now();
        if !card.draw(&shown) {
            card.plate.window.destroy();
            return None;
        }
        card.plate.window.place(card.plate.rect);
        card.put = card.plate.rect;
        card.plate.window.show();
        crate::widget::own_window_changed(card.plate.rect);
        if held && !card.hold() {
            card.plate.window.destroy();
            return None;
        }
        Some(card)
    }

    /// Made the card of `of` (see `new`), where it can be in this window (its screen's device, scale and look the same):
    /// gliding from where it is to where that one is put, as large as that one is on the way, come in as far as it was,
    /// what it shows of `of` coming in over it (see `glide`, `content_shown`). Whether it was (not: as it was).
    #[allow(clippy::too_many_arguments)]
    fn become_of(&mut self, of: &Of, whole: RECT, row: RECT, side: Side, look: Look, lang: Lang, grid: crate::ui::calendar::Grid) -> bool {
        let Some(contact) = crate::mouse::monitor_at(POINT { x: (row.left + row.right) / 2, y: (row.top + row.bottom) / 2 }) else { return false };
        let look = look.over_what_opened_it();
        let same = look == self.look && look.px(contact.scale) == self.scale && gfx::for_area(row).is_ok_and(|gfx| Rc::ptr_eq(&gfx, &self.plate.gfx));
        if !same {
            return false;
        }
        let was = std::mem::replace(&mut self.of, of.clone());
        let Some(shown) = self.shown() else {
            self.of = was;
            return false;
        };
        (self.lang, self.grid, self.work, self.row) = (lang, grid, contact.work, row);
        self.scope = Scope::One;
        self.repeating = None;
        (self.pointed, self.hover, self.pressed, self.picking) = (None, None, None, None);
        self.lights = Default::default();
        self.lighting = false;
        self.hits.clear();
        self.way = Default::default();
        let from = self.plate.rect;
        let to = self.placed(&shown, whole, row, side);
        let now = Instant::now();
        self.glide = Some((from, to, now, Some(now)));
        self.draw(&shown);
        true
    }

    /// Where it is put for `shown`, beside `whole` (what it is opened from) on `side`, level with `row`: its title's
    /// place, the side it comes in from and where along it kept.
    fn placed(&mut self, shown: &Shown, whole: RECT, row: RECT, side: Side) -> RECT {
        let card = self;
        let tall = card.height(shown);
        card.title_y = card.title_at(shown);
        // Beside what it is opened from, on the side away from the screen's edge (as a card of it is), its top a little
        // above the row's, all of it on the screen.
        let px = |dips: f32| (dips * card.scale).round() as i32;
        let room = card.plate.room;
        let (w, h) = (px(WIDTH + 2.0 * room), px(tall + 2.0 * room));
        let work = card.work;
        let left = match side {
            Side::Right => whole.right + px(APART) - px(room),
            Side::Left => whole.left - px(APART) - w + px(room),
            Side::Below | Side::Above => row.left - px(room),
        };
        let top = match side {
            Side::Below => whole.bottom + px(APART) - px(room),
            Side::Above => whole.top - px(APART) - h + px(room),
            Side::Left | Side::Right => row.top - px(ABOVE) - px(room),
        };
        let left = left.clamp(work.left - px(room), (work.right - w + px(room)).max(work.left - px(room)));
        let top = top.clamp(work.top - px(room), (work.bottom - h + px(room)).max(work.top - px(room)));
        // (Coming in from the side of what it opened from, about the point of that edge by the event's row.)
        card.toward = match side {
            Side::Right => Toward::Left,
            Side::Left => Toward::Right,
            Side::Below => Toward::Up,
            Side::Above => Toward::Down,
        };
        card.along = match side {
            Side::Right | Side::Left => ((row.top + row.bottom) / 2 - top - px(room)) as f32 / card.scale,
            Side::Below | Side::Above => ((row.left + row.right) / 2 - left - px(room)) as f32 / card.scale,
        };
        RECT { left, top, right: left + w, bottom: top + h }
    }

    /// Held (see `held`): in front with the keys, the mouse its own, what had the front given it back as it goes.
    /// Whether it is (not let to the front, it is not).
    fn hold(&mut self) -> bool {
        self.end_glide();
        let hwnd = self.plate.window.hwnd;
        self.before = unsafe { GetForegroundWindow() };
        self.plate.window.take_keys(true);
        if unsafe { GetForegroundWindow() } != hwnd && !unsafe { SetForegroundWindow(hwnd) }.as_bool() {
            crate::journal::note("calendar card: not let to the front; not held");
            self.plate.window.take_keys(false);
            return false;
        }
        self.plate.window.hold_mouse();
        self.point_here();
        self.held = true;
        self.redraw();
        true
    }

    /// The pointer in the shape it has over what it is on (the mouse the card's again, the pointer not moved since).
    fn point_here(&self) {
        let mut at = POINT::default();
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut at) }.is_ok() {
            self.plate.window.point(shape_over(self.hit_at(at)));
        }
    }

    /// Its sheet on the screen (its window less the room round it for its shadows).
    fn sheet(&self) -> RECT {
        let room = (self.plate.room * self.scale).round() as i32;
        // (Gliding: where it is drawn and where it goes, both, where the two meet (it grows, shrinks or moves a little),
        // the pointer's way to it kept toward either: on what shows of it on its way, it is on it, as it is on where it
        // goes. Apart, where it goes: the room between them is not of it.)
        let rect = match self.glide {
            Some((_, to, ..)) => {
                let now = self.plate.rect;
                let meet = now.left < to.right && to.left < now.right && now.top < to.bottom && to.top < now.bottom;
                if meet { RECT { left: now.left.min(to.left), top: now.top.min(to.top), right: now.right.max(to.right), bottom: now.bottom.max(to.bottom) } } else { to }
            }
            None => self.plate.rect,
        };
        RECT { left: rect.left + room, top: rect.top + room, right: rect.right - room, bottom: rect.bottom - room }
    }

    fn zh(&self) -> bool {
        self.lang == Lang::Zh
    }

    fn pick<'a>(&self, chinese: &'a str, english: &'a str) -> &'a str {
        self.lang.pick(chinese, english)
    }

    /// The event as it is now: none where it is no more.
    fn shown(&self) -> Option<Shown> {
        let here = crate::calendar::zone::windows_zones::this_pc();
        let found = store::find(&self.of.calendar, &self.of.uid, self.of.slot, self.of.when, here.as_ref())?;
        let (calendar, occurrence) = (&found.calendar, &found.occurrence);
        let source = match calendar.kind {
            Kind::Google => Some(self.pick("Google 日历", "Google Calendar")),
            Kind::Outlook => Some(self.pick("Outlook 日历", "Outlook Calendar")),
            Kind::Subscription => Some(self.pick("订阅", "Subscription")),
            Kind::Local => None,
        };
        let fixed = match calendar.kind {
            Kind::Subscription if !calendar.writable => Some(self.pick("订阅的日历只能查看，请在提供它的应用中修改。", "A subscribed calendar is read-only. Change it in the app that provides it.")),
            Kind::Local if !calendar.writable => Some(self.pick("此日历暂时无法修改。", "This calendar can't be changed right now.")),
            _ if !calendar.writable => Some(self.pick("此日历只能查看。", "This calendar is read-only.")),
            _ if occurrence.others => Some(self.pick("此会议由他人组织，只能查看。", "This meeting is organized by someone else and is read-only.")),
            _ => None,
        };
        Some(Shown {
            title: occurrence.title.clone(),
            // (Shown, not changed: a place that is the meeting's link alone, as the meeting's row, not again as a place.
            // Changed, it is written as it is.)
            place: if fixed.is_some() && occurrence.meeting.as_ref().is_some_and(|meeting| crate::calendar::meeting::only_link(&occurrence.place, meeting)) { String::new() } else { occurrence.place.clone() },
            when: crate::ui::view::calendar::when_said(self.picking.as_ref().unwrap_or(&occurrence.when), here.as_ref(), self.zh()),
            calendar: source.map_or(calendar.name.clone(), |source| format!("{} · {source}", calendar.name)),
            calendar_colour: calendar.colour,
            colour: occurrence.colour,
            meeting: occurrence.meeting.clone(),
            repeats: found.repeats,
            splits: found.splits,
            repeat: match (found.repeats, found.series.and_then(|series| Some((series.repeat?, series.first)))) {
                (false, _) => (self.pick("不重复", "Doesn't repeat").to_string(), None),
                (true, None) => (self.pick("自定义规则", "Custom rule").to_string(), None),
                (true, Some((repeat, first))) => (repeat.said(first, self.lang), repeat.ends_said(first, self.lang)),
            },
            fixed,
        })
    }

    fn font(&self) -> Font {
        crate::ui::view::calendar::card_font(&self.theme)
    }

    fn title_font(&self) -> Font {
        crate::ui::view::calendar::card_title_font(&self.theme)
    }

    fn small(&self) -> Font {
        Font { size: 12.5, weight: 400.0, ..self.theme.body }
    }

    /// Where everything on it goes, the event shown as `shown`: each place and what it does, and how tall it is.
    fn layout(&self, shown: &Shown) -> (Vec<(Area, EditHit)>, f32) {
        let inner = WIDTH - 2.0 * PAD;
        let mut y = PAD;
        let mut placed = Vec::new();
        // (Which of a repeating event's times are changed, asked as it is held: it is changed from then on.)
        if shown.fixed.is_none() && shown.repeats && self.held {
            // (Each as wide as its words want, the room left shared out.)
            let scopes: &[Scope] = if shown.splits { &[Scope::One, Scope::Later, Scope::All] } else { &[Scope::One, Scope::All] };
            let wide: Vec<f32> = scopes.iter().map(|scope| self.plate.gfx.measure(self.scope_said(*scope), self.font())).collect();
            for (scope, span) in scopes.iter().zip(crate::ui::plate::side_by_side((PAD, y, inner, SCOPE), &wide)) {
                placed.push((span, EditHit::Scope(*scope)));
            }
            y += SCOPE + 8.0;
        }
        let title = TITLE + (self.title_lines(shown).len() as f32 - 1.0) * TITLE_LINE;
        placed.push(((PAD, y, inner, title), EditHit::Title));
        y += title + crate::ui::view::calendar::CARD_TITLE_GAP;
        // (Its time, on as many lines as it takes: see `when_lines`.)
        let when = ROW + (self.when_lines(shown).len() as f32 - 1.0) * LINE;
        placed.push(((PAD, y, inner, when), EditHit::When));
        y += when;
        // (How it repeats, and when that ends under it: said of an event that is not changed here only where it does.)
        if shown.fixed.is_none() || shown.repeats {
            let tall = ROW + if shown.repeat.1.is_some() { LINE } else { 0.0 };
            placed.push(((PAD, y, inner, tall), EditHit::Repeat));
            y += tall;
        }
        let mut row = |hit: EditHit, y: &mut f32| {
            placed.push(((PAD, *y, inner, ROW), hit));
            *y += ROW;
        };
        // (Its rows in the order the card resting on its row has them, what may be changed of it after: where, its
        // meeting, its calendar, its colour.)
        if shown.fixed.is_none() {
            row(EditHit::Place, &mut y);
            if shown.meeting.is_some() {
                y += ROW;
            }
            // (Its calendar, and at that row's end its colour, which is its calendar's till another is chosen.)
            placed.push(((PAD, y, inner - COLOUR, ROW), EditHit::Calendars));
            placed.push(((PAD + inner - COLOUR, y, COLOUR, ROW), EditHit::Colours));
            y += ROW;
        } else {
            // (Shown, not pressed: rows of words alone, the meeting's among them.)
            if !shown.place.is_empty() {
                y += ROW + (self.place_lines(shown).len() as f32 - 1.0) * LINE;
            }
            if shown.meeting.is_some() {
                y += ROW;
            }
            y += ROW;
            y += self.note_lines(shown).len() as f32 * 18.0 + 6.0;
        }
        y += 4.0;
        let foot = shown.fixed.is_none() || shown.meeting.is_some();
        if foot {
            placed.push(((PAD, y, inner, FOOT), if shown.fixed.is_none() { EditHit::Delete } else { EditHit::Join }));
            y += FOOT;
        }
        (placed, y + PAD - if foot { 6.0 } else { 0.0 })
    }

    fn scope_said(&self, scope: Scope) -> &'static str {
        match scope {
            Scope::One => self.lang.pick("仅此日程", "This event"),
            Scope::Later => self.lang.pick("此日程及以后", "This and later"),
            Scope::All => self.lang.pick("所有日程", "All events"),
        }
    }

    /// Its title in the lines it is read on: one where it may be changed (written in, it scrolls), else as many as it
    /// takes, `READ_LINES` at most.
    fn title_lines(&self, shown: &Shown) -> Vec<String> {
        if shown.fixed.is_none() || shown.title.is_empty() {
            return vec![shown.title.clone()];
        }
        self.read(&shown.title, self.title_font(), WIDTH - 2.0 * PAD - 2.0 * INSET)
    }

    /// Its place, where it may not be changed, the same.
    fn place_lines(&self, shown: &Shown) -> Vec<String> {
        self.read(&shown.place, self.font(), WIDTH - 2.0 * PAD - WORDS - INSET)
    }

    /// `text` in lines no wider than `width`, what is past `READ_LINES` of them cut off the last.
    fn read(&self, text: &str, font: Font, width: f32) -> Vec<String> {
        let mut lines = wrapped(&self.plate.gfx, text, font, width);
        if lines.len() > READ_LINES {
            let rest = lines.split_off(READ_LINES - 1).join(" ");
            lines.push(rest);
        }
        lines
    }

    /// Its time in the lines it is written on: one, else broken where its end is said after its start ("–"), that mark
    /// on the first.
    fn when_lines(&self, shown: &Shown) -> Vec<String> {
        let room = WIDTH - 2.0 * PAD - 2.0 * INSET - ICON - 10.0;
        let font = self.font();
        if self.plate.gfx.measure(&shown.when, font) <= room {
            return vec![shown.when.clone()];
        }
        match shown.when.split_once(" – ") {
            Some((start, end)) => vec![format!("{start} –"), end.to_string()],
            None => vec![shown.when.clone()],
        }
    }

    /// Why it cannot be changed, in the lines it is written on.
    fn note_lines(&self, shown: &Shown) -> Vec<String> {
        let Some(note) = shown.fixed else { return Vec::new() };
        wrapped(&self.plate.gfx, note, self.small(), WIDTH - 2.0 * PAD - 2.0 * INSET)
    }

    fn height(&self, shown: &Shown) -> f32 {
        self.layout(shown).1
    }

    /// How far down its title is laid out (DIPs), the event shown as `shown`.
    fn title_at(&self, shown: &Shown) -> f32 {
        self.layout(shown).0.iter().find(|(_, hit)| *hit == EditHit::Title).map_or(PAD, |((_, y, _, _), _)| *y)
    }

    fn handle(&mut self, msg: &MSG) -> Handled {
        let (x, y) = ((msg.lParam.0 & 0xFFFF) as i16 as i32, ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as i32);
        // (On the screen: the plate under a row is a window of its own, the mouse the card's. Where the card was as the
        // message was sent.)
        let mut at = POINT { x: self.put.left + x, y: self.put.top + y };
        // Looked at alone, a press on it holds it, and is its as held: on what it was pressed on, where on it, however
        // the card was laid out anew as it was held (what is shown only held come over it).
        if !self.held && matches!(msg.message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
            let pressed = self.hit_at(at).and_then(|hit| Some((hit, self.hit_origin(hit)?)));
            if !self.hold() {
                return Handled::Done { asked: false };
            }
            if let Some((was, now)) = pressed.and_then(|(hit, was)| Some((was, self.hit_origin(hit)?))) {
                (at.x, at.y) = (at.x + now.x - was.x, at.y + now.y - was.y);
            }
        }
        match msg.message {
            // (Held down since it was pressed in the field written in.)
            WM_MOUSEMOVE if matches!((&self.writing, self.pressed), (Some(_), Some(EditHit::Title | EditHit::Place))) => {
                self.drag_in_field(at);
                Handled::Taken
            }
            OTHER_FIELD => match self.other_field() {
                true => Handled::Changed,
                false => Handled::Taken,
            },
            WM_MOUSEMOVE => {
                let hover = self.hit_at(at);
                self.plate.window.point(shape_over(hover));
                let pointed = match hover {
                    Some(EditHit::Colour(colour)) => Some(colour),
                    _ => None,
                };
                if hover != self.hover || (pointed.is_some() && pointed != self.pointed) {
                    if hover != self.hover {
                        self.tell_closed(hover);
                    }
                    self.hover = hover;
                    if pointed.is_some() {
                        self.pointed = pointed;
                    }
                    self.redraw();
                }
                Handled::Taken
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN if !self.inside(at) => {
                // (Away from the plate under a row: that alone put away.)
                if self.sub.is_some() {
                    self.close_sub();
                    self.redraw();
                    return Handled::Taken;
                }
                Handled::Done { asked: false }
            }
            WM_LBUTTONDOWN => {
                self.pressed = self.hit_at(at);
                self.twice = self.clicks.press(at) == WM_LBUTTONDBLCLK;
                // A press in a field: the caret there, anywhere else on it, what is written kept.
                match self.pressed {
                    Some(EditHit::Title) => self.write(Writes::Title, at),
                    Some(EditHit::Place) => self.write(Writes::Place, at),
                    // (Which times are changed chosen as a field is written in: what is written kept to be made theirs.)
                    Some(EditHit::Scope(_)) => {}
                    _ => {
                        if self.stop_writing(true) {
                            self.redraw();
                            return Handled::Changed;
                        }
                    }
                }
                // (What it went down on drawn pressed.)
                self.redraw();
                Handled::Taken
            }
            WM_LBUTTONUP => {
                let pressed = self.pressed.take();
                let handled = match pressed.filter(|pressed| self.hit_at(at).as_ref() == Some(pressed)) {
                    Some(hit) => self.press(hit),
                    None => Handled::Taken,
                };
                // (What was let go of springing back, where the card stays up.)
                if pressed.is_some() && !matches!(handled, Handled::Done { .. }) {
                    self.redraw();
                }
                handled
            }
            WM_MOUSEWHEEL => {
                let turned = f32::from((msg.wParam.0 >> 16) as u16 as i16) / 120.0;
                self.scroll_sub(-turned * 3.0 * SUB_ROW);
                Handled::Taken
            }
            WM_KEYDOWN if self.sub.is_some() && self.sub_key(VIRTUAL_KEY(msg.wParam.0 as u16)) => Handled::Taken,
            WM_KEYDOWN if self.sub.is_some() && VIRTUAL_KEY(msg.wParam.0 as u16) == VK_RETURN => match self.hover {
                Some(hit @ (EditHit::Calendar(_) | EditHit::Colour(_))) => self.press(hit),
                _ => Handled::Taken,
            },
            WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONUP => Handled::Taken,
            WM_KEYDOWN if VIRTUAL_KEY(msg.wParam.0 as u16) == VK_ESCAPE => {
                if self.sub.is_some() {
                    self.close_sub();
                    self.redraw();
                    return Handled::Taken;
                }
                Handled::Done { asked: true }
            }
            // (The mouse taken by the picker of its time: its own again as that is put away.)
            CAPTURE_LOST if crate::ui::pick::up_for(self.plate.window.hwnd) => Handled::Taken,
            // Alt, as with a menu, or the mouse taken from it.
            WM_SYSKEYDOWN | CAPTURE_LOST => Handled::Done { asked: false },
            _ => Handled::Not,
        }
    }

    /// The event made to be `when`: whether it changed. What the card is of follows it (the slot of a time moved with
    /// its series, or of an event that does not repeat, moved as its start is).
    fn set_when(&mut self, when: When) -> bool {
        let Some(found) = self.found() else { return false };
        if found.occurrence.when == when {
            return false;
        }
        if !self.change(Change::Set(Field::When(when))) {
            // (By another app's rule, it stays on the days that says: see `edit::apply`.)
            if found.repeats && self.scope != Scope::One && found.series.is_none_or(|series| series.repeat.is_none()) {
                self.tell(EditHit::When, self.pick("此日程的重复规则由其他应用设定，只能修改时间，不能修改日期", "Another app set how this event repeats. You can change its time, not its date"));
            }
            return false;
        }
        if !(found.repeats && self.scope == Scope::One) {
            self.of.slot = moved_slot(self.of.slot, found.occurrence.when, when);
        }
        self.of.when = when;
        true
    }

    fn found(&self) -> Option<store::Found> {
        let here = crate::calendar::zone::windows_zones::this_pc();
        store::find(&self.of.calendar, &self.of.uid, self.of.slot, self.of.when, here.as_ref())
    }

    /// A press on `hit`, let go on it.
    fn press(&mut self, hit: EditHit) -> Handled {
        match hit {
            EditHit::Scope(scope) => {
                self.scope = scope;
                self.redraw();
                Handled::Taken
            }
            EditHit::Title | EditHit::Place => Handled::Taken,
            EditHit::When => {
                self.stop_writing(true);
                self.close_sub();
                let Some(((x, y, w, h), _)) = self.shown().and_then(|shown| self.layout(&shown).0.into_iter().find(|(_, hit)| *hit == EditHit::When)) else { return Handled::Taken };
                let px = |dips: f32| (dips * self.scale).round() as i32;
                let laid = self.laid();
                let (left, top) = (laid.left + px(self.plate.room + x), laid.top + px(self.plate.room + y));
                let anchor = RECT { left, top, right: left + px(w), bottom: top + px(h) };
                let room = px(self.plate.room);
                let card = RECT { left: laid.left + room, top: laid.top + room, right: laid.right - room, bottom: laid.bottom - room };
                let when = self.picking.unwrap_or(self.of.when);
                crate::ui::pick::open_event(self.plate.window.hwnd, when, anchor, card, self.look, self.lang, self.grid);
                self.redraw();
                Handled::Taken
            }
            EditHit::Repeat => {
                self.ask_repeat();
                Handled::Taken
            }
            EditHit::Calendars => self.toggle_sub(SubOf::Calendars),
            EditHit::Colours => self.toggle_sub(SubOf::Colours),
            EditHit::Calendar(n) => {
                // Another: the event moved there whole (see `store::move_to`), the card on it there.
                let key = store::snapshot().calendars.get(n).map(|calendar| calendar.key.clone());
                let moved = key.filter(|key| *key != self.of.calendar).and_then(|key| Some((store::move_to(&self.of.calendar, &self.of.uid, &key)?, key)));
                self.close_sub();
                if let Some((uid, key)) = moved {
                    // (What was done to it before is not put back where it is no more.)
                    crate::ui::view::calendar::changed_since(&self.of.calendar, &self.of.uid);
                    self.of.calendar = key;
                    self.of.uid = uid;
                }
                self.redraw();
                Handled::Taken
            }
            EditHit::Closed(_) => Handled::Taken,
            EditHit::Colour(colour) => {
                let changed = self.change(Change::Set(Field::Colour(colour)));
                self.close_sub();
                self.redraw();
                if changed { Handled::Changed } else { Handled::Taken }
            }
            EditHit::Delete => {
                let Some(shown) = self.shown() else { return Handled::Done { asked: true } };
                let of = self.of.clone();
                if let Some(before) = store::change(&of.calendar, &of.uid, of.slot, of.when, self.scope, Change::Delete) {
                    crate::ui::view::calendar::deleted(before, shown.title);
                }
                self.writing = None;
                Handled::Done { asked: true }
            }
            EditHit::Join => {
                if let Some(meeting) = self.shown().and_then(|shown| shown.meeting) {
                    super::open(&meeting.url);
                }
                Handled::Done { asked: true }
            }
        }
    }

    /// `change` made to the event, to its times `scope` names: whether it was. The card is of what the event is known by
    /// from there.
    fn change(&mut self, change: Change) -> bool {
        let of = &self.of;
        let Some(before) = store::change(&of.calendar, &of.uid, of.slot, of.when, self.scope, change) else { return false };
        crate::ui::view::calendar::changed_since(&of.calendar, &of.uid);
        if let Some(fresh) = before.fresh {
            self.of.uid = fresh;
        }
        true
    }

    /// The plate how it repeats is set on opened by its row: for one time chosen, for that and those after it (where the
    /// event may be made two), else for all.
    fn ask_repeat(&mut self) {
        self.stop_writing(true);
        self.close_sub();
        self.end_glide();
        let Some(shown) = self.shown() else { return };
        self.repeating = Some((self.of.clone(), self.scope));
        self.scope = match self.scope {
            _ if !shown.repeats => Scope::All,
            Scope::One if shown.splits => Scope::Later,
            Scope::One => Scope::All,
            scope => scope,
        };
        let (Some(asked), Some(((x, y, w, h), _))) = (self.asked(), self.layout(&shown).0.into_iter().find(|(_, hit)| *hit == EditHit::Repeat)) else {
            self.repeating = None;
            return;
        };
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let laid = self.laid();
        let room = self.plate.room;
        let (left, top) = (laid.left + px(room + x), laid.top + px(room + y));
        // (Its row is a line taller once when it ends is said on it, as may be chosen there: clear of that.)
        let anchor = RECT { left, top, right: left + px(w), bottom: top + px(h.max(ROW + LINE)) };
        let card = RECT { left: laid.left + px(room), top: laid.top + px(room), right: laid.right - px(room), bottom: laid.bottom - px(room) };
        self.redraw();
        if !crate::ui::repeat::open_event(self.plate.window.hwnd, asked, anchor, card, self.look, self.lang, self.grid) {
            self.set_repeated(None);
            self.redraw();
        }
    }

    /// What that plate is to be set for: the event as it is, of the times its changes are made to.
    fn asked(&self) -> Option<crate::ui::repeat::Asked> {
        let here = crate::calendar::zone::windows_zones::this_pc();
        let of = &self.repeating.as_ref()?.0;
        let found = store::find(&of.calendar, &of.uid, of.slot, of.when, here.as_ref())?;
        let series = store::series(&of.calendar, &of.uid, of.slot, self.scope == Scope::Later)?;
        // (As long as its series is, not as this time of it may be on its own.)
        let long = series.long;
        let custom = found.repeats && series.repeat.is_none();
        let shown = slot_day(of.slot);
        // (By another app's rule: when it comes is asked of the calendar.)
        let mut next = Vec::new();
        while custom && next.len() < 2 {
            let from = next.last().copied().unwrap_or(shown).plus(1);
            match store::nearest(&of.calendar, &of.uid, from, here.as_ref()).map(|one| slot_day(one.slot)).filter(|day| *day >= from) {
                Some(day) => next.push(day),
                None => break,
            }
        }
        let on = super::add::first_day(found.occurrence.when);
        Some(crate::ui::repeat::Asked { first: series.first, shown, on, repeat: series.repeat, custom, next, long, clamped: found.calendar.kind == Kind::Outlook })
    }

    /// `chosen` of how the event repeats (none: as it was), seen as it would be made of it, the card on the time of it
    /// it was opened on, or the next it comes at.
    fn set_repeating(&mut self, chosen: Option<Option<Repeat>>) {
        let Some((of, _)) = self.repeating.clone() else { return };
        store::preview_none();
        self.of = of.clone();
        if let Some(chosen) = chosen {
            if let Some(known) = store::preview(&of.calendar, &of.uid, of.slot, of.when, self.scope, &Change::Set(Field::Repeat(chosen))) {
                self.of.uid = known;
                self.nearest(slot_day(of.slot));
            }
        }
        self.show_day();
    }

    /// The same, made of the event, and which times changes are made to put back where nothing was chosen.
    fn set_repeated(&mut self, chosen: Option<Option<Repeat>>) {
        let Some((of, scope)) = self.repeating.take() else { return };
        store::preview_none();
        self.of = of.clone();
        let Some(chosen) = chosen else {
            self.scope = scope;
            self.show_day();
            return;
        };
        let repeated = self.found().is_some_and(|found| found.repeats);
        let Some(before) = store::change(&of.calendar, &of.uid, of.slot, of.when, self.scope, Change::Set(Field::Repeat(chosen))) else {
            self.scope = scope;
            self.show_day();
            return;
        };
        crate::ui::view::calendar::changed_since(&of.calendar, &of.uid);
        if let Some(fresh) = &before.fresh {
            self.of.uid = fresh.clone();
        }
        self.nearest(slot_day(of.slot));
        self.show_day();
        // (An event that did not repeat, or does no more, is changed whole.)
        if !repeated || chosen.is_none() {
            self.scope = Scope::All;
        }
        use crate::ui::view::calendar::{undoing, Undone};
        if repeated && chosen.is_none() {
            undoing(before, Undone::Once);
        } else if before.lost > 0 {
            let lost = before.lost;
            undoing(before, Undone::Repeats(lost));
        }
    }

    /// The card on the time it was on, where its event comes then still, else on the first it comes at from `day` on (its
    /// last, where it comes no more).
    fn nearest(&mut self, day: Day) {
        let here = crate::calendar::zone::windows_zones::this_pc();
        if let Some(found) = self.found() {
            self.of.when = found.occurrence.when;
            return;
        }
        if let Some(one) = store::nearest(&self.of.calendar, &self.of.uid, day, here.as_ref()) {
            (self.of.slot, self.of.when) = (one.slot, one.when);
        }
    }

    /// The day the time it is of begins on chosen in the calendar, where the one chosen there is none of its.
    fn show_day(&self) {
        let here = crate::calendar::zone::windows_zones::this_pc();
        let chosen = crate::ui::view::calendar::shown().1;
        let first = super::add::first_day(self.of.when);
        if store::days_of(&self.of.when, chosen, chosen.plus(1), here.as_ref()).is_empty() {
            crate::ui::view::calendar::choose(first);
        }
    }

    /// The field `writes` written in, its caret where `at` is (on the screen), the keys its window's.
    fn write(&mut self, writes: Writes, at: POINT) {
        let Some(shown) = self.shown() else { return };
        if self.writing.as_ref().is_some_and(|(was, ..)| *was != writes) {
            self.stop_writing(true);
        }
        let into = (at.x - self.plate.rect.left) as f32 / self.scale - self.plate.room - self.field_left(writes);
        // (Pressed as it was drawn: along as far as its words were moved for its caret to show, cut where they did not
        // fit at rest.)
        let along = if self.writing.is_some() { self.along_field.get() } else { 0.0 };
        self.open_field(writes, &shown);
        let hand = Hand::Pressed { extend: Held::now().shift, twice: self.twice };
        self.point_in_field(into + along, hand);
        self.redraw();
    }

    /// The pointer held down since it was pressed in the field written in, moved to `at` (on the screen).
    fn drag_in_field(&mut self, at: POINT) {
        let Some(writes) = self.writing.as_ref().map(|(writes, ..)| *writes) else { return };
        let into = (at.x - self.plate.rect.left) as f32 / self.scale - self.plate.room - self.field_left(writes);
        self.point_in_field(into + self.along_field.get(), Hand::Moved);
        self.redraw();
    }

    /// The pointer on the words of the field written in, `into` DIPs across them, `how` it is there.
    fn point_in_field(&mut self, into: f32, how: Hand) {
        let font = match self.writing.as_ref() {
            Some((Writes::Title, ..)) => self.title_font(),
            _ => self.font(),
        };
        let gfx = &self.plate.gfx;
        let Some((_, typing, since)) = self.writing.as_mut() else { return };
        let at = typing.place_across(into, |n| gfx.measure(&String::from_utf16_lossy(&typing.text[..n]), font));
        typing.by_hand(at, how);
        *since = Instant::now();
    }

    /// The field `writes`, of the event as `shown`, written in, the keys its window's.
    fn open_field(&mut self, writes: Writes, shown: &Shown) {
        self.writing.get_or_insert_with(|| {
            let mut typing = Typing::most(MOST);
            let text = if writes == Writes::Title { &shown.title } else { &shown.place };
            typing.put(&text.encode_utf16().collect::<Vec<_>>());
            (writes, typing, Instant::now())
        });
        crate::ui::keys::take(self.plate.window.hwnd, Rc::new(answer));
    }

    /// Tab in the field written in: what is written there kept, the other of the two written in, all of it chosen.
    /// Whether the event changed.
    fn other_field(&mut self) -> bool {
        let Some(writes) = self.writing.as_ref().map(|(writes, ..)| *writes) else { return false };
        let changed = self.stop_writing(true);
        let other = if writes == Writes::Title { Writes::Place } else { Writes::Title };
        if let Some(shown) = self.shown() {
            self.open_field(other, &shown);
            if let Some((_, typing, _)) = self.writing.as_mut() {
                typing.choose_all();
            }
        }
        self.redraw();
        changed
    }

    /// Where the field `writes` starts on its plate (DIPs across).
    fn field_left(&self, writes: Writes) -> f32 {
        match writes {
            Writes::Title => PAD + INSET,
            Writes::Place => PAD + WORDS,
        }
    }

    /// The field written in left, what is written made the event's where `keep` and it is another: whether the event
    /// changed.
    fn stop_writing(&mut self, keep: bool) -> bool {
        let Some((writes, typing, _)) = self.writing.take() else { return false };
        crate::ui::keys::give_back(self.plate.window.hwnd);
        let written = typing.string();
        let Some(shown) = self.shown().filter(|_| keep) else {
            self.redraw();
            return false;
        };
        let changed = match writes {
            Writes::Title if written.trim() != shown.title.trim() => self.change(Change::Set(Field::Title(written))),
            Writes::Place if written.trim() != shown.place.trim() => self.change(Change::Set(Field::Place(written))),
            _ => false,
        };
        self.redraw();
        changed
    }

    fn toggle_sub(&mut self, of: SubOf) -> Handled {
        let open = self.sub.as_ref().map(|sub| sub.of);
        self.close_sub();
        if open != Some(of) {
            self.open_sub(of);
        }
        self.redraw();
        Handled::Taken
    }

    /// `said` of what is at `hit` on the card, over it.
    fn tell(&self, hit: EditHit, said: &str) {
        let Some(&(x, y, w, h, _)) = self.hits.iter().find(|one| one.4 == hit) else { return };
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let (left, top) = (self.plate.rect.left + px(self.plate.room + x), self.plate.rect.top + px(self.plate.room + y));
        crate::ui::tip::show(self.plate.window.hwnd, said, RECT { left, top, right: left + px(w), bottom: top + px(h) }, self.look.dark);
    }

    /// Why the event cannot go to the calendar under the pointer (`hover`), said under its row: else nothing said.
    fn tell_closed(&self, hover: Option<EditHit>) {
        let (Some(EditHit::Closed(n)), Some(sub)) = (hover, self.sub.as_ref()) else {
            crate::ui::tip::hide();
            return;
        };
        let snapshot = store::snapshot();
        let said = snapshot.calendars.get(n).and_then(|calendar| store::movable(&snapshot, &self.of.calendar, &self.of.uid, &calendar.key).err()).and_then(|why| why.said(self.lang));
        let Some(said) = said else {
            crate::ui::tip::hide();
            return;
        };
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let down = SUB_PAD + n as f32 * SUB_ROW - sub.scroll.value(Instant::now());
        let (left, top) = (sub.plate.rect.left + px(sub.plate.room + SUB_PAD), sub.plate.rect.top + px(sub.plate.room + down));
        crate::ui::tip::show(sub.plate.window.hwnd, said, RECT { left, top, right: left + px(SUB_W - 2.0 * SUB_PAD), bottom: top + px(SUB_ROW) }, self.look.dark);
    }

    fn close_sub(&mut self) {
        crate::ui::tip::hide();
        if let Some(sub) = self.sub.take() {
            sub.go(self.look, self.scale);
        }
        self.sub_hits.clear();
        self.pointed = None;
    }

    /// The plate under the row of `of` opened, its left edge with the row's, under it where it fits, else over it.
    fn open_sub(&mut self, of: SubOf) {
        self.end_glide();
        let Some(shown) = self.shown() else { return };
        let row = if of == SubOf::Calendars { EditHit::Calendars } else { EditHit::Colours };
        let Some(&((x, y, row_w, h), _)) = self.layout(&shown).0.iter().find(|(_, hit)| *hit == row) else { return };
        let tall = self.sub_height(of);
        let look = self.look;
        let Some(mut plate) = Plate::new(self.plate.rect, look, false) else { return };
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let (room, card_room) = (plate.room, self.plate.room);
        let (w, hh) = (px(SUB_W + 2.0 * room), px(tall + 2.0 * room));
        // (Within the card's own width: the colour's place is at its row's end.)
        let shift = (x + SUB_W - (WIDTH - PAD)).max(0.0);
        let left_of_row = shift;
        let left = self.plate.rect.left + px(card_room + x - shift) - px(room);
        let below = self.plate.rect.top + px(card_room + y + h + 6.0) - px(room);
        let above = self.plate.rect.top + px(card_room + y - 6.0 - tall) - px(room);
        // (Where neither way has room for it, as low as the screen lets it be.)
        let top = if below + hh - px(room) <= self.work.bottom {
            below
        } else if above + px(room) >= self.work.top {
            above
        } else {
            self.work.bottom - hh + px(room)
        };
        plate.rect = RECT { left, top, right: left + w, bottom: top + hh };
        // (Never part of what is behind a glass of Glance's, as a tip is not.)
        crate::ui::scene::leave_out(plate.window.hwnd, true);
        plate.window.set_click_through(true);
        // (Coming in from its row, over it or under it.)
        let toward = if top != above { crate::ui::appear::Toward::Up } else { crate::ui::appear::Toward::Down };
        // (The calendar it is in among those it shows.)
        let at = store::snapshot().calendars.iter().position(|calendar| calendar.key == self.of.calendar).unwrap_or(0) as f32;
        let scroll = (at * SUB_ROW + SUB_ROW / 2.0 - tall / 2.0).clamp(0.0, self.sub_most(of));
        let along = (row_w / 2.0 + left_of_row).clamp(0.0, SUB_W);
        self.sub = Some(Sub { of, plate, came: Instant::now(), toward, along, area: (SUB_W, tall), scroll: crate::ui::motion::Transition::settled(scroll) });
        self.pointed = None;
    }

    /// How far down the list of its plate may be scrolled (DIPs).
    fn sub_most(&self, of: SubOf) -> f32 {
        match of {
            SubOf::Calendars => store::snapshot().calendars.len().saturating_sub(SUB_MOST) as f32 * SUB_ROW,
            SubOf::Colours => 0.0,
        }
    }

    /// Its plate's list scrolled `by` DIPs on.
    fn scroll_sub(&mut self, by: f32) {
        let Some(most) = self.sub.as_ref().map(|sub| self.sub_most(sub.of)) else { return };
        let Some(sub) = self.sub.as_mut() else { return };
        let to = (sub.scroll.target() + by).clamp(0.0, most);
        if to != sub.scroll.target() {
            if crate::ui::motion::reduced() {
                sub.scroll.jump(to);
            } else {
                sub.scroll.retarget(to, crate::ui::motion::STANDARD, crate::ui::motion::MOVE, Instant::now());
            }
            self.redraw();
        }
    }

    /// `key` on the plate under a row: the arrows light the next of what may be chosen on it, scrolled to where it is
    /// not shown. Whether it is one of those.
    fn sub_key(&mut self, key: VIRTUAL_KEY) -> bool {
        let Some(of) = self.sub.as_ref().map(|sub| sub.of) else { return false };
        let by: i64 = match (key, of) {
            (VK_UP, SubOf::Calendars) | (VK_LEFT, SubOf::Colours) => -1,
            (VK_DOWN, SubOf::Calendars) | (VK_RIGHT, SubOf::Colours) => 1,
            (VK_UP, SubOf::Colours) => -(ACROSS as i64),
            (VK_DOWN, SubOf::Colours) => ACROSS as i64,
            _ => return false,
        };
        let options: Vec<EditHit> = match of {
            SubOf::Calendars => {
                let snapshot = store::snapshot();
                let open = |calendar: &store::Calendar| calendar.key == self.of.calendar || store::movable(&snapshot, &self.of.calendar, &self.of.uid, &calendar.key).is_ok();
                snapshot.calendars.iter().enumerate().filter(|(_, calendar)| open(calendar)).map(|(n, _)| EditHit::Calendar(n)).collect()
            }
            SubOf::Colours => colour_options().into_iter().map(EditHit::Colour).collect(),
        };
        let now = match self.hover.and_then(|hover| options.iter().position(|option| *option == hover)) {
            Some(at) => at as i64 + by,
            // (None lit yet: from the one chosen.)
            None => match of {
                SubOf::Calendars => options.iter().position(|option| matches!(option, EditHit::Calendar(n) if store::snapshot().calendars.get(*n).is_some_and(|calendar| calendar.key == self.of.calendar))),
                SubOf::Colours => self.shown().and_then(|shown| options.iter().position(|option| *option == EditHit::Colour(shown.colour))),
            }
            .map_or(0, |at| at as i64 + by),
        };
        let Some(option) = usize::try_from(now).ok().and_then(|now| options.get(now)).copied() else { return true };
        self.hover = Some(option);
        match option {
            EditHit::Colour(colour) => self.pointed = Some(colour),
            EditHit::Calendar(n) => {
                let (top, room) = (n as f32 * SUB_ROW, SUB_MOST as f32 * SUB_ROW);
                let at = self.sub.as_ref().map_or(0.0, |sub| sub.scroll.target());
                self.scroll_sub((top - at).min(0.0) + (top + SUB_ROW - at - room).max(0.0));
            }
            _ => {}
        }
        self.redraw();
        true
    }

    fn sub_height(&self, of: SubOf) -> f32 {
        match of {
            SubOf::Calendars => 2.0 * SUB_PAD + store::snapshot().calendars.len().min(SUB_MOST) as f32 * SUB_ROW,
            SubOf::Colours => 2.0 * SUB_PAD + 2.0 * SWATCH + SWATCH_GAP + SWATCH_NAME,
        }
    }

    /// Whether `at` (on the screen) is on its plate, or the one under a row.
    fn inside(&self, at: POINT) -> bool {
        let on = |plate: &Plate, w: f32| {
            let (x, y) = ((at.x - plate.rect.left) as f32 / self.scale - plate.room, (at.y - plate.rect.top) as f32 / self.scale - plate.room);
            let h = (plate.rect.bottom - plate.rect.top) as f32 / self.scale - 2.0 * plate.room;
            (0.0..=w).contains(&x) && (0.0..=h).contains(&y)
        };
        on(&self.plate, WIDTH) || self.sub.as_ref().is_some_and(|sub| on(&sub.plate, SUB_W))
    }

    /// Where on the screen what is pressed as `hit` on the card itself begins, as it was last drawn.
    fn hit_origin(&self, hit: EditHit) -> Option<POINT> {
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let (x, y, _, _, _) = self.hits.iter().find(|(_, _, _, _, at)| *at == hit)?;
        Some(POINT { x: self.plate.rect.left + px(self.plate.room + x), y: self.plate.rect.top + px(self.plate.room + y) })
    }

    fn hit_at(&self, at: POINT) -> Option<EditHit> {
        // (Each where it is drawn as it comes in: moved and made smaller as far as it is still to come.)
        let now = Instant::now();
        // (What it shows, where it is laid out: see `laid`.)
        let find = |plate: &Plate, appear: Appear, hits: &[(f32, f32, f32, f32, EditHit)], shift: f32| {
            let (x, y) = appear.back(((at.x - plate.rect.left) as f32 / self.scale - plate.room, (at.y - plate.rect.top) as f32 / self.scale - plate.room));
            let y = y - shift;
            hits.iter().find(|(hx, hy, w, h, _)| x >= *hx && x < hx + w && y >= *hy && y < hy + h).map(|hit| hit.4)
        };
        if let Some(sub) = self.sub.as_ref() {
            if let Some(hit) = find(&sub.plate, sub.appear(now), &self.sub_hits, 0.0) {
                return Some(hit);
            }
        }
        find(&self.plate, self.appear(now), &self.hits, self.shift())
    }

    /// Drawn again as the event is now: whether it is still there.
    fn redraw(&mut self) -> bool {
        let Some(shown) = self.shown() else { return false };
        let held = self.pressed.filter(|&pressed| self.hover == Some(pressed));
        self.lighting = self.lights.light(Instant::now(), self.hover.as_ref(), held.as_ref());
        // (As tall as it is now: its title kept where it was, what is over it come or gone, all of it on the screen.)
        let px = |dips: f32| (dips * self.scale).round() as i32;
        // (Growing or shrinking to it from where it is, as far as it is on its way to where it goes, gliding: at once
        // with Windows' animation effects off.)
        let h = px(self.height(&shown) + 2.0 * self.plate.room);
        let title_y = self.title_at(&shown);
        let goal = self.glide.map_or(self.plate.rect, |(_, to, ..)| to);
        let top = (goal.top - px(title_y - self.title_y)).max(self.work.top - px(self.plate.room));
        self.title_y = title_y;
        let grown = RECT { top, bottom: top + h, ..goal };
        if grown != goal {
            let now = Instant::now();
            match &mut self.glide {
                // (On its way already: on from where it is, not from where it set out, so as not to jump.)
                Some(glide) => *glide = (self.plate.rect, grown, now, glide.3),
                None if crate::ui::motion::reduced() => self.plate.rect = grown,
                None => self.glide = Some((self.plate.rect, grown, now, None)),
            }
        }
        // (Put where it was drawn for once it was: not drawn, it stays where it is.)
        if self.draw(&shown) {
            self.put_drawn();
        }
        self.draw_sub(&shown);
        true
    }

    /// Its window put where it was drawn last, where it is not there yet. (Moved first and drawn on the next frame, it
    /// showed what it drew for where it was, as large as that, for a frame.)
    fn put_drawn(&mut self) {
        if self.put != self.plate.rect {
            let was = self.put;
            // (Under the plate how it repeats is set on, which has it grow as it is chosen: not brought over it.)
            self.plate.window.place_keeping(self.plate.rect);
            self.put = self.plate.rect;
            crate::widget::own_window_changed(was);
            crate::widget::own_window_changed(self.plate.rect);
        }
    }

    /// Where what it shows is laid out on the screen (its window, as it is there): where it goes, while it grows or
    /// shrinks to its height there, what it shows kept in its place meanwhile (see `glide`). Else where it is.
    fn laid(&self) -> RECT {
        match self.glide {
            Some((_, to, _, None)) => to,
            _ => self.plate.rect,
        }
    }

    /// How far down from its page's top what it shows is drawn (DIPs): as far as where it is laid out is from where
    /// the page is now (see `laid`).
    fn shift(&self) -> f32 {
        (self.laid().top - self.plate.rect.top) as f32 / self.scale
    }

    /// How far in it is at `now`, coming in or going (see `came`, `going`), its page `tall` high.
    fn appear(&self, now: Instant) -> Appear {
        let area = (WIDTH, self.plate_tall());
        match self.going {
            Some((since, had)) => Appear::shown(crate::ui::appear::going(had, now.saturating_duration_since(since)), self.toward, area, self.along),
            None => Appear::at(Some(now.saturating_duration_since(self.came)), self.toward, area, self.along),
        }
    }

    /// Glided on to `now` (see `glide`), to be drawn there and its window put there after (see `redraw`): whether it is
    /// on its way still. (With Windows' animation effects off, there at once.)
    fn glide(&mut self, now: Instant) -> bool {
        let Some((from, to, since, _)) = self.glide else { return false };
        let t = now.saturating_duration_since(since).as_secs_f32() / GLIDE.as_secs_f32();
        let along = if crate::ui::motion::reduced() || t >= 1.0 { 1.0 } else { crate::ui::motion::MOVE.at(t) };
        let between = |a: i32, b: i32| a + ((b - a) as f32 * along).round() as i32;
        self.plate.rect = RECT { left: between(from.left, to.left), top: between(from.top, to.top), right: between(from.right, to.right), bottom: between(from.bottom, to.bottom) };
        // (Its last step too: drawn there, what it shows whole.)
        if t >= 1.0 {
            self.glide = None;
        }
        true
    }

    /// Where it glides at once, drawn there, held or a plate opened from it (both placed by where it is: see `hold`,
    /// `open_sub`).
    fn end_glide(&mut self) {
        if let Some((_, to, ..)) = self.glide.take() {
            self.plate.rect = to;
            self.redraw();
        }
    }

    /// How clear what it shows is at `now`: what it shows of the row it glides to comes in over it as content chosen in
    /// place of other does (see `motion::SWAP_IN`), the card itself staying.
    fn content_shown(&self, now: Instant) -> f32 {
        let since = match self.glide {
            Some((.., Some(came))) => now.saturating_duration_since(came),
            _ => return 1.0,
        };
        let long = if crate::ui::motion::reduced() { crate::ui::motion::REDUCED } else { crate::ui::motion::SWAP_IN };
        crate::ui::motion::ENTER.at((since.as_secs_f32() / long.as_secs_f32()).min(1.0))
    }

    /// How tall its page is now (DIPs).
    fn plate_tall(&self) -> f32 {
        (self.plate.rect.bottom - self.plate.rect.top) as f32 / self.scale - 2.0 * self.plate.room
    }

    fn draw(&mut self, shown: &Shown) -> bool {
        let (placed, _) = self.layout(shown);
        let mut hits = Vec::new();
        let now = Instant::now();
        let appear = self.appear(now);
        let content = self.content_shown(now);
        // (Its page as tall as it is now, on its way to its height or there, what it shows laid out where it goes: cut
        // at its page.)
        let (tall, shift) = (self.plate_tall(), self.shift());
        let size = ((self.plate.rect.right - self.plate.rect.left).max(1) as u32, (self.plate.rect.bottom - self.plate.rect.top).max(1) as u32);
        let Some(mut surface) = self.plate.surface.take() else { return false };
        let mut words = std::mem::take(&mut self.plate.words);
        self.plate.drawn += 1;
        let drawn = surface.draw(&self.plate.gfx.clone(), size, self.scale, self.look, self.plate.room, (WIDTH, tall), menu::sheet_radius(self.look, true, tall), &mut words, self.plate.drawn, appear, |_, _| {}, |frame, frosted| {
            if content < 1.0 {
                frame.fade(content);
            }
            let moved = frame.moved(windows_numerics::Matrix3x2::translation(0.0, shift));
            self.paint(frame, shown, &placed, frosted, now, &mut hits);
            drop(moved);
            if content < 1.0 {
                frame.unfade();
            }
        });
        (self.plate.surface, self.plate.words) = (Some(surface), words);
        if let Err(error) = &drawn {
            gfx::failed("calendar card", &self.plate.gfx, Some(error));
        }
        let drawn = drawn.is_ok();
        self.hits = hits;
        // (The field written in on the screen: the input method's words put at its caret.)
        self.due = self.writing.as_ref().map(|(.., from)| *from + BLINK * ((now.duration_since(*from).as_millis() / BLINK.as_millis()) as u32 + 1));
        drawn
    }

    fn draw_sub(&mut self, shown: &Shown) {
        let Some(mut sub) = self.sub.take() else { return };
        let tall = self.sub_height(sub.of);
        let mut hits = Vec::new();
        let first = sub.plate.drawn == 0;
        let appear = sub.appear(Instant::now());
        self.sub_scroll.set(sub.scroll.value(Instant::now()));
        let drawn = sub.plate.draw(self.scale, self.look, (SUB_W, tall), appear, |frame, frosted| self.paint_sub(frame, sub.of, shown, frosted, &mut hits));
        self.sub_hits = hits;
        if drawn && first {
            sub.plate.window.place(sub.plate.rect);
            sub.plate.window.show();
            crate::widget::own_window_changed(sub.plate.rect);
        }
        self.sub = Some(sub);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(&self, frame: &dyn Canvas, shown: &Shown, placed: &[(Area, EditHit)], frosted: bool, now: Instant, hits: &mut Vec<(f32, f32, f32, f32, EditHit)>) {
        let theme = &self.theme;
        let (font, small, title_font) = (self.font(), self.small(), self.title_font());
        let highlight = menu::Colours::new(self.look, frosted).highlight;
        let round = crate::ui::plate::row_round(theme);
        let fixed = shown.fixed.is_some();
        // (Which times are changed, on a switch: see `plate::switch`.)
        let scopes: Vec<(Area, Scope)> = placed.iter().filter_map(|(area, hit)| if let EditHit::Scope(scope) = hit { Some((*area, *scope)) } else { None }).collect();
        if !scopes.is_empty() {
            use crate::ui::plate::{switch, Choice, Drawing, Switch, TRACK_PAD};
            let spans: Vec<Area> = scopes.iter().map(|(area, _)| *area).collect();
            let choices: Vec<Choice<EditHit>> = scopes.iter().map(|(_, scope)| Choice { dimmed: self.repeating.is_some() && *scope == Scope::One, ..Choice::new(EditHit::Scope(*scope), self.scope_said(*scope)) }).collect();
            let chosen = scopes.iter().position(|(_, scope)| *scope == self.scope);
            let by = Drawing { theme, font, highlight, moves: &self.moves, lights: &self.lights, hover: self.hover, now };
            switch(frame, &by, &Switch { key: "scope", track: (PAD, spans[0].1 - TRACK_PAD, WIDTH - 2.0 * PAD, SCOPE), choices: &choices, spans: &spans, chosen, inset: None }, hits);
        }
        // (A field: lit under the pointer, ringed as it is written in, as every field of Glance's is.)
        let ground = |(x, y, w, h): Area, hit: EditHit, writing: bool| {
            let key = if hit == EditHit::Title { "title" } else { "place" };
            let ring = self.moves.each_way(key, if writing { 1.0 } else { 0.0 }, crate::ui::motion::HOVERING, now, false);
            if ring > 0.0 {
                frame.fade(ring);
                crate::ui::view::paint_ground(frame, theme, (x, y, w, h), round, 0.0, 1.0);
                frame.unfade();
            }
            let lit = 0.6 * self.lit(hit) * (1.0 - ring);
            if lit > 0.0 && !fixed {
                frame.fill_rounded(highlight.alpha(lit), x, y, w, h, round);
            }
        };
        let lit = |hit: EditHit| if self.sub.as_ref().is_some_and(|sub| (sub.of == SubOf::Calendars && hit == EditHit::Calendars) || (sub.of == SubOf::Colours && hit == EditHit::Colours)) { 1.0 } else { self.lit(hit) };
        let inner = WIDTH - 2.0 * PAD;
        for &((x, y, w, h), hit) in placed {
            match hit {
                // (Drawn on their switch.)
                EditHit::Scope(_) => {}
                EditHit::Title => {
                    let writing = self.writing.as_ref().filter(|(writes, ..)| *writes == Writes::Title);
                    ground((x, y, w, h), hit, writing.is_some());
                    let untitled = self.pick("（无标题）", "(No title)");
                    let lines = self.title_lines(shown);
                    if lines.len() > 1 {
                        for (n, line) in lines.iter().enumerate() {
                            frame.text(&fitted(frame, line, title_font, w - 2.0 * INSET), title_font, theme.text, x + INSET, frame.line_in(title_font, y + n as f32 * TITLE_LINE, TITLE), w - 2.0 * INSET + 1.0, Align::Start);
                        }
                        continue;
                    }
                    self.paint_field(frame, writing.map(|(_, typing, from)| (typing, *from)), &shown.title, untitled, title_font, (x + INSET, y, w - 2.0 * INSET, h), now);
                    if !fixed {
                        hits.push((x, y, w, h, hit));
                    }
                }
                EditHit::When => {
                    let lit = if crate::ui::pick::up_for(self.plate.window.hwnd) && self.repeating.is_none() { 1.0 } else { lit(hit) };
                    if !fixed && lit > 0.0 {
                        frame.fill_rounded(highlight.alpha(lit), x, y, w, h, round);
                    }
                    let lines = self.when_lines(shown);
                    self.paint_row(frame, (x, y, w, ROW), Some(Icon::Clock), None, &lines[0]);
                    for (n, line) in lines.iter().enumerate().skip(1) {
                        // (Under the first line's words, past its icon.)
                        self.paint_row(frame, (x + ICON + 10.0, y + n as f32 * LINE, w - ICON - 10.0, ROW), None, None, line);
                    }
                    if !fixed {
                        hits.push((x, y, w, h, hit));
                    }
                }
                EditHit::Repeat => {
                    let lit = if self.repeating.is_some() { 1.0 } else { lit(hit) };
                    if !fixed && lit > 0.0 {
                        frame.fill_rounded(highlight.alpha(lit), x, y, w, h, round);
                    }
                    let (said, ends) = &shown.repeat;
                    self.paint_words(frame, (x, y, w, ROW), Some(Icon::Repeat), None, said, if shown.repeats { theme.text } else { theme.text3 });
                    if let Some(ends) = ends {
                        self.paint_words(frame, (x + ICON + 10.0, y + LINE, w - ICON - 10.0, ROW), None, None, ends, theme.text2);
                    }
                    if !fixed {
                        hits.push((x, y, w, h, hit));
                    }
                }
                EditHit::Calendars => {
                    if lit(hit) > 0.0 {
                        frame.fill_rounded(highlight.alpha(lit(hit)), x, y, w, h, round);
                    }
                    self.paint_row(frame, (x, y, w, h), None, Some(colour_named(shown.colour, shown.calendar_colour, self.zh()).0), &shown.calendar);
                    hits.push((x, y, w, h, hit));
                }
                EditHit::Colours => {
                    if lit(hit) > 0.0 {
                        frame.fill_rounded(highlight.alpha(lit(hit)), x, y, w, h, round);
                    }
                    // (Its colour is the square before its calendar's name, as on the card resting on its row.)
                    let centre = Point { x: x + w / 2.0, y: y + h / 2.0 };
                    frame.zoomed(centre.x, centre.y, self.lights.pressed(&hit), &mut || frame.icon(Icon::Palette, centre, ICON, theme.text2.mix(theme.text, lit(hit))));
                    hits.push((x, y, w, h, hit));
                }
                EditHit::Place => {
                    let writing = self.writing.as_ref().filter(|(writes, ..)| *writes == Writes::Place);
                    ground((x, y, w, h), hit, writing.is_some());
                    frame.icon(Icon::MapPin, Point { x: x + INSET + ICON / 2.0, y: y + h / 2.0 }, ICON, theme.text2);
                    self.paint_field(frame, writing.map(|(_, typing, from)| (typing, *from)), &shown.place, self.pick("添加地点", "Add a place"), font, (x + WORDS, y, w - WORDS - INSET, h), now);
                    hits.push((x, y, w, h, hit));
                }
                EditHit::Delete => {
                    frame.fill(theme.rule, x, y, w, 1.0);
                    let label = self.pick("删除日程", "Delete event");
                    let wide = frame.measure(label, font) + 16.0;
                    let (bx, by, bh) = (x + w - wide, y + 8.0, h - 12.0);
                    frame.zoomed(bx + wide / 2.0, by + bh / 2.0, self.lights.pressed(&hit), &mut || {
                        if lit(hit) > 0.0 {
                            frame.fill_rounded(highlight.alpha(lit(hit)), bx, by, wide, bh, theme.plate_round(bh));
                        }
                        frame.text(label, font, theme.signal, bx + 8.0, frame.line_in(font, by, bh), wide, Align::Start);
                    });
                    hits.push((bx, by, wide, bh, hit));
                }
                EditHit::Join => {
                    // (As the lane's join button is.)
                    let label = self.pick("加入会议", "Join meeting");
                    let bold = Font { weight: 600.0, ..font };
                    let wide = frame.measure(label, bold) + 40.0;
                    let (bx, by, bh) = (x + w - wide, y + 8.0, h - 12.0);
                    let (fill, ink) = crate::ui::view::calendar::tinted(theme, lit(hit));
                    frame.zoomed(bx + wide / 2.0, by + bh / 2.0, self.lights.pressed(&hit), &mut || {
                        frame.fill_rounded(fill, bx, by, wide, bh, bh / 2.0);
                        frame.icon(Icon::Video, Point { x: bx + 17.0, y: by + bh / 2.0 }, 14.0, ink);
                        frame.text(label, bold, ink, bx + 30.0, frame.line_in(bold, by, bh), wide - 30.0, Align::Start);
                    });
                    hits.push((bx, by, wide, bh, hit));
                }
                EditHit::Calendar(_) | EditHit::Closed(_) | EditHit::Colour(_) => {}
            }
        }
        // Its meeting, where it has one, under where it is (shown, not changed here).
        if !fixed {
            if let (Some(meeting), Some(&((x, y, w, _), _))) = (&shown.meeting, placed.iter().find(|(_, hit)| *hit == EditHit::Place)) {
                self.paint_row(frame, (x, y + ROW, w, ROW), Some(Icon::Video), None, meeting.service.name(self.zh()));
            }
        }
        // A card it cannot change: its place, its meeting, its calendar, and why, under its time and how it repeats.
        if fixed {
            let Some(&((x, mut y, w, h), _)) = placed.iter().rfind(|(_, hit)| matches!(hit, EditHit::When | EditHit::Repeat)) else { return };
            y += h;
            if !shown.place.is_empty() {
                for (n, line) in self.place_lines(shown).iter().enumerate() {
                    let left = if n == 0 { 0.0 } else { ICON + 10.0 };
                    self.paint_row(frame, (x + left, y + n as f32 * LINE, w - left, ROW), (n == 0).then_some(Icon::MapPin), None, line);
                }
                y += ROW + (self.place_lines(shown).len() as f32 - 1.0) * LINE;
            }
            if let Some(meeting) = &shown.meeting {
                self.paint_row(frame, (x, y, w, ROW), Some(Icon::Video), None, meeting.service.name(self.zh()));
                y += ROW;
            }
            self.paint_row(frame, (x, y, w, ROW), None, Some(shown.calendar_colour), &shown.calendar);
            y += ROW;
            for line in self.note_lines(shown) {
                frame.text(&line, small, theme.text3, x + INSET, frame.line_in(small, y, 18.0), inner, Align::Start);
                y += 18.0;
            }
        }
    }

    /// How lit `hit` is (0 to 1): its hover's ground coming up as the pointer is on it, going as it leaves.
    fn lit(&self, hit: EditHit) -> f32 {
        self.lights.lit(&hit, self.hover == Some(hit))
    }

    /// A row: its icon, or a colour's square in its place (or both, the square after the icon), its words.
    fn paint_row(&self, frame: &dyn Canvas, at: Area, icon: Option<Icon>, square: Option<u32>, words: &str) {
        self.paint_words(frame, at, icon, square, words, self.theme.text);
    }

    /// The same, its words in `ink`.
    fn paint_words(&self, frame: &dyn Canvas, (x, y, w, h): Area, icon: Option<Icon>, square: Option<u32>, words: &str, ink: Color) {
        let theme = &self.theme;
        let font = self.font();
        let middle = y + h / 2.0;
        let mut at = x + INSET;
        if let Some(icon) = icon {
            frame.icon(icon, Point { x: at + ICON / 2.0, y: middle }, ICON, theme.text2);
            at += ICON + 10.0;
        }
        if let Some(colour) = square {
            frame.fill_rounded(Color::hex(colour, 1.0), at + (if icon.is_some() { 0.0 } else { 3.0 }), middle - 4.5, 9.0, 9.0, 3.0);
            at += if icon.is_some() { 9.0 + 9.0 } else { ICON + 10.0 };
        }
        let room = x + w - INSET - at;
        frame.text(&fitted(frame, words, font, room), font, ink, at, frame.line_in(font, y, h), room + 1.0, Align::Start);
    }

    /// A field's words: as written in (its selection, its caret as it blinks), else as it is (`hint` where it is empty).
    #[allow(clippy::too_many_arguments)]
    fn paint_field(&self, frame: &dyn Canvas, writing: Option<(&Typing, Instant)>, text: &str, hint: &str, font: Font, (x, y, w, h): Area, now: Instant) {
        let theme = &self.theme;
        let line = frame.line_in(font, y, h);
        let Some((typing, from)) = writing else {
            if text.is_empty() {
                frame.text(&fitted(frame, hint, font, w), font, theme.text3, x, line, w + 1.0, Align::Start);
            } else {
                frame.text(&fitted(frame, text, font, w), font, theme.text, x, line, w + 1.0, Align::Start);
            }
            return;
        };
        let written = typing.string();
        let before = |at: usize| frame.measure(&String::from_utf16_lossy(&typing.text[..at]), font);
        // (Moved along so the caret shows, where the words are wider than the field.)
        let caret = before(typing.caret);
        let shift = (caret - w + 2.0).max(0.0);
        self.along_field.set(shift);
        frame.clip(x, y, w, h);
        let selection = typing.selection();
        if !selection.is_empty() {
            let (from_x, to_x) = (before(selection.start), before(selection.end));
            frame.fill(crate::ui::view::todo::mark(theme).0.alpha(0.3), x + from_x - shift, y + 7.0, to_x - from_x, h - 14.0);
        }
        if written.is_empty() {
            frame.text(hint, font, theme.text3, x, line, w + 1.0, Align::Start);
        } else {
            frame.text(&written, font, theme.text, x - shift, line, caret.max(frame.measure(&written, font)) + 2.0, Align::Start);
        }
        let blinks = now.duration_since(from).as_millis() / BLINK.as_millis();
        if blinks % 2 == 0 {
            frame.fill(theme.text, x + caret - shift, y + 8.0, 1.2, h - 16.0);
        }
        frame.unclip();
        // (Its caret on the screen: the input method's words put there.)
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let room = self.plate.room;
        crate::ui::typing::place_ime(self.plate.window.hwnd, POINT { x: px(room + x + caret - shift), y: px(room + y + 8.0) }, px(h - 16.0), "Microsoft YaHei UI", px(font.size));
    }

    fn paint_sub(&self, frame: &dyn Canvas, of: SubOf, shown: &Shown, frosted: bool, hits: &mut Vec<(f32, f32, f32, f32, EditHit)>) {
        let theme = &self.theme;
        let font = self.font();
        let small = self.small();
        let highlight = menu::Colours::new(self.look, frosted).highlight;
        // (Within its own corners, all round.)
        let round = (menu::sheet_radius(self.look, true, self.sub_height(of)) - SUB_PAD).max(2.0);
        match of {
            SubOf::Calendars => {
                let snapshot = store::snapshot();
                let scroll = self.sub_scroll.get();
                let room = snapshot.calendars.len().min(SUB_MOST) as f32 * SUB_ROW;
                let most = self.sub_most(of);
                frame.clip(0.0, SUB_PAD, SUB_W, room);
                for (n, calendar) in snapshot.calendars.iter().enumerate() {
                    let (x, y, w, h) = (SUB_PAD, SUB_PAD + n as f32 * SUB_ROW - scroll, SUB_W - 2.0 * SUB_PAD, SUB_ROW);
                    if y + h <= SUB_PAD || y >= SUB_PAD + room {
                        continue;
                    }
                    // (Pressed where it shows.)
                    let shows = (x, y.max(SUB_PAD), w, (y + h).min(SUB_PAD + room) - y.max(SUB_PAD));
                    let current = calendar.key == self.of.calendar;
                    // (Another, where the event may be moved there: see `store::movable`.)
                    let movable = store::movable(&snapshot, &self.of.calendar, &self.of.uid, &calendar.key);
                    let open = current || movable.is_ok();
                    let why = movable.err().and_then(|why| why.said(self.lang)).filter(|_| !current);
                    let hit = EditHit::Calendar(n);
                    if open && self.lit(hit) > 0.0 {
                        frame.fill_rounded(highlight.alpha(self.lit(hit)), x, y, w, h, round);
                    }
                    let fade = if open { 1.0 } else { 0.45 };
                    frame.fill_rounded(Color::hex(calendar.colour, fade), x + 10.0, y + h / 2.0 - 4.5, 9.0, 9.0, 3.0);
                    let said = match calendar.kind {
                        _ if !calendar.writable => Some(self.pick("只能查看", "Read-only")),
                        Kind::Google => Some("Google"),
                        Kind::Outlook => Some("Outlook"),
                        _ => None,
                    };
                    let said_w = said.map_or(0.0, |said| frame.measure(said, small) + 8.0);
                    let room = w - 29.0 - said_w - 26.0;
                    frame.text(&fitted(frame, &calendar.name, font, room), font, theme.text.alpha(fade), x + 29.0, frame.line_in(font, y, h), room + 1.0, Align::Start);
                    if let Some(said) = said {
                        frame.text(said, small, theme.text3.alpha(fade), x + w - 26.0 - said_w + 8.0, frame.line_in(small, y, h), said_w, Align::Start);
                    }
                    if current {
                        frame.icon(Icon::Check, Point { x: x + w - 14.0, y: y + h / 2.0 }, 14.0, theme.text);
                    }
                    if open {
                        hits.push((shows.0, shows.1, shows.2, shows.3, hit));
                    } else if why.is_some() {
                        hits.push((shows.0, shows.1, shows.2, shows.3, EditHit::Closed(n)));
                    }
                }
                frame.unclip();
                // (How much of it shows, and where.)
                if most > 0.0 {
                    let tall = (room * room / (room + most)).max(24.0);
                    frame.fill_rounded(theme.text.alpha(0.3), SUB_W - 5.0, SUB_PAD + (room - tall) * scroll / most, 3.0, tall, 1.5);
                }
            }
            SubOf::Colours => {
                let options = colour_options();
                let across = ACROSS;
                let grid = across as f32 * SWATCH + (across - 1) as f32 * SWATCH_GAP;
                let left = (SUB_W - grid) / 2.0;
                for (n, option) in options.iter().enumerate() {
                    let (x, y) = (left + (n % across) as f32 * (SWATCH + SWATCH_GAP), SUB_PAD + (n / across) as f32 * (SWATCH + SWATCH_GAP));
                    let hit = EditHit::Colour(*option);
                    let chosen = shown.colour == *option;
                    if chosen {
                        frame.fill_rounded(theme.hover, x, y, SWATCH, SWATCH, 9.0);
                        frame.stroke_rounded(Fill::Solid(theme.text3), x, y, SWATCH, SWATCH, 9.0, 1.0);
                    } else if self.lit(hit) > 0.0 {
                        frame.fill_rounded(highlight.alpha(self.lit(hit)), x, y, SWATCH, SWATCH, 9.0);
                    }
                    let grow = self.lit(hit);
                    let colour = option.and_then(store::colour_of).unwrap_or(shown.calendar_colour);
                    let (sx, sy, size) = (x + 5.0 - grow, y + 5.0 - grow, 16.0 + 2.0 * grow);
                    frame.fill_rounded(Color::hex(colour, 1.0), sx, sy, size, size, 5.0);
                    // (Its calendar's: ringed, as it is no colour of its own.)
                    if option.is_none() {
                        frame.stroke_rounded(Fill::Solid(theme.text2), sx - 2.0, sy - 2.0, size + 4.0, size + 4.0, 6.5, 1.0);
                    }
                    hits.push((x, y, SWATCH, SWATCH, hit));
                }
                let named = self.pointed.unwrap_or(shown.colour);
                let (_, name) = colour_named(named, shown.calendar_colour, self.zh());
                let y = SUB_PAD + 2.0 * SWATCH + SWATCH_GAP;
                frame.text(&name, small, theme.text3, left + 2.0, frame.line_in(small, y, SWATCH_NAME), grid, Align::Start);
            }
        }
    }
}

/// The colours an event may have, as its plate lists them, `ACROSS` in a line: its calendar's (none), then its own.
const ACROSS: usize = 6;

fn colour_options() -> Vec<Option<u8>> {
    std::iter::once(None).chain(COLOURS.iter().map(|c| Some(c.0))).collect()
}

/// The pointer's shape over `hit` on a card: a text's over what is written in, a hand over what is pressed, else the
/// arrow (a calendar the event cannot go to among those).
fn shape_over(hit: Option<EditHit>) -> windows::core::PCWSTR {
    use windows::Win32::UI::WindowsAndMessaging::{IDC_ARROW, IDC_HAND, IDC_IBEAM};
    match hit {
        Some(EditHit::Title | EditHit::Place) => IDC_IBEAM,
        None | Some(EditHit::Closed(_)) => IDC_ARROW,
        Some(_) => IDC_HAND,
    }
}

/// A colour of an event (none: its calendar's, `calendar`) and its name.
fn colour_named(colour: Option<u8>, calendar: u32, zh: bool) -> (u32, String) {
    match colour.and_then(|id| COLOURS.iter().find(|c| c.0 == id)) {
        Some(&(_, rgb, chinese, english)) => (rgb, if zh { chinese } else { english }.to_string()),
        None => (calendar, if zh { "跟随日历" } else { "Calendar color" }.to_string()),
    }
}

/// The day `slot` is on, on this PC's clock.
fn slot_day(slot: Slot) -> Day {
    use crate::calendar::{values, zone};
    match slot {
        Slot::Day(day) => day,
        Slot::Instant(utc) => values::day_of(zone::wall_of(zone::windows_zones::this_pc().as_ref(), utc)),
        Slot::Floating(wall) => values::day_of(wall),
    }
}

/// The slot of a time that was `from` and is now `to`, moved with it: on as many days as its start moved, at the time of
/// day it starts at now, a slot of the kind its new time is told in (a day's, an instant's, a wall clock's).
fn moved_slot(slot: Slot, from: When, to: When) -> Slot {
    use crate::calendar::{values, zone};
    let here = zone::windows_zones::this_pc();
    let here = here.as_ref();
    let wall = |when: When| match when {
        When::Days { first, .. } => values::wall(first, 0),
        When::Timed { start, .. } => zone::wall_of(here, start),
        When::Floating { start, .. } => start,
    };
    let slot_day = slot_day(slot);
    let (was, now) = (wall(from), wall(to));
    let day = slot_day.plus(values::day_of(now).number() - values::day_of(was).number());
    let at = values::wall(day, values::seconds_of(now));
    match to {
        When::Days { .. } => Slot::Day(day),
        When::Timed { .. } => Slot::Instant(zone::instant(here, at)),
        When::Floating { .. } => Slot::Floating(at),
    }
}

/// `text` in lines no wider than `width`, broken between characters (a word of Latin letters kept whole where it fits
/// on a line), a line broken after its last comma or full stop where that is in its latter half (no word or two left
/// alone on the next).
pub(crate) fn wrapped(gfx: &gfx::Gfx, text: &str, font: Font, width: f32) -> Vec<String> {
    let pause = |c: char| matches!(c, '，' | '。' | '、' | ',' | '.');
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_inclusive(|c: char| !c.is_ascii_alphanumeric()) {
        let tried = format!("{line}{word}");
        if gfx.measure(tried.trim_end(), font) <= width || line.is_empty() {
            line = tried;
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let at = chars.iter().rposition(|c| pause(*c)).filter(|at| *at + 1 >= chars.len() / 2 && *at + 1 < chars.len());
        match at {
            Some(at) => {
                lines.push(chars[..=at].iter().collect::<String>().trim_end().to_string());
                line = chars[at + 1..].iter().collect::<String>().trim_start().to_string() + word;
            }
            None => {
                lines.push(line.trim_end().to_string());
                line = word.to_string();
            }
        }
    }
    if !line.is_empty() {
        lines.push(line.trim_end().to_string());
    }
    lines
}

/// A message for the card's window while a field on it takes the keys (see `ui::keys::Answer`): Enter keeps what is
/// written (told as `keys::LEFT`), Esc is not its (the keys given back leave it as it was), the rest write in it.
fn answer(hwnd: HWND, message: u32, wparam: WPARAM, _: LPARAM) -> Option<Option<LRESULT>> {
    match message {
        WM_KEYDOWN => {
            let key = VIRTUAL_KEY(wparam.0 as u16);
            if key == VK_ESCAPE {
                return None;
            }
            if key == VK_RETURN {
                let _ = unsafe { PostMessageW(Some(hwnd), crate::ui::keys::LEFT, WPARAM(2), LPARAM(0)) };
                return Some(Some(LRESULT(0)));
            }
            // (Between its title and its place.)
            if key == VK_TAB {
                let _ = unsafe { PostMessageW(Some(hwnd), OTHER_FIELD, WPARAM(0), LPARAM(0)) };
                return Some(Some(LRESULT(0)));
            }
            crate::ui::typing::key(hwnd, key, Held::now(), &mut |change| typed(|typing| change(typing)));
            Some(Some(LRESULT(0)))
        }
        WM_CHAR => {
            let unit = wparam.0 as u16;
            if unit >= 0x20 && unit != 0x7F {
                typed(|typing| typing.put(&[unit]));
            }
            Some(Some(LRESULT(0)))
        }
        WM_KEYUP => Some(Some(LRESULT(0))),
        // (Where its caret is: placed as the field is drawn, see `paint_field`.)
        WM_IME_STARTCOMPOSITION => Some(None),
        _ => None,
    }
}

/// `change` made to what is written in the card's field, its caret shown at once.
fn typed(change: impl FnOnce(&mut Typing)) {
    CARD.with_borrow_mut(|card| {
        if let Some((_, typing, from)) = card.as_mut().and_then(|card| card.writing.as_mut()) {
            change(typing);
            *from = Instant::now();
        }
    });
}

#[cfg(test)]
impl Card {
    /// A card of `of` as it would show, its window made but never shown (for its pictures).
    fn pictured(of: Of, look: Look, lang: Lang) -> Card {
        let at = RECT { left: 0, top: 0, right: 100, bottom: 100 };
        Card {
            plate: Plate::new(at, look, true).unwrap(),
            theme: Theme::new(look.skin.unwrap_or(Skin::Fluent), look.dark),
            look,
            lang,
            scale: 2.0,
            work: at,
            owner: 0,
            row: at,
            held: true,
            title_y: 0.0,
            way: Default::default(),
            of,
            scope: Scope::One,
            writing: None,
            along_field: Default::default(),
            twice: false,
            clicks: Default::default(),
            sub: None,
            pointed: None,
            hover: None,
            pressed: None,
            lights: Default::default(),
            lighting: false,
            hits: Vec::new(),
            sub_scroll: Default::default(),
            moves: Default::default(),
            sub_hits: Vec::new(),
            due: None,
            before: HWND::default(),
            grid: Default::default(),
            picking: None,
            repeating: None,
            // (In place, shown whole.)
            came: Instant::now().checked_sub(crate::ui::appear::IN).unwrap_or_else(Instant::now),
            toward: Toward::Left,
            along: 0.0,
            going: None,
            glide: None,
            put: RECT::default(),
        }
    }
}

#[cfg(test)]
mod with_its_picker {
    use super::*;
    use crate::calendar::{ics, values, zone};

    /// Over what is written in, a text's pointer, over what is pressed, a hand, else the arrow.
    #[test]
    fn the_pointer_has_the_shape_of_what_it_is_on() {
        use windows::Win32::UI::WindowsAndMessaging::{IDC_ARROW, IDC_HAND, IDC_IBEAM};
        assert_eq!(shape_over(Some(EditHit::Delete)), IDC_HAND);
        assert_eq!(shape_over(Some(EditHit::Title)), IDC_IBEAM);
        assert_eq!(shape_over(Some(EditHit::Closed(0))), IDC_ARROW);
        assert_eq!(shape_over(None), IDC_ARROW);
    }

    /// Its time chosen on the picker opened from it shows on the card as it is chosen, and is put back by Esc: the card,
    /// drawn as it is told, asks whether its picker is up, which it could not be asked while it told.
    #[test]
    fn a_time_chosen_shows_on_the_card() {
        let _pretending = crate::pretending();
        let gfx = gfx::held().unwrap();
        let day = Day::of(2026, 12, 25).unwrap();
        let name = zone::windows_zones::this_pc_name();
        let here = zone::windows_zones::this_pc();
        let own = ics::read(format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:one\r\nSUMMARY:one\r\nDTSTART;TZID={name}:20261225T160000\r\nDTEND;TZID={name}:20261225T170000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n").as_bytes()).unwrap().remove(0);
        store::pretend(vec![store::Calendar::of(store::LOCAL, "own", store::ACCENT, Kind::Local, true, &own, store::State::Ready)]);
        let at = |hour: i64| zone::instant(here.as_ref(), values::wall(day, hour * 3600));
        let when = When::Timed { start: at(16), end: at(17) };
        let look = Look { skin: Some(Skin::Paper), dark: false, frost: 1.0, zoom: 1.0 };
        let mut card = Card::pictured(Of { calendar: store::LOCAL.into(), uid: "one".into(), slot: Slot::Instant(at(16)), when }, look, Lang::Zh);
        card.work = RECT { left: 0, top: 0, right: 1920, bottom: 1200 };
        card.plate.rect = RECT { left: 0, top: 0, right: 800, bottom: 800 };
        assert!(card.shown().is_some() && card.redraw());
        let owner = card.plate.window.hwnd;
        CARD.with_borrow_mut(|kept| *kept = Some(card));
        let picker = crate::ui::pick::pretend_event((*gfx).clone(), owner, when, look);
        let key = |key: VIRTUAL_KEY| crate::ui::pick::handle(&MSG { hwnd: picker, message: WM_KEYDOWN, wParam: WPARAM(key.0 as usize), ..Default::default() });
        key(VK_RIGHT);
        let picking = || CARD.with_borrow(|card| card.as_ref().unwrap().picking);
        assert!(matches!(picking(), Some(When::Timed { start, .. }) if start == at(16) + 86_400), "{:?}", picking());
        assert!(matches!(key(VK_ESCAPE), crate::ui::pick::Handled::Done { asked: true }));
        assert_eq!(picking(), None);
        crate::ui::pick::close(false);
        while crate::ui::plate::going_on(Instant::now()) {}
        CARD.with_borrow_mut(Option::take);
        store::pretend(Vec::new());
    }
}

#[cfg(all(test, feature = "studio"))]
mod tests {
    use super::*;
    use crate::calendar::{ics, store, values, zone};

    /// The card of an event of this PC's calendar that repeats (its title written in, then its colours' plate open), and
    /// of a subscription's meeting, in each skin, light and dark, in Chinese and English (in `target/calendar`).
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_the_card() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let out = std::path::PathBuf::from(format!("{}/target/calendar", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let today = crate::todo::Day::today();
        let date = format!("{:04}{:02}{:02}", today.year, today.month, today.day);
        let after = today.plus(2);
        let later = format!("{:04}{:02}{:02}", after.year, after.month, after.day);
        let name = zone::windows_zones::this_pc_name();
        let here = zone::windows_zones::this_pc();
        let read = |events: String| ics::read(format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n").as_bytes()).unwrap().remove(0);
        let own = read(format!("BEGIN:VEVENT\r\nUID:game\r\nSUMMARY:羽毛球\r\nLOCATION:体育馆 2 号场\r\nDTSTART;TZID={name}:{date}T193000\r\nDTEND;TZID={name}:{date}T210000\r\nRRULE:FREQ=WEEKLY\r\nX-GLANCE-COLOR:6\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:fair\r\nSUMMARY:学术会议\r\nDTSTART;TZID={name}:{date}T090000\r\nDTEND;TZID={name}:{later}T180000\r\nEND:VEVENT\r\n"));
        let class = read(format!("BEGIN:VEVENT\r\nUID:class\r\nSUMMARY:操作系统\r\nLOCATION:教学楼 A 302\r\nDESCRIPTION:https://meeting.tencent.com/dm/AbCdEf\r\nDTSTART;TZID={name}:{date}T080000\r\nDTEND;TZID={name}:{date}T093500\r\nEND:VEVENT\r\n"));
        store::pretend(vec![
            store::Calendar::of(store::LOCAL, "本机日历", store::ACCENT, Kind::Local, true, &own, store::State::Ready),
            store::Calendar::of("class", "课表", 0x79d7a6, Kind::Subscription, false, &class, store::State::Ready),
        ]);
        let at = |hours: i64, minutes: i64| zone::instant(here.as_ref(), values::wall(today, hours * 3600 + minutes * 60));
        let game = Of { calendar: store::LOCAL.into(), uid: "game".into(), slot: Slot::Instant(at(19, 30)), when: When::Timed { start: at(19, 30), end: at(21, 0) } };
        let fair = Of { calendar: store::LOCAL.into(), uid: "fair".into(), slot: Slot::Instant(at(9, 0)), when: When::Timed { start: at(9, 0), end: zone::instant(here.as_ref(), values::wall(after, 18 * 3600)) } };
        let lesson = Of { calendar: "class".into(), uid: "class".into(), slot: Slot::Instant(at(8, 0)), when: When::Timed { start: at(8, 0), end: at(9, 35) } };
        let gfx = gfx::held().unwrap();
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            for dark in [true, false] {
                for lang in [Lang::Zh, Lang::En] {
                    let look = Look { skin: Some(skin), dark, frost: 1.0, zoom: 1.0 };
                    for (picture, of, writes, sub) in [("own", &game, false, None), ("writing", &game, true, None), ("colours", &game, false, Some(SubOf::Colours)), ("calendars", &game, false, Some(SubOf::Calendars)), ("subscribed", &lesson, false, None), ("days", &fair, false, None)] {
                        let mut card = Card::pictured(of.clone(), look, lang);
                        let shown = card.shown().unwrap();
                        if writes {
                            let mut typing = Typing::most(MOST);
                            typing.put(&"羽毛球（双打）".encode_utf16().collect::<Vec<_>>());
                            card.writing = Some((Writes::Title, typing, Instant::now()));
                        }
                        let (placed, tall) = card.layout(&shown);
                        let sheet = menu::Colours::new(look, false).sheet;
                        let scale = 2.0;
                        // The card, and the plate under its row beside it.
                        let sub_tall = sub.map_or(0.0, |of| card.sub_height(of));
                        let (w, h) = (WIDTH + if sub.is_some() { SUB_W + 20.0 } else { 0.0 }, tall.max(sub_tall));
                        let pixels = gfx
                            .draw_offscreen(((w * scale) as u32, (h * scale) as u32), scale, |frame| {
                                frame.fill_rounded(sheet, 0.0, 0.0, WIDTH, tall, 16.0);
                                card.paint(frame, &shown, &placed, false, Instant::now(), &mut Vec::new());
                                if let Some(of) = sub {
                                    let x = WIDTH + 20.0;
                                    frame.fill_rounded(sheet, x, 0.0, SUB_W, sub_tall, 16.0);
                                    frame.within(windows_numerics::Matrix3x2::translation(x, 0.0), |frame| card.paint_sub(frame, of, &shown, false, &mut Vec::new()));
                                }
                            })
                            .unwrap();
                        let file = format!("card-{skin:?}-{}-{}-{picture}.png", if dark { "dark" } else { "light" }, if lang == Lang::Zh { "zh" } else { "en" });
                        crate::studio::save_png(&out.join(file), (w * scale) as u32, (h * scale) as u32, &pixels).unwrap();
                        card.plate.window.destroy();
                    }
                }
            }
        }
    }

    /// Every place on the card of an event of one's own, a repeating one, answers the pointer: each is among what
    /// it was drawn to be pressed (as the choice of this event or all of them was not).
    #[test]
    fn every_place_answers_the_pointer() {
        let _pretending = crate::pretending();
        let today = crate::todo::Day::today();
        let date = format!("{:04}{:02}{:02}", today.year, today.month, today.day);
        let name = zone::windows_zones::this_pc_name();
        let here = zone::windows_zones::this_pc();
        let own = ics::read(format!("BEGIN:VCALENDAR
VERSION:2.0
BEGIN:VEVENT
UID:game
SUMMARY:羽毛球
DTSTART;TZID={name}:{date}T193000
DTEND;TZID={name}:{date}T210000
RRULE:FREQ=WEEKLY
END:VEVENT
END:VCALENDAR
").as_bytes()).unwrap().remove(0);
        store::pretend(vec![store::Calendar::of(store::LOCAL, "本机日历", store::ACCENT, Kind::Local, true, &own, store::State::Ready)]);
        let at = zone::instant(here.as_ref(), values::wall(today, 19 * 3600 + 30 * 60));
        let end = zone::instant(here.as_ref(), values::wall(today, 21 * 3600));
        let of = Of { calendar: store::LOCAL.into(), uid: "game".into(), slot: Slot::Instant(at), when: When::Timed { start: at, end } };
        let look = Look { skin: Some(Skin::Fluent), dark: false, frost: 1.0, zoom: 1.0 };
        let card = Card::pictured(of, look, Lang::Zh);
        let shown = card.shown().unwrap();
        let (placed, tall) = card.layout(&shown);
        let mut hits = Vec::new();
        gfx::held().unwrap().draw_offscreen(((WIDTH * 2.0) as u32, (tall * 2.0) as u32), 2.0, |frame| card.paint(frame, &shown, &placed, false, Instant::now(), &mut hits)).unwrap();
        for (_, hit) in placed.iter().filter(|(_, hit)| !matches!(hit, EditHit::Calendar(_) | EditHit::Closed(_) | EditHit::Colour(_))) {
            assert!(hits.iter().any(|one| one.4 == *hit), "{hit:?} drawn, not to be pressed");
        }
        card.plate.window.destroy();
    }
}

#[cfg(test)]
mod choosing {
    use super::*;
    use crate::calendar::repeat::Repeat;
    use crate::calendar::{ics, values, zone};

    /// How the event of a card repeats, chosen on its plate: seen as it would be, nothing made of it till the plate is
    /// put away, the card on a time of it all the while. Put back, all is as it was. Made, the event is two from the
    /// time the card was opened on, the card is of the later one, and what was lost of single times may be put back.
    #[test]
    fn how_it_repeats_is_seen_as_it_is_chosen_and_made_as_it_is_done() {
        use crate::calendar::repeat::Unit;
        let _pretending = crate::pretending();
        let _gfx = gfx::held().unwrap();
        let name = zone::windows_zones::this_pc_name();
        let here = zone::windows_zones::this_pc();
        let first = crate::todo::Day::of(2027, 2, 3).unwrap();
        let day = |n: i64| first.plus(7 * n);
        let written = |n: i64, h: u32| format!("{:04}{:02}{:02}T{h:02}0000", day(n).year, day(n).month, day(n).day);
        let events = ics::read(
            format!(
                "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:flow\r\nSUMMARY:Swim\r\nDTSTART;TZID={name}:{}\r\nDTEND;TZID={name}:{}\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\n\
                 BEGIN:VEVENT\r\nUID:flow\r\nRECURRENCE-ID;TZID={name}:{}\r\nSUMMARY:Race\r\nDTSTART;TZID={name}:{}\r\nDTEND;TZID={name}:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
                written(0, 19), written(0, 20), written(3, 19), written(3, 19), written(3, 20)
            )
            .as_bytes(),
        )
        .unwrap()
        .remove(0)
        .components;
        store::change_local(std::sync::Arc::new(move |calendar| calendar.components.extend(events.clone())));
        let at = |n: i64| {
            let start = zone::instant(here.as_ref(), values::wall(day(n), 19 * 3600));
            (Slot::Instant(start), When::Timed { start, end: start + 3600 })
        };
        let of = Of { calendar: store::LOCAL.into(), uid: "flow".into(), slot: at(2).0, when: at(2).1 };
        let titles = |snapshot: &store::Snapshot, n: i64| -> Vec<String> { store::project(snapshot, day(n), day(n).plus(1), here.as_ref()).days[0].iter().map(|one| one.occurrence.title.clone()).collect() };
        let look = Look { skin: Some(Skin::Fluent), dark: false, frost: 1.0, zoom: 1.0 };
        let mut card = Card::pictured(of.clone(), look, Lang::Zh);
        crate::ui::view::calendar::choose(day(2));
        assert_eq!(card.shown().unwrap().repeat, ("每周三".to_string(), None));
        assert!(card.shown().unwrap().splits);
        // Every other week from the third on: the fourth, which is its own, is gone.
        let two = Repeat { every: 2, ..Repeat::every(Unit::Week, day(2), false) };
        (card.repeating, card.scope) = (Some((of.clone(), Scope::One)), Scope::Later);
        let asked = card.asked().unwrap();
        assert_eq!((asked.first, asked.shown, asked.repeat, asked.custom), (day(2), day(2), Some(Repeat::every(Unit::Week, day(2), false)), false));
        card.set_repeating(Some(Some(two)));
        let (seen, made) = (store::seen(), store::snapshot());
        assert!(titles(&seen, 3).is_empty() && titles(&seen, 1) == ["Swim"] && titles(&seen, 4) == ["Swim"]);
        assert_eq!(titles(&made, 3), ["Race"], "nothing made of it");
        assert_ne!(seen.generation, made.generation);
        assert_eq!(card.shown().unwrap().repeat.0, "每 2 周的周三");
        // On a day it no longer comes on: the card goes to the next it does, and the calendar with it.
        card.set_repeating(Some(Some(Repeat { weekdays: [false, false, false, false, true, false, false], ..two })));
        assert_eq!(slot_day(card.of.slot), day(2).plus(2));
        assert_eq!(crate::ui::view::calendar::shown().1, day(2).plus(2));
        card.set_repeated(None);
        assert_eq!((card.of.clone(), card.scope), (of.clone(), Scope::One), "put back");
        assert_eq!(store::seen().generation, store::snapshot().generation);
        assert_eq!(crate::ui::view::calendar::shown().1, day(2));
        // Made of it.
        (card.repeating, card.scope) = (Some((of.clone(), Scope::One)), Scope::Later);
        card.set_repeating(Some(Some(two)));
        card.set_repeated(Some(Some(two)));
        let made = store::snapshot();
        assert!(titles(&made, 3).is_empty() && titles(&made, 1) == ["Swim"] && titles(&made, 4) == ["Swim"]);
        assert_ne!(card.of.uid, "flow");
        assert_eq!((card.of.slot, card.scope), (at(2).0, Scope::Later));
        assert!(card.change(Change::Set(Field::Title("Dive".into()))));
        assert_eq!((titles(&store::snapshot(), 1), titles(&store::snapshot(), 2)), (vec!["Swim".to_string()], vec!["Dive".to_string()]));
        // Not to repeat any more: this time stays.
        (card.repeating, card.scope) = (Some((card.of.clone(), Scope::Later)), Scope::Later);
        card.set_repeated(Some(None));
        let made = store::snapshot();
        assert!(titles(&made, 2) == ["Dive"] && titles(&made, 4).is_empty() && titles(&made, 1) == ["Swim"]);
        assert_eq!((card.shown().unwrap().repeat.0.as_str(), card.scope), ("不重复", Scope::All));
        assert!(crate::ui::view::calendar::undo_shown());
        crate::ui::view::calendar::undo();
        assert_eq!(titles(&store::snapshot(), 4), ["Dive"], "as it was before that");
        store::change_local(std::sync::Arc::new(|calendar| calendar.components.clear()));
        card.plate.window.destroy();
    }
}
